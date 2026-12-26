import { isIP } from "node:net";
import { dirname, resolve } from "node:path";
import { open, stat } from "node:fs/promises";

export const dashboardSource = resolve(import.meta.dir, "../../../edd-ingest-api/src/dashboard");
/** One query returning the collector's whole report as JSON; the CLI runs the same file. */
export const performanceReport = resolve(import.meta.dir, "../../../edd-galaxy-sync/src/performance/report.sql");

const databaseKeys = [
	"dashboard_database", "dashboard_database_host", "dashboard_database_port", "dashboard_maintenance_user",
] as const;
const keys = new Set<string>(["bind", "accounts", "upstream", "dashboard_dir", "dashboard_sync_dir", "reader_token_file",
	"dashboard_trusted_devices", ...databaseKeys]);

export interface DatabaseConfig {
	name: string;
	user: string;
	host?: string;
	port?: number;
}

export interface Config {
	hostname: string;
	port: number;
	upstream?: URL;
	dashboardDir: string;
	dashboardSyncDir?: string;
	readerTokenFile?: string;
	trustedDevices: boolean;
	database?: DatabaseConfig;
	/** Test hook: the local checkpoint scan timeout (default 2000 ms, as Rust's offload). */
	scanTimeoutMs?: number;
}

function table(value: unknown): Record<string, unknown> {
	if (value === undefined) return Object.create(null);
	if (!value || typeof value !== "object" || Array.isArray(value) || value instanceof Date) {
		throw new Error("configuration sections must be tables");
	}
	return Object.assign(Object.create(null), value);
}

async function discover(cwd: string) {
	for (let parent = cwd; ; parent = dirname(parent)) {
		for (const name of ["eddington.toml", "edda.toml"]) {
		const path = resolve(parent, name);
		try {
			await stat(path);
			if (name === "edda.toml") console.warn("edda.toml is deprecated, use eddington.toml");
			return path;
		} catch (error) {
			if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw new Error("cannot find shared configuration");
		}
		}
		if (dirname(parent) === parent) return;
	}
}

export async function readUtf8(path: string, limit: number, label: string) {
	const bytes = Buffer.alloc(limit + 1);
	let length = 0;
	try {
		const file = await open(path, "r");
		try {
			while (length < bytes.length) {
				const { bytesRead } = await file.read(bytes, length, bytes.length - length);
				if (!bytesRead) break;
				length += bytesRead;
			}
		} finally {
			await file.close();
		}
	} catch {
		throw new Error(`cannot read ${label}`);
	}
	if (length > limit) throw new Error(`${label} exceeds ${limit / 1024} KiB`);
	try {
		return new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes.subarray(0, length));
	} catch {
		throw new Error(`${label} must be UTF-8`);
	}
}

function cli(args: string[]) {
	const overrides: Record<string, string | boolean> = Object.create(null);
	let config: string | undefined;
	let noConfig = false;
	for (let i = 0; i < args.length; i++) {
		const arg = args[i];
		if (arg === "--no-config") {
			noConfig = true;
			continue;
		}
		const equal = arg.indexOf("=");
		const flag = equal < 0 ? arg : arg.slice(0, equal);
		const key = flag.slice(2).replaceAll("-", "_");
		if (!flag.startsWith("--") || (flag !== "--config" && !keys.has(key))) {
			throw new Error("unknown command-line option");
		}
		if (Object.hasOwn(overrides, key) || (key === "config" && config !== undefined)) {
			throw new Error("duplicate command-line option");
		}
		if (key === "dashboard_trusted_devices" && equal < 0) {
			overrides[key] = true;
			continue;
		}
		const value = equal < 0 ? args[++i] : arg.slice(equal + 1);
		if (!value || (equal < 0 && value.startsWith("--"))) throw new Error("command-line option requires a value");
		if (key === "config") config = value;
		else if (key === "dashboard_trusted_devices") {
			if (value !== "true" && value !== "false") throw new Error("invalid dashboard_trusted_devices");
			overrides[key] = value === "true";
		} else overrides[key] = value;
	}
	if (noConfig && config !== undefined) throw new Error("--config conflicts with --no-config");
	return { config, noConfig, overrides };
}

function text(value: unknown, key: string): string | undefined {
	if (value === undefined) return;
	if (typeof value !== "string" || !value || /\p{Cc}/u.test(value)) throw new Error(`invalid ${key}`);
	return value;
}

export function portNumber(value: unknown, min = 1) {
	const port = typeof value === "string" && /^\d+$/.test(value) ? Number(value) : value;
	if (typeof port !== "number" || !Number.isInteger(port) || port < min || port > 65535) {
		throw new Error("invalid port");
	}
	return port;
}

function databaseConfig(settings: Record<string, unknown>): DatabaseConfig | undefined {
	if (!databaseKeys.some(key => Object.hasOwn(settings, key))) return;
	const name = text(settings.dashboard_database, "dashboard_database");
	const user = text(settings.dashboard_maintenance_user, "dashboard_maintenance_user");
	if (!name || !user || ["postgres", "template0", "template1"].includes(name) || /[:=/\x3f#]/.test(name + user)) {
		throw new Error("dashboard database and maintenance user must be configured together using plain names");
	}
	const host = text(settings.dashboard_database_host, "dashboard_database_host");
	if (host && !(isIP(host) && !host.includes("%")) && !/^[a-z\d._-]+$/i.test(host)) {
		throw new Error("invalid dashboard database host");
	}
	const port = settings.dashboard_database_port === undefined ? undefined : portNumber(settings.dashboard_database_port);
	return { name, user, host, port };
}

const isLoopback = (hostname: string) =>
	hostname === "localhost" || hostname === "[::1]" || /^127(?:\.\d{1,3}){3}$/.test(hostname);

function upstreamUrl(value: unknown, allowInsecureHttp: boolean): URL | undefined {
	if (value === undefined) return;
	let url: URL;
	try {
		url = new URL(text(value, "upstream")!);
	} catch {
		throw new Error("invalid upstream URL");
	}
	if (url.username || url.password || url.href.includes("?") || url.href.includes("#") || url.pathname !== "/") {
		throw new Error("upstream must be an HTTP origin without credentials");
	}
	if (url.protocol !== "https:" && !(url.protocol === "http:" && (isLoopback(url.hostname) || allowInsecureHttp))) {
		throw new Error("upstream requires HTTPS or explicit insecure HTTP permission");
	}
	return url;
}

export async function loadConfig(args: string[], cwd = process.cwd(), env = process.env): Promise<Config> {
	const options = cli(args);
	function setting(name: string) {
		const current = env[`EDDINGTON_${name}`] ?? env[`EDD_${name}`];
		if (current !== undefined) return current;
		const legacy = env[`EDDA_${name}`];
		if (legacy !== undefined) console.warn(`EDDA_${name} is deprecated, use EDDINGTON_${name}`);
		return legacy;
	}
	const selected = options.config ?? setting("CONFIG");
	if (!options.noConfig && selected === "") throw new Error("cannot read shared configuration");
	const path = options.noConfig ? undefined : selected !== undefined ? resolve(cwd, selected) : await discover(resolve(cwd));
	let shared: Record<string, unknown> = {};
	if (path) {
		const source = await readUtf8(path, 65536, "shared configuration");
		try {
			shared = table(Bun.TOML.parse(source));
		} catch {
			throw new Error("invalid shared configuration");
		}
	}
	const app = table(shared["edd-ui"] ?? shared["edda-ui"]);
	const reader = table(shared.reader);
	const ingest = table(shared["edd-ingest-api"] ?? shared["edda-ingest-api"]);
	if (ingest.accounts !== undefined || app.accounts === true) {
		throw new Error("this server does not support accounts: run `eddington ui` instead");
	}
	const fileDir = path ? dirname(path) : cwd;
	for (const key of Object.keys(app)) {
		if (!keys.has(key)) throw new Error("unknown edd-ui configuration key");
		if (key.endsWith("_dir") || key.endsWith("_file")) app[key] = resolve(fileDir, text(app[key], key)!);
	}
	const settings = { ...app, ...options.overrides };
	const bind = text(settings.bind, "bind") ?? "127.0.0.1:8740";
	const address = /^(?:\[([^\]]+)\]|([^:]+)):(\d+)$/.exec(bind);
	const hostname = address?.[1] ?? address?.[2];
	if (!address || !hostname || !isIP(hostname)) throw new Error("bind must be an IP address and port");
	// Open by default on this machine only. Other addresses need the setting.
	const trustedDevices = settings.dashboard_trusted_devices ?? isLoopback(isIP(hostname) === 6 ? `[${hostname}]` : hostname);
	if (typeof trustedDevices !== "boolean") throw new Error("invalid dashboard_trusted_devices");
	if (reader.allow_insecure_http !== undefined && typeof reader.allow_insecure_http !== "boolean") {
		throw new Error("invalid reader allow_insecure_http");
	}
	const database = databaseKeys.some(key => Object.hasOwn(settings, key))
		? databaseConfig(settings)
		: databaseConfig(Object.fromEntries(databaseKeys.filter(key => Object.hasOwn(ingest, key)).map(key => [key, ingest[key]])));
	// Like the Rust reader binding: CLI, then EDDINGTON_READER_TOKEN_FILE, then file settings.
	const tokenFromCli = Object.hasOwn(options.overrides, "reader_token_file");
	const tokenFromEnv = tokenFromCli ? undefined : setting("READER_TOKEN_FILE");
	const tokenPath = text(tokenFromEnv ?? settings.reader_token_file ?? reader.token_file, "reader_token_file");
	const syncFromCli = Object.hasOwn(options.overrides, "dashboard_sync_dir");
	const syncPath = text(settings.dashboard_sync_dir ?? ingest.dashboard_sync_dir, "dashboard_sync_dir")
		?? text(table(ingest.eddn).spool_root, "edd-ingest-api.eddn.spool_root");
	return {
		hostname,
		port: portNumber(address[3], 0),
		upstream: upstreamUrl(settings.upstream ?? reader.server, reader.allow_insecure_http === true),
		dashboardDir: settings.dashboard_dir === undefined ? dashboardSource : resolve(cwd, text(settings.dashboard_dir, "dashboard_dir")!),
		dashboardSyncDir: syncPath && resolve(syncFromCli ? cwd : fileDir, syncPath),
		readerTokenFile: tokenPath && resolve(tokenFromCli || tokenFromEnv ? cwd : fileDir, tokenPath),
		trustedDevices,
		database,
	};
}

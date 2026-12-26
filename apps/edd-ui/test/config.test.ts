import { afterEach, beforeEach, expect, test } from "bun:test";
import { mkdtemp, mkdir, rm, writeFile, chmod } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { dashboardSource, loadConfig } from "../src/config";
import { databaseAddress, pgpass } from "../src/galaxy";

let root: string;
let child: string;
beforeEach(async () => {
	root = await mkdtemp(join(tmpdir(), "edd-ui-config-"));
	child = join(root, "child", "work");
	await mkdir(child, { recursive: true });
});
afterEach(() => rm(root, { recursive: true, force: true }));

test("selects nearest shared file, environment, explicit file, then CLI settings", async () => {
	await writeFile(join(root, "eddington.toml"), '[edd-ui]\nbind="127.0.0.1:1001"');
	await writeFile(join(root, "child", "eddington.toml"), '[edd-ui]\nbind="127.0.0.1:1002"');
	await writeFile(join(root, "env.toml"), '[edd-ui]\nbind="127.0.0.1:1003"');
	await writeFile(join(root, "cli.toml"), '[edd-ui]\nbind="127.0.0.1:1004"');
	const env = { EDDINGTON_CONFIG: "../../env.toml" };
	expect((await loadConfig([], child, {})).port).toBe(1002);
	expect((await loadConfig([], child, env)).port).toBe(1003);
	expect((await loadConfig(["--config=../../cli.toml"], child, env)).port).toBe(1004);
	expect((await loadConfig(["--config", "../../cli.toml", "--bind", "127.0.0.1:1005"], child, env)).port).toBe(1005);
});

test("--no-config suppresses environment and discovery; legacy files are ignored", async () => {
	await writeFile(join(root, "eddington.toml"), "invalid");
	await writeFile(join(child, "config.toml"), 'bind="127.0.0.1:1001"');
	const env = { EDDINGTON_CONFIG: "missing.toml" };
	expect((await loadConfig(["--no-config"], child, env)).dashboardDir).toBe(dashboardSource);
	await expect(loadConfig([], child, env)).rejects.toThrow("cannot read shared configuration");
	await expect(loadConfig(["--config=x", "--no-config"], child, env)).rejects.toThrow("conflicts");
	await rm(join(root, "eddington.toml"));
	expect((await loadConfig([], child, {})).port).toBe(8740);
});

test("resolves file paths relative to the config and CLI paths relative to cwd", async () => {
	await writeFile(join(root, "eddington.toml"), `[reader]
server="http://localhost:8741"
token_file="reader.token"
[edd-ui]
dashboard_dir="assets"
`);
	const config = await loadConfig([], child, {});
	expect(config.readerTokenFile).toBe(join(root, "reader.token"));
	expect(config.dashboardDir).toBe(join(root, "assets"));
	expect(config.upstream?.origin).toBe("http://localhost:8741");
	expect((await loadConfig(["--reader-token-file", "cli.token"], child, {})).readerTokenFile).toBe(join(child, "cli.token"));
});

test("validates known keys, UTF-8, file size, and upstream policy with redacted errors", async () => {
	const file = join(root, "eddington.toml");
	for (const [source, message] of [
		['[edd-ingest-api.accounts]\ndatabase="synthetic-private-value"', "run `eddington ui`"],
		["[edd-ui]\naccounts=true", "run `eddington ui`"],
		['[edd-ui]\nunknown="synthetic-private-value"', "unknown edd-ui configuration key"],
		['[edd-ui]\ndashboard_trusted_devices="true"', "invalid dashboard_trusted_devices"],
		['[edd-ui]\nupstream="http://example.test"', "upstream requires HTTPS"],
		['[edd-ui]\nupstream="https://synthetic-private-value@example.test"', "upstream must be an HTTP origin"],
		['[edd-ui]\nupstream="synthetic-private-value', "invalid shared configuration"],
		[Buffer.from([0xff]), "must be UTF-8"],
		[" ".repeat(65537), "exceeds 64 KiB"],
	] as const) {
		await writeFile(file, source);
		await expect(loadConfig([], child, {})).rejects.toThrow(message);
	}
	await writeFile(file, '[reader]\nserver="http://example.test"\nallow_insecure_http=true');
	expect((await loadConfig([], child, {})).upstream?.origin).toBe("http://example.test");
});

test("dashboard access is open by default on loopback only", async () => {
	const trusted = async (...args: string[]) => (await loadConfig(["--no-config", ...args], child, {})).trustedDevices;
	expect(await trusted()).toBe(true);
	expect(await trusted("--bind=[::1]:8740")).toBe(true);
	expect(await trusted("--dashboard-trusted-devices=false")).toBe(false);
	for (const bind of ["0.0.0.0:8740", "[::]:8740", "192.0.2.1:8740"]) {
		expect(await trusted(`--bind=${bind}`)).toBe(false);
		expect(await trusted(`--bind=${bind}`, "--dashboard-trusted-devices")).toBe(true);
	}
});

test("reader token path follows CLI, environment, app table, then reader table", async () => {
	const file = join(root, "eddington.toml");
	await writeFile(file, '[reader]\ntoken_file="shared.token"');
	expect((await loadConfig([], child, {})).readerTokenFile).toBe(join(root, "shared.token"));
	await writeFile(file, '[reader]\ntoken_file="shared.token"\n[edd-ui]\nreader_token_file="ui.token"');
	expect((await loadConfig([], child, {})).readerTokenFile).toBe(join(root, "ui.token"));
	const env = { EDDINGTON_READER_TOKEN_FILE: "env.token" };
	expect((await loadConfig([], child, env)).readerTokenFile).toBe(join(child, "env.token"));
	expect((await loadConfig(["--reader-token-file=cli.token"], child, env)).readerTokenFile).toBe(join(child, "cli.token"));
});

test("inherits the entire ingest database group or uses the entire UI group", async () => {
	const file = join(root, "eddington.toml");
	const ingest = `[edd-ingest-api]
dashboard_database="observations"
dashboard_maintenance_user="observer"
dashboard_database_host="::1"
dashboard_database_port=5442
`;
	await writeFile(file, ingest);
	expect((await loadConfig([], child, {})).database).toEqual({ name: "observations", user: "observer", host: "::1", port: 5442 });
	await expect(loadConfig(["--dashboard-database-port=5443"], child, {})).rejects.toThrow("must be configured together");
	await writeFile(file, ingest + '[edd-ui]\ndashboard_database="ui"\ndashboard_maintenance_user="ui_reader"');
	expect((await loadConfig(["--dashboard-database-port=5443"], child, {})).database)
		.toEqual({ name: "ui", user: "ui_reader", host: undefined, port: 5443 });
	expect(databaseAddress({ name: "ui", user: "ui_reader" }, { PGHOST: "/tmp/example", PGPORT: "5444" }))
		.toEqual({ host: "/tmp/example", port: 5444 });
});

test("pgpass uses first match, wildcards and escapes, and ignores permissive files", async () => {
	const file = join(root, "pgpass");
	const target = ["::1", "5442", "*", "observer"];
	await writeFile(file, String.raw`# comment
ignored:5442:*:observer:other
\:\:1:5442:\*:observer:pass\:word\\here
*:5442:*:*:fallback
`, { mode: 0o600 });
	expect(await pgpass(file, target)).toBe("pass:word\\here");
	expect(await pgpass(file, ["localhost", "5442", "synthetic", "observer"])).toBe("fallback");
	expect(await pgpass(file, ["localhost", "5443", "synthetic", "observer"])).toBeUndefined();
	await writeFile(file, "extra:5442:*:observer:secret:ignored\n", { mode: 0o600 });
	expect(await pgpass(file, ["extra", "5442", "synthetic", "observer"])).toBe("secret");
	await chmod(file, 0o640);
	expect(await pgpass(file, target)).toBeUndefined();
});

test("checkpoint directory follows CLI, UI, then ingest config with relative paths", async () => {
	const file = join(root, "eddington.toml");
	const ingest = '[edd-ingest-api]\ndashboard_sync_dir="shared-sync"\n';
	await writeFile(file, ingest);
	expect((await loadConfig([], child, {})).dashboardSyncDir).toBe(join(root, "shared-sync"));
	await writeFile(file, ingest + '[edd-ui]\ndashboard_sync_dir="ui-sync"\n');
	expect((await loadConfig([], child, {})).dashboardSyncDir).toBe(join(root, "ui-sync"));
	expect((await loadConfig(["--dashboard-sync-dir=cli-sync"], child, {})).dashboardSyncDir).toBe(join(child, "cli-sync"));
	await writeFile(file, '[edd-ingest-api]\ndashboard_sync_dir=3\n');
	await expect(loadConfig([], child, {})).rejects.toThrow("invalid dashboard_sync_dir");
});

test("falls back to the capture spool only when no dashboard sync directory is configured", async () => {
	const file = join(root, "eddington.toml");
	const capture = '[edd-ingest-api.eddn]\nspool_root="capture"\n';
	await writeFile(file, capture);
	expect((await loadConfig([], child, {})).dashboardSyncDir).toBe(join(root, "capture"));
	await writeFile(file, '[edd-ingest-api]\ndashboard_sync_dir="inspector"\n' + capture);
	expect((await loadConfig([], child, {})).dashboardSyncDir).toBe(join(root, "inspector"));
	expect((await loadConfig(["--dashboard-sync-dir=override"], child, {})).dashboardSyncDir).toBe(join(child, "override"));
});

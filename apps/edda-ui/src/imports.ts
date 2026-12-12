import { constants } from "node:fs";
import { lstat, open, opendir } from "node:fs/promises";
import { extname, join } from "node:path";

export const MAX_FILES = 64;
export const MAX_ENTRIES = 256;
export const MAX_BYTES = 256 * 1024;

const counters = ["ordinal", "selected", "outside", "deferred", "skipped_future_patches"] as const;
const fieldsInOrder = [
	"ordinal", "selected", "outside", "deferred", "complete", "skipped_future_patches", "scope_hash",
] as const;
const knownFields = new Set<string>(fieldsInOrder);
const unavailable = "unavailable";
const exactJson = JSON as JSON & { rawJSON(source: string): unknown };
type ReadStatus = "missing" | typeof unavailable;
type Checkpoint = Record<(typeof counters)[number], bigint | null> & {
	ordinal: bigint;
	complete: boolean | null;
	scope_hash: string | null;
};
interface Sample {
	checkpoint: Checkpoint;
	identity: string | undefined;
	modifiedAt: bigint | null;
}
interface Scan {
	files: Map<string, Sample | ReadStatus>;
	status: ReadStatus | "available";
	truncated: boolean;
}

function errorStatus(error: unknown): ReadStatus {
	return (error as NodeJS.ErrnoException).code === "ENOENT" ? "missing" : unavailable;
}

function checkpoint(bytes: Uint8Array): Checkpoint {
	const source = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes);
	const parsed = JSON.parse(source, (_key: string, value: unknown, context?: { source?: string }) => {
		if (typeof value === "number" && context?.source && /^(0|[1-9]\d{0,19})$/.test(context.source)) {
			return BigInt(context.source);
		}
		return value;
	});
	if (!parsed || typeof parsed !== "object") throw new Error("invalid checkpoint");
	let fields = parsed;
	if (Array.isArray(parsed)) {
		if (parsed.length !== fieldsInOrder.length) throw new Error("invalid checkpoint");
		fields = Object.fromEntries(fieldsInOrder.map((key, index) => [key, parsed[index]]));
	} else {
		// JSON.parse accepts duplicate keys. Serde rejects repeated known fields
		// but permits repeated unknown fields. The source has already parsed.
		const seen = new Set<string>();
		let depth = 0;
		for (const [token, quoted, colon] of source.matchAll(/("(?:[^"\\]|\\.)*")(\s*:)?|[{}\[\]]/gs)) {
			if (token === "{" || token === "[") depth++;
			else if (token === "}" || token === "]") depth--;
			else if (depth === 1 && colon) {
				const key: string = JSON.parse(quoted);
				if (!key.isWellFormed()) throw new Error("invalid checkpoint field name");
				if (!knownFields.has(key)) continue;
				if (seen.has(key)) throw new Error("duplicate checkpoint field");
				seen.add(key);
			}
		}
	}
	const counts = Object.fromEntries(counters.map(key => {
		const value = fields[key] ?? null;
		if (value !== null && (typeof value !== "bigint" || value > 0xffff_ffff_ffff_ffffn)) {
			throw new Error("invalid checkpoint counter");
		}
		return [key, value];
	})) as Record<(typeof counters)[number], bigint | null>;
	const complete = fields.complete ?? null;
	const scope = fields.scope_hash ?? null;
	if (counts.ordinal === null || (complete !== null && typeof complete !== "boolean")
		|| (scope !== null && (typeof scope !== "string" || !scope.isWellFormed()))) {
		throw new Error("invalid checkpoint fields");
	}
	return { ...counts, ordinal: counts.ordinal, complete, scope_hash: scope };
}

async function read(path: string): Promise<Sample | ReadStatus> {
	try {
		if (!(await lstat(path)).isFile()) return unavailable;
		const file = await open(path, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
		try {
			const stat = await file.stat({ bigint: true });
			if (!stat.isFile() || stat.size > MAX_BYTES) return unavailable;
			const bytes = Buffer.alloc(Number(stat.size) + 1);
			let length = 0;
			while (length < bytes.length) {
				const { bytesRead } = await file.read(bytes, length, bytes.length - length, length);
				if (!bytesRead) break;
				length += bytesRead;
			}
			if (length === bytes.length) return unavailable;
			return {
				checkpoint: checkpoint(bytes.subarray(0, length)),
				identity: process.platform === "win32" ? undefined : `${stat.dev}:${stat.ino}`,
				modifiedAt: stat.mtimeNs < 0n ? null : stat.mtimeNs / 1_000_000_000n,
			};
		} finally {
			await file.close();
		}
	} catch (error) {
		return errorStatus(error);
	}
}

const byteOrder = (a: string, b: string) => Buffer.compare(Buffer.from(a), Buffer.from(b));

export async function scan(root: string): Promise<Scan> {
	const files = new Map<string, Sample | ReadStatus>();
	const dir = join(root, "imports");
	let truncated = false;
	const names: string[] = [];
	try {
		if (!(await lstat(dir)).isDirectory()) return { files, status: unavailable, truncated };
		// Bun's iterator expects string names. Latin-1 preserves the bytes so
		// invalid UTF-8 can be skipped without rejecting a literal U+FFFD.
		const list = await opendir(dir, { encoding: "latin1" });
		try {
			const utf8 = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
			for (let i = 0; ; i++) {
				const entry = await list.read();
				if (!entry) break;
				if (i === MAX_ENTRIES) {
					truncated = true;
					break;
				}
				let name: string;
				try {
					name = utf8.decode(Buffer.from(entry.name, "latin1"));
				} catch {
					continue;
				}
				if (extname(name) === ".json") names.push(name);
			}
		} finally {
			await list.close();
		}
	} catch (error) {
		return { files, status: errorStatus(error), truncated };
	}
	names.sort(byteOrder);
	truncated ||= names.length > MAX_FILES;
	for (const name of names.slice(0, MAX_FILES)) files.set(name, await read(join(dir, name)));
	return { files, status: files.size || truncated ? "available" : "missing", truncated };
}

function rate(previous: Sample | undefined, current: Sample, seconds: number) {
	if (!previous) return { items_per_second: null, restarted: false };
	const old = previous.checkpoint;
	const next = current.checkpoint;
	const progressed = next.ordinal > old.ordinal
		|| (next.ordinal === old.ordinal && old.complete === false && next.complete === true);
	const restarted = old.scope_hash !== next.scope_hash
		|| (old.complete === true && next.complete === false)
		|| (previous.identity !== current.identity && !progressed)
		|| counters.some(key => {
			const before = old[key];
			const after = next[key];
			return before !== null && after !== null && after < before;
		});
	return {
		items_per_second: restarted || next.complete !== false || seconds <= 0
			? null : Number(next.ordinal - old.ordinal) / seconds,
		restarted,
	};
}

export class Tracker {
	private previous = new Map<string, Sample>();
	private at = 0;

	record({ files, status, truncated }: Scan, now: number) {
		const next = new Map<string, Sample>();
		const imports = Array.from(files, ([name, sample]) => {
			if (typeof sample === "string") return { name, status: sample };
			next.set(name, sample);
			const { ordinal, selected, outside, deferred, complete, skipped_future_patches } = sample.checkpoint;
			return {
				name, status: "available", ordinal, selected, outside, deferred, complete, skipped_future_patches,
				modified_at_unix: sample.modifiedAt,
				...rate(this.previous.get(name), sample, (now - this.at) / 1000),
			};
		});
		if (!truncated && status !== unavailable) {
			for (const name of Array.from(this.previous.keys()).sort(byteOrder)) {
				if (!files.has(name)) imports.push({ name, status: "missing" });
			}
		}
		this.previous = next;
		this.at = now;
		return { status, truncated, imports };
	}
}

export function checkpointFeed(root: string, scanRoot = scan, timeoutMs = 2000) {
	const tracker = new Tracker();
	let busy = false;
	return async () => {
		if (busy) return '{"status":"busy","imports":[]}';
		busy = true;
		const pending = Promise.resolve().then(() => scanRoot(root)).catch(() => undefined)
			.finally(() => { busy = false; });
		const timeout = Promise.withResolvers<undefined>();
		const timer = setTimeout(() => timeout.resolve(undefined), timeoutMs);
		try {
			const scanned = await Promise.race([pending, timeout.promise]);
			if (!scanned) return '{"status":"unavailable","imports":[]}';
			const result = tracker.record(scanned, performance.now());
			return JSON.stringify(result, (_key, value) =>
				typeof value === "bigint" ? exactJson.rawJSON(String(value)) : value);
		} finally {
			clearTimeout(timer);
		}
	};
}

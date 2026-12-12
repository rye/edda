import { expect, test } from "bun:test";
import { chmod, mkdir, mkdtemp, rename, rm, symlink, unlink, utimes, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { checkpointFeed, MAX_BYTES, MAX_ENTRIES, MAX_FILES, scan, Tracker } from "../src/imports";

async function fixture(run: (root: string, dir: string) => Promise<void>) {
	const root = await mkdtemp(join(tmpdir(), "edda-ui-imports-"));
	try { await run(root, join(root, "imports")); }
	finally { await rm(root, { recursive: true, force: true }); }
}

test("checkpoint scan handles missing, unreadable, oversized and non-regular files", async () => fixture(async (root, dir) => {
	const tracker = new Tracker();
	expect(tracker.record(await scan(root), 0)).toEqual({ status: "missing", truncated: false, imports: [] });
	await mkdir(dir);
	const published = join(dir, "ok.json");
	const checkpoint = '{"ordinal":18446744073709551615,"complete":false,"skipped_future_patches":2}';
	await writeFile(published, checkpoint.padEnd(MAX_BYTES, " "));
	await utimes(published, 42, 43);
	await writeFile(join(dir, "bad.json"), '{"ordinal":1e1}');
	await writeFile(join(dir, "large.json"), checkpoint.padEnd(MAX_BYTES + 1, " "));
	await symlink("ok.json", join(dir, "link.json"));
	await mkdir(join(dir, "nested.json"));
	await writeFile(join(dir, "nested.json", "ignored.json"), checkpoint);
	await writeFile(join(dir, ".json"), checkpoint);
	const denied = join(dir, "denied.json");
	await writeFile(denied, checkpoint);
	await chmod(denied, 0);
	const first = tracker.record(await scan(root), 1000);
	expect(first.status).toBe("available");
	expect(first.imports).toContainEqual({
		name: "ok.json", status: "available", ordinal: 18446744073709551615n,
		complete: false, outside: null, deferred: null, selected: null, skipped_future_patches: 2n,
		modified_at_unix: 43n, items_per_second: null, restarted: false,
	});
	expect(first.imports.map(row => row.name)).toEqual(["bad.json", "denied.json", "large.json", "link.json", "nested.json", "ok.json"]);
	for (const name of ["bad.json", "large.json", "link.json", "nested.json"]) {
		expect(first.imports).toContainEqual({ name, status: "unavailable" });
	}
	if (process.getuid?.() !== 0) expect(first.imports).toContainEqual({ name: "denied.json", status: "unavailable" });
	await unlink(published);
	expect(tracker.record(await scan(root), 2000).imports.at(-1)).toEqual({ name: "ok.json", status: "missing" });
	expect(tracker.record(await scan(root), 3000).imports.some(row => row.name === "ok.json")).toBe(false);
	await writeFile(published, checkpoint);
	expect(tracker.record(await scan(root), 3500).imports.some(row => row.name === "ok.json")).toBe(true);
	await rename(dir, join(root, "renamed"));
	await symlink("renamed", dir);
	expect(tracker.record(await scan(root), 4000)).toEqual({ status: "unavailable", truncated: false, imports: [] });
}));

test("checkpoint scan enforces both file and directory entry caps", async () => fixture(async (root, dir) => {
	const tracker = new Tracker();
	await mkdir(dir);
	const disappear = join(dir, "vanished.json");
	await writeFile(disappear, '{"ordinal":0}');
	tracker.record(await scan(root), 0);
	await unlink(disappear);
	for (let index = MAX_FILES; index >= 0; index--) {
		await writeFile(join(dir, `${String(index).padStart(3, "0")}.json`), '{"ordinal":0}');
	}
	const limited = tracker.record(await scan(root), 1000);
	expect(limited.truncated).toBe(true);
	expect(limited.imports).toHaveLength(MAX_FILES);
	expect(limited.imports.at(-1)?.name).toBe("063.json");
	await rm(dir, { recursive: true });
	await mkdir(dir);
	for (let index = 0; index <= MAX_ENTRIES; index++) await writeFile(join(dir, `${index}.txt`), "");
	expect(new Tracker().record(await scan(root), 2000)).toEqual({ status: "available", truncated: true, imports: [] });
}));

test("checkpoint rates track poll time, atomic updates, completion and restarts", async () => fixture(async (root, dir) => {
	await mkdir(dir);
	const path = join(dir, "stream.json");
	const temp = join(dir, "stream.tmp");
	const tracker = new Tracker();
	async function publish(at: number, ordinal: number, selected: number, complete = false, scope = "fixture") {
		await writeFile(temp, JSON.stringify({ ordinal, selected, complete, scope_hash: scope }));
		await rename(temp, path);
		return tracker.record(await scan(root), at).imports[0];
	}
	expect(await publish(0, 10, 4)).toMatchObject({ items_per_second: null, restarted: false });
	expect(await publish(4000, 30, 5)).toMatchObject({ items_per_second: 5, restarted: false });
	expect(tracker.record(await scan(root), 5000).imports[0]).toMatchObject({ items_per_second: 0, restarted: false });
	expect(await publish(6000, 30, 5, true)).toMatchObject({ items_per_second: null, restarted: false });
	expect(await publish(7000, 35, 6)).toMatchObject({ items_per_second: null, restarted: true });
	expect(await publish(8000, 40, 2)).toMatchObject({ items_per_second: null, restarted: true });
	expect(await publish(9000, 45, 3, false, "changed")).toMatchObject({ items_per_second: null, restarted: true });
	expect(await publish(10000, 45, 3, false, "changed")).toMatchObject({ items_per_second: null, restarted: true });
	expect(await publish(11000, 4, 4, false, "changed")).toMatchObject({ items_per_second: null, restarted: true });
	await writeFile(path, '{"ordinal":5,"selected":4,"scope_hash":"changed"}');
	expect(tracker.record(await scan(root), 12000).imports[0]).toMatchObject({
		items_per_second: null, complete: null, restarted: false,
	});
}));

test("checkpoint feed reports concurrent scans as busy and keeps exact wire integers", async () => fixture(async (root, dir) => {
	await mkdir(dir);
	await writeFile(join(dir, "fixture.json"), '{"ordinal":18446744073709551615}');
	// A generous timeout keeps this test independent of runner load.
	const feed = checkpointFeed(root, undefined, 60_000);
	const scan = feed();
	expect(JSON.parse(await feed())).toEqual({ status: "busy", imports: [] });
	expect(await scan).toContain('"ordinal":18446744073709551615');
}));

test("a stalled checkpoint scan times out and releases its slot on settlement", async () => {
	for (const fails of [false, true]) {
		const stalled = Promise.withResolvers<Awaited<ReturnType<typeof scan>>>();
		const empty = { files: new Map(), status: "missing", truncated: false } as const;
		let attempts = 0;
		const feed = checkpointFeed("unused", async () => ++attempts === 1 ? stalled.promise : empty, 10);
		expect(JSON.parse(await feed())).toEqual({ status: "unavailable", imports: [] });
		expect(JSON.parse(await feed())).toEqual({ status: "busy", imports: [] });
		if (fails) stalled.reject(new Error("fixture failure"));
		else stalled.resolve(empty);
		await Bun.sleep(0);
		expect(JSON.parse(await feed())).toEqual({ status: "missing", truncated: false, imports: [] });
	}
});

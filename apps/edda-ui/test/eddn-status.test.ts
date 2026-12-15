import { afterAll, beforeAll, expect, test } from "bun:test";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { durableAge, eddnStatusFeed, type EddnWorkerRow } from "../src/eddn-status";
import { start } from "../src/server";

const token = "synthetic-reader-credential-only";
const path = "/v1/dashboard/galaxy/eddn-status";
let directory: string;
let tokenUi: Awaited<ReturnType<typeof start>>;
let trustedUi: Awaited<ReturnType<typeof start>>;

beforeAll(async () => {
	directory = await mkdtemp(join(tmpdir(), "edda-ui-eddn-"));
	await writeFile(join(directory, "reader.token"), token);
	const config = { hostname: "127.0.0.1", port: 0, dashboardDir: directory };
	tokenUi = await start({ ...config, trustedDevices: false, readerTokenFile: join(directory, "reader.token") });
	trustedUi = await start({ ...config, trustedDevices: true });
});
afterAll(async () => {
	await tokenUi?.close();
	await trustedUi?.close();
	if (directory) await rm(directory, { recursive: true, force: true });
});

const now_unix = Date.parse("2026-01-01T00:01:00Z") / 1000;
const row = (extra: Partial<EddnWorkerRow> = {}): EddnWorkerRow => ({
	payload: '{"host":"worker-a","ack":"9007199254740993","later":{"exact":9007199254740993}}',
	sample_age_seconds: 4, last_durable_at: "2026-01-01T00:00:50.123456789Z", now_unix, ...extra,
});

test("the feed uses native authorization, methods and caching", async () => {
	const headers = { authorization: `Bearer ${token}` };
	const url = new URL(path, tokenUi.server.url);
	expect((await fetch(url)).status).toBe(401);
	expect((await fetch(url, { method: "HEAD" })).status).toBe(401);
	const post = await fetch(url, { method: "POST", headers });
	expect([post.status, post.headers.get("allow")]).toEqual([405, "GET, HEAD"]);
	const response = await fetch(url, { headers });
	expect([response.status, response.headers.get("cache-control"), response.headers.get("content-type")])
		.toEqual([200, "no-store", "application/json"]);
	expect(await response.text()).toBe('{"status":"not_configured"}');
	const head = await fetch(url, { method: "HEAD", headers });
	expect([head.status, await head.text()]).toEqual([200, ""]);
	const trusted = new URL(path, trustedUi.server.url);
	expect((await fetch(trusted)).status).toBe(200);
	expect((await fetch(trusted, { headers })).status).toBe(200);
	expect((await fetch(trusted, { headers: { "sec-fetch-site": "cross-site" } })).status).toBe(403);
});

test("states map to statuses and stored numbers stay exact", async () => {
	const body = async (read: Parameters<typeof eddnStatusFeed>[0]) => (await eddnStatusFeed(read)()).body;
	expect(JSON.parse(await body(async () => "migration_required"))).toEqual({ status: "migration_required", sampled_at_unix: expect.any(Number) });
	expect(JSON.parse(await body(async () => []))).toEqual({ status: "no_worker_status", sampled_at_unix: expect.any(Number) });
	expect(JSON.parse(await body(() => Promise.reject(new Error("synthetic"))))).toEqual({ status: "unavailable", sampled_at_unix: expect.any(Number) });
	const text = await body(async () => [row(), row({ last_durable_at: "yesterday" })]);
	expect(text).toContain('"later":{"exact":9007199254740993}');
	const { status, workers } = JSON.parse(text);
	expect([status, workers.length, workers[0].ack]).toEqual(["available", 2, "9007199254740993"]);
	expect(workers[0].sample_age_seconds).toBeCloseTo(4, 1);
	expect(workers[0].last_durable_age_seconds).toBeCloseTo(9.877, 1);
	expect(workers[1].last_durable_age_seconds).toBeNull();
});

test("only a full timestamp gives a durable age, and a clock ahead gives a negative one", async () => {
	const age = (last_durable_at: string | null) => durableAge({ last_durable_at, now_unix });
	expect(age("2026-01-01T00:00:00Z")).toBe(60);
	expect(age("2025-12-31T18:00:30-06:00")).toBe(30);
	for (const value of [null, "", "now", "2026", "2026-01-01T00:00:00", "2026-13-45T99:00:00Z", "60"]) expect(age(value)).toBeNull();
	const ahead = JSON.parse((await eddnStatusFeed(async () => [row({ last_durable_at: "2026-01-01T00:05:00Z", sample_age_seconds: -3 })])()).body);
	expect(ahead.workers[0]).toMatchObject({ sample_age_seconds: expect.closeTo(0, 1), last_durable_age_seconds: expect.closeTo(-240, 1) });
});

test("concurrent requests share one read, and a reused result keeps aging for two seconds", async () => {
	let reads = 0;
	const feed = eddnStatusFeed(async () => { reads++; await Bun.sleep(20); return [row()]; });
	const bodies = await Promise.all([feed(), feed(), feed()]);
	expect(reads).toBe(1);
	expect(JSON.parse(bodies[2].body).workers).toHaveLength(1);
	await Bun.sleep(500);
	const reused = JSON.parse((await feed()).body).workers[0];
	expect(reads).toBe(1);
	expect(reused.sample_age_seconds).toBeGreaterThanOrEqual(4.45);
	expect(reused.last_durable_age_seconds).toBeGreaterThanOrEqual(10.3);
	await Bun.sleep(1600);
	await feed();
	expect(reads).toBe(2);
});

test("a read that outlasts the deadline reports unavailable and is not repeated until it ends", async () => {
	let reads = 0;
	const blocked = Promise.withResolvers<EddnWorkerRow[]>();
	const feed = eddnStatusFeed(() => { reads++; return reads === 1 ? blocked.promise : Promise.resolve([row()]); });
	const started = performance.now();
	expect(JSON.parse((await feed()).body).status).toBe("unavailable");
	const elapsed = performance.now() - started;
	expect(elapsed).toBeGreaterThan(1900);
	expect(elapsed).toBeLessThan(3000);
	await Bun.sleep(2100);
	expect(JSON.parse((await feed()).body).status).toBe("unavailable");
	expect(reads).toBe(1);
	blocked.resolve([row()]);
	await Bun.sleep(2100);
	expect(JSON.parse((await feed()).body).status).toBe("available");
	expect(reads).toBe(2);
}, 15_000);

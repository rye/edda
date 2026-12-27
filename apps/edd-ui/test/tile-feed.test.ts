import { afterAll, beforeAll, expect, test } from "bun:test";
import { randomBytes } from "node:crypto";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { connect } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { explorerFeeds, explorerTile, type ExplorerReader, type ExplorerTile } from "../src/explorer";
import { start } from "../src/server";

const token = "synthetic-reader-credential-only";
const auth = { authorization: `Bearer ${token}` };
const manifestPath = "/v1/dashboard/galaxy/explorer";
const tiles = `${manifestPath}/tiles`;
const plain = randomBytes(20_000);
const payload = Buffer.from(Bun.gzipSync(plain));
const manifest = '{"systems":"47000000","tiles":{"leaf":36000},"big":9007199254740993}';
const calls: { tile: ExplorerTile; head: boolean }[] = [];
let release: (() => void) | undefined;
let generation: Awaited<ReturnType<ExplorerReader["generation"]>> = undefined;
const reader: ExplorerReader = {
	generation: async () => generation,
	async tile(tile, head) {
		calls.push({ tile, head });
		if (tile.generation === "9223372036854775807" && tile.level === 13 && tile.x === 8191) {
			await new Promise<void>(resolve => { const previous = release; release = () => { previous?.(); resolve(); }; });
			return undefined;
		}
		if (tile.generation !== "7" || tile.level !== 1 || tile.x !== 1 || tile.z !== 0) return undefined;
		return head ? true : new Uint8Array(payload);
	},
};
let directory: string;
let tokenUi: Awaited<ReturnType<typeof start>>;
let trustedUi: Awaited<ReturnType<typeof start>>;

beforeAll(async () => {
	directory = await mkdtemp(join(tmpdir(), "edd-ui-tiles-"));
	await writeFile(join(directory, "reader.token"), token);
	const config = { hostname: "127.0.0.1", port: 0, dashboardDir: directory };
	tokenUi = await start({ ...config, trustedDevices: false, readerTokenFile: join(directory, "reader.token") }, reader);
	trustedUi = await start({ ...config, trustedDevices: true }, reader);
});
afterAll(async () => {
	release?.();
	await tokenUi?.close();
	await trustedUi?.close();
	if (directory) await rm(directory, { recursive: true, force: true });
});

const url = (path: string, ui = tokenUi) => new URL(path, ui.server.url);

function rawGet(path: string) {
	const base = tokenUi.server.url;
	return new Promise<Buffer>((resolve, reject) => {
		const socket = connect({ port: Number(base.port), host: "127.0.0.1" }, () => {
			socket.write([`GET ${path} HTTP/1.1`, `Host: ${base.host}`, "Connection: close",
				`Authorization: ${auth.authorization}`, "Accept-Encoding: gzip, br, deflate", "", ""].join("\r\n"));
		});
		const chunks: Buffer[] = [];
		socket.on("data", chunk => chunks.push(Buffer.from(chunk)));
		socket.on("end", () => resolve(Buffer.concat(chunks)));
		socket.on("error", reject);
	});
}

test("tile paths parse strictly", () => {
	expect(explorerTile("9223372036854775807/13/8191/0")).toEqual({ generation: "9223372036854775807", level: 13, x: 8191, z: 0 });
	expect(explorerTile("1/0/0/0")).toEqual({ generation: "1", level: 0, x: 0, z: 0 });
	for (const path of ["0/0/0/0", "9223372036854775808/0/0/0", "01/0/0/0", "1/14/0/0", "1/01/0/0", "1/1/2/0", "1/1/0/2",
		"1/2/-1/0", "1/2/+1/0", "1/2/1.0/0", "1/2/1e0/0", "1/2/0x1/0", "1/2/ 1/0", "1/0/0", "1/0/0/0/0", "1/0/0/0/", "a/0/0/0", ""]) {
		expect(typeof explorerTile(path)).toBe("string");
	}
});

test("explorer feeds use native dashboard authorization and methods", async () => {
	for (const path of [manifestPath, `${tiles}/7/1/1/0`]) {
		expect((await fetch(url(path))).status).toBe(401);
		expect((await fetch(url(path), { headers: { authorization: "Bearer wrong-synthetic-credential" } })).status).toBe(401);
		const post = await fetch(url(path), { method: "POST", headers: auth });
		expect(post.status).toBe(405);
		expect(post.headers.get("allow")).toBe("GET, HEAD");
		expect((await fetch(url(path, trustedUi), { headers: auth })).status).toBe(200);
		expect((await fetch(url(path, trustedUi), { headers: { origin: "https://foreign.example" } })).status).toBe(403);
		expect((await fetch(url(path, trustedUi), { headers: { "sec-fetch-site": "cross-site" } })).status).toBe(403);
	}
	expect((await fetch(url(`${tiles}/7/1/1/0`, trustedUi), { decompress: false })).status).toBe(200);
});

test("the manifest reports each state and passes the stored JSON through", async () => {
	expect(await (await explorerFeeds().manifest(false)).json()).toEqual({ status: "not_configured" });
	const states: [Awaited<ReturnType<ExplorerReader["generation"]>>, string][] = [
		["migration_required", '{"status":"migration_required"}'],
		[undefined, '{"status":"not_built"}'],
		[{ generation: "9223372036854775807", format: 1, started_at: "2026-12-01T00:00:00.000000Z", completed_at: null, manifest },
			'{"status":"available","generation":"9223372036854775807","format":1,"started_at":"2026-12-01T00:00:00.000000Z",' +
			`"completed_at":null,"manifest":${manifest}}`],
	];
	for (const [state, expected] of states) {
		generation = state;
		const response = await explorerFeeds(reader).manifest(false);
		expect(response.headers.get("cache-control")).toBe("no-store");
		expect(await response.text()).toBe(expected);
	}
	const failing = explorerFeeds({ ...reader, generation: () => Promise.reject(new Error("synthetic")) });
	expect(await (await failing.manifest(false)).text()).toBe('{"status":"unavailable"}');
	// The server caches a read for five seconds.
	generation = undefined;
	const response = await fetch(url(manifestPath), { headers: auth });
	expect(response.headers.get("cache-control")).toBe("no-store");
	expect(await response.text()).toBe('{"status":"not_built"}');
	generation = "migration_required";
	expect(await (await fetch(url(manifestPath), { headers: auth })).text()).toBe('{"status":"not_built"}');
	// The server forwards the preference and does not reuse a legacy read.
	expect(await (await fetch(url(manifestPath + "?formats=1,2,3"), { headers: auth })).text()).toBe('{"status":"migration_required"}');
	expect((await fetch(url(manifestPath + "?formats=4"), { headers: auth })).status).toBe(400);
	const head = await fetch(url(manifestPath), { method: "HEAD", headers: auth });
	expect(head.status).toBe(200);
	expect(await head.text()).toBe("");
});

test("out-of-range and malformed tile paths return 400 without a read", async () => {
	calls.length = 0;
	for (const path of ["0/0/0/0", "9223372036854775808/0/0/0", "1/14/0/0", "1/3/8/0", "1/3/0/8", "1/1/-1/0",
		"x/0/0/0", "1/0/0/0/0", "1/0/0", "1/0/0/0/", "1/1/1%2F0/0"]) {
		const response = await fetch(url(`${tiles}/${path}`), { headers: auth });
		expect(response.status).toBe(400);
		expect(response.headers.get("cache-control")).toBe("no-store");
		expect((await response.json()).error).toBeString();
	}
	expect(calls).toEqual([]);
});

test("a tile returns its stored gzip bytes unchanged with immutable caching", async () => {
	const response = await fetch(url(`${tiles}/7/1/1/0`), { headers: auth, decompress: false });
	expect(response.status).toBe(200);
	expect(response.headers.get("content-type")).toBe("application/octet-stream");
	expect(response.headers.get("content-encoding")).toBe("gzip");
	expect(response.headers.get("cache-control")).toBe("private, max-age=31536000, immutable");
	expect(response.headers.get("x-content-type-options")).toBe("nosniff");
	expect(response.headers.get("content-security-policy")).toContain("default-src 'none'");
	expect(Buffer.from(await response.arrayBuffer())).toEqual(payload);
	// A client that decodes the transfer sees the original bytes.
	expect(Buffer.from(await (await fetch(url(`${tiles}/7/1/1/0`), { headers: auth })).arrayBuffer())).toEqual(plain);
	// Bun neither recompresses nor decodes the body on the wire.
	const raw = await rawGet(`${tiles}/7/1/1/0`);
	const split = raw.indexOf("\r\n\r\n");
	const head = raw.subarray(0, split).toString().toLowerCase();
	expect(head).toContain(`content-length: ${payload.length}`);
	expect(head.match(/content-encoding/g)).toHaveLength(1);
	expect(raw.subarray(split + 4)).toEqual(payload);
});

test("HEAD answers from an existence check", async () => {
	calls.length = 0;
	const response = await fetch(url(`${tiles}/7/1/1/0`), { method: "HEAD", headers: auth });
	expect(response.status).toBe(200);
	expect(response.headers.get("content-encoding")).toBe("gzip");
	expect(response.headers.get("cache-control")).toBe("private, max-age=31536000, immutable");
	expect(calls).toEqual([{ tile: { generation: "7", level: 1, x: 1, z: 0 }, head: true }]);
	const absent = await fetch(url(`${tiles}/7/1/0/0`), { method: "HEAD", headers: auth });
	expect(absent.status).toBe(404);
	expect(absent.headers.get("cache-control")).toBe("no-store");
});

test("an absent tile or generation returns 404", async () => {
	for (const path of ["7/1/0/0", "8/1/1/0"]) {
		const response = await fetch(url(`${tiles}/${path}`), { headers: auth });
		expect(response.status).toBe(404);
		expect(response.headers.get("cache-control")).toBe("no-store");
		expect(await response.json()).toEqual({ error: "not_found" });
	}
	expect((await explorerFeeds().tile("7/1/1/0", false)).status).toBe(404);
});

test("reads beyond the queue limit and failed reads return 503", async () => {
	calls.length = 0;
	const blocked = `${tiles}/9223372036854775807/13/8191/8191`;
	const queued = Array.from({ length: 16 }, () => fetch(url(blocked), { headers: auth }));
	for (let attempt = 0; attempt < 100 && calls.length < 16; attempt++) await Bun.sleep(10);
	expect(calls).toHaveLength(16);
	const refused = await fetch(url(`${tiles}/7/1/1/0`), { headers: auth });
	expect(refused.status).toBe(503);
	expect(refused.headers.get("retry-after")).toBe("1");
	expect(refused.headers.get("cache-control")).toBe("no-store");
	expect(await refused.json()).toEqual({ error: "busy" });
	release!();
	release = undefined;
	for (const response of await Promise.all(queued)) expect(response.status).toBe(404);
	expect((await fetch(url(`${tiles}/7/1/1/0`), { headers: auth })).status).toBe(200);
	const failing = explorerFeeds({ ...reader, tile: () => Promise.reject(new Error("synthetic timeout")) });
	const failed = await failing.tile("7/1/1/0", false);
	expect(failed.status).toBe(503);
	expect(failed.headers.get("retry-after")).toBe("1");
	expect(failed.headers.get("cache-control")).toBe("no-store");
});

test("/explorer serves the React shell", async () => {
	for (const ui of [tokenUi, trustedUi]) {
		const page = await fetch(url("/explorer", ui), { redirect: "manual" });
		expect(page.status).toBe(200);
		expect(page.headers.get("cache-control")).toBe("no-store");
		expect(await page.text()).toMatch(/src="\/next\/\w+\/app\.js"/);
	}
});

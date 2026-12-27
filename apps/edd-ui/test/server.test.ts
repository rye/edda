import { afterAll, beforeAll, expect, test } from "bun:test";
import { mkdtemp, mkdir, readFile, rm, symlink, writeFile } from "node:fs/promises";
import { runInNewContext } from "node:vm";
import { connect } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { start } from "../src/server";
import { sections } from "../src/next/backend/sections";
import { readStream, reconnect } from "../src/next/stream";

const token = "synthetic-reader-credential-only";
const feed = "/v1/dashboard/galaxy/coverage";
const events = "/v1/dashboard/events";
const streamPath = "/v1/dashboard/announcements";
const wsPath = "/v1/dashboard/announcements/ws";
const auth = { authorization: `Bearer ${token}` };
/** The page's script, whose path has the hash of the build. */
const script = /src="\/next\/[0-9a-f]{16}\/app\.js"/;
const bridgeTag = '<script src="/next/legacy-bridge.js" defer></script>';
const fixtureShell = "<html><head><title>Legacy fixture</title></head><body></body></html>";
const shellPaths = ["/", "/galaxy", "/explorer", "/search", "/commander", "/system/18446744073709551615", "/station/3700000001", "/backend", ...sections.map(({ id }) => `/backend/${id}`)];
let directory: string;
let stub: ReturnType<typeof Bun.serve>;
let tokenUi: Awaited<ReturnType<typeof start>>;
let trustedUi: Awaited<ReturnType<typeof start>>;
let finishStream: () => void;
let upstreamFinished = false;
const refusedStreams = new Set<number>();

beforeAll(async () => {
	directory = await mkdtemp(join(tmpdir(), "edd-ui-http-"));
	await mkdir(join(directory, "icons"));
	await writeFile(join(directory, "index.html"), fixtureShell);
	await writeFile(join(directory, "app.js"), "// first revision");
	await writeFile(join(directory, "sw.js"), "// service worker");
	await writeFile(join(directory, "icons", "icon.svg"), "<svg/>");
	await writeFile(join(directory, "hidden.rs"), "private fixture");
	await writeFile(join(directory, ".hidden.js"), "private fixture");
	await symlink(join(directory, "hidden.rs"), join(directory, "linked.js"));
	await writeFile(join(directory, "reader.token"), ` ${token}\n`);
	stub = Bun.serve({
		hostname: "127.0.0.1", port: 0,
		async fetch(request, server) {
			const url = new URL(request.url);
			if (url.pathname === wsPath) {
				if (request.headers.get("origin") !== server.url.origin ||
					request.headers.get("host") !== server.url.host || request.headers.has("authorization")) return new Response(null, { status: 403 });
				if (server.upgrade(request, { data: undefined, headers: { "sec-websocket-protocol": "edd-test" } })) return;
				return new Response(null, { status: 400 });
			}
			if (url.pathname === streamPath) {
				const encode = new TextEncoder();
				const stream = new ReadableStream({
					start(controller) {
						controller.enqueue(encode.encode("data: first\n\n"));
						finishStream = () => {
							upstreamFinished = true;
							controller.enqueue(encode.encode("data: second\n\n"));
							controller.close();
						};
					},
				});
				return new Response(stream, { headers: { "content-type": "text/event-stream" } });
			}
			const refusal = Number(url.searchParams.get("refuse"));
			if (url.pathname === events && (refusal === 401 || refusal === 403)) {
				server.timeout(request, 0);
				return new Response(new ReadableStream({
					start(controller) { controller.enqueue(new Uint8Array([32])); },
					cancel() { refusedStreams.add(refusal); },
				}), { status: refusal });
			}
			if (url.pathname === events && request.headers.get("origin") !== server.url.origin) {
				return new Response(null, { status: 403 });
			}
			if (url.pathname === events && request.headers.has("authorization")) return new Response(null, { status: 401 });
			return Response.json({
				path: url.pathname, query: url.search, body: await request.text(),
				authForwarded: request.headers.get("authorization") === auth.authorization,
				forwardingHeader: request.headers.has("x-forwarded-host"),
				...(url.pathname !== "/v1/example" || request.headers.has("x-forwarded-for")) && { callers: request.headers.get("x-forwarded-for") },
			}, { headers: { connection: "x-hop", "x-hop": "upstream only" } });
		},
		websocket: {
			open(ws) { ws.send("ready"); },
			message(ws, message) { ws.send(message); },
		},
	});
	const config = { hostname: "127.0.0.1", port: 0, dashboardDir: directory, upstream: stub.url };
	tokenUi = await start({ ...config, trustedDevices: false, readerTokenFile: join(directory, "reader.token") });
	trustedUi = await start({ ...config, trustedDevices: true });
});
afterAll(async () => {
	await tokenUi?.close();
	await trustedUi?.close();
	await stub?.stop(true);
	if (directory) await rm(directory, { recursive: true, force: true });
});

function rawGet(url: URL, path: string, extra: string[] = [], host = url.host) {
	return new Promise<string>((resolve, reject) => {
		const socket = connect({ port: Number(url.port), host: "127.0.0.1" }, () => {
			socket.write([`GET ${path} HTTP/1.1`, `Host: ${host}`, "Connection: close", ...extra, "", ""].join("\r\n"));
		});
		const chunks: Buffer[] = [];
		socket.on("data", chunk => chunks.push(Buffer.from(chunk)));
		socket.on("end", () => resolve(Buffer.concat(chunks).toString()));
		socket.on("error", reject);
	});
}

for (const status of [401, 403]) {
	test(`proxied ${status} aborts the upstream body and invokes onRefused`, async () => {
		const signal = AbortSignal.timeout(2000);
		const path = new URL(`${events}?refuse=${status}`, tokenUi.server.url).href;
		let refused = false;
		await reconnect(signal, () => readStream(path, signal, token, () => {}),
			() => { throw new Error("Unexpected retry"); },
			() => { refused = true; });
		expect(refused).toBe(true);
		// Cancel promptly: an uncanceled refused body is otherwise released about a second later.
		for (let attempt = 0; attempt < 20 && !refusedStreams.has(status); attempt++) await Bun.sleep(10);
		expect(refusedStreams.has(status)).toBe(true);
	});
}

test("legacy allowlist, secured headers, reloads, session, and React routes", async () => {
	const url = tokenUi.server.url;
	const shell = await fetch(new URL("/dashboard", url));
	expect(await shell.text()).toContain("Legacy fixture");
	expect(shell.headers.get("cache-control")).toBe("no-store");
	expect(shell.headers.get("content-security-policy")).toContain("script-src 'self'");
	expect(shell.headers.get("x-content-type-options")).toBe("nosniff");
	expect(shell.headers.get("referrer-policy")).toBe("no-referrer");
	expect((await fetch(new URL("/dashboard/sw.js", url))).headers.get("service-worker-allowed")).toBe("/dashboard");
	expect((await fetch(new URL("/dashboard/icons/icon.svg", url))).status).toBe(200);
	for (const path of ["hidden.rs", "galaxy/snapshots.sql", ".hidden.js", "linked.js", "icons/%2e%2e%2fapp.js", "icons/nested/icon.svg", "index.html"]) {
		expect((await fetch(new URL(`/dashboard/${path}`, url))).status).toBe(404);
	}
	for (const path of ["/dashboard/../app.js", "/dashboard/icons/%2e%2e/hidden.rs"]) {
		expect(await rawGet(url, path)).toMatch(/^HTTP\/1\.1 404 /);
	}
	expect(await (await fetch(new URL("/dashboard/app.js", url))).text()).toBe("// first revision");
	await writeFile(join(directory, "app.js"), "// second revision");
	expect(await (await fetch(new URL("/dashboard/app.js", url))).text()).toBe("// second revision");
	expect(await (await fetch(new URL("/dashboard/session", url))).json()).toEqual({ trusted_devices: false });
	expect(await (await fetch(new URL("/dashboard/session", trustedUi.server.url))).json()).toEqual({ trusted_devices: true });
	for (const path of shellPaths) {
		const page = await fetch(new URL(path, url), { redirect: "manual" });
		expect(page.status).toBe(200);
		expect(page.headers.get("content-security-policy")).toBe(shell.headers.get("content-security-policy"));
		expect(page.headers.get("cache-control")).toBe("no-store");
		expect(await page.text()).toMatch(script);
	}
	const html = await (await fetch(new URL("/explorer", url))).text();
	// Without its scripts, the page itself has to say what to do. A link would lose the token in `/enroll#…`.
	expect(html).toContain("Reload the page in your browser");
	expect(html).not.toContain("<a ");
	const text = async (path: string) => {
		const file = await fetch(new URL(path, url));
		expect([path, file.status, file.headers.get("cache-control")]).toEqual([path, 200, "public, max-age=31536000, immutable"]);
		expect(file.headers.get("content-type")).toStartWith(path.endsWith(".css") ? "text/css" : "text/javascript");
		expect(file.headers.get("content-security-policy")).toContain("style-src 'self'");
		return file.text();
	};
	const named = [...html.matchAll(/(?:src|href)="(\/next\/[^"]+)"/g)].map(([, path]) => path!);
	const first = await Promise.all(named.map(text));
	// The page names everything that it needs at first, so that the browser asks for it at once.
	const base = named[0]!.slice(0, named[0]!.lastIndexOf("/") + 1);
	for (const [, path] of first.join("").matchAll(/from\s*"\.\/([^"]+)"/g)) expect(named).toContain(base + path);
	// Maintenance and the orrery are parts of their own, which load when somebody opens them.
	const parts = [...new Set(first.join("").match(/chunk-\w+\.js/g))].map(name => base + name).filter(path => !named.includes(path));
	const later = (await Promise.all(parts.map(text))).join("");
	for (const only of ["Write speed", "uniform float glare"]) {
		expect(first.join("")).not.toContain(only);
		expect(later).toContain(only);
	}
	// A page of an earlier build doesn't get parts of this one.
	for (const path of ["/next/app.js", "/next/0123456789abcdef/app.js"]) expect((await fetch(new URL(path, url))).status).toBe(404);
	for (const [alias, path] of [["/next", "/"], ["/next/backfill", "/backend/backfill"], ["/next/galaxy", "/galaxy"]]) {
		const response = await fetch(new URL(alias, url));
		expect(new URL(response.url).pathname).toBe(path);
		expect(await response.text()).toMatch(script);
	}
});

test("earlier paths redirect into Backend once and keep the query", async () => {
	const moves = [["/backfill", "/backend/backfill"], ["/events", "/backend/events"], ["/ingest", "/backend/ingest"],
		["/storage", "/backend/storage"], ["/next/backfill", "/backend/backfill"], ["/backend/", "/backend"],
		["/backend/ingest/", "/backend/ingest"]];
	for (const [from, to] of moves) for (const query of ["", "?system=18446744073709551615&note=a%20b"]) {
		for (const method of ["GET", "HEAD"]) {
			const response = await fetch(new URL(from + query, tokenUi.server.url), { method, redirect: "manual" });
			expect([from, response.status, response.headers.get("location")]).toEqual([from, 302, to + query]);
		}
	}
});

test("any well-formed section slug gets the shell and other backend paths are absent", async () => {
	const status = async (path: string) => (await fetch(new URL(path, tokenUi.server.url), { redirect: "manual" })).status;
	for (const path of ["/backend/query-performance", "/backend/not-a-section", "/backend/timing?x=1"]) expect(await status(path)).toBe(200);
	for (const path of ["/backend/Ingest", "/backend/-a", "/backend/a-", "/backend/a--b", "/backend/1a", "/backend/a/b", "/backend/a.js",
		"/backend/%2e%2e%2fx", "/backend//", "/backend/a//", "/backends"]) expect([path, await status(path)]).toEqual([path, 404]);
	expect((await fetch(new URL("/backend/ingest", tokenUi.server.url), { method: "POST" })).status).toBe(404);
});

test("React PWA scope and theme match the dashboard shell", async () => {
	const url = tokenUi.server.url;
	const manifest = await (await fetch(new URL("/manifest.webmanifest", url))).json();
	const home = await (await fetch(url)).text();
	const css = await (await fetch(new URL(home.match(/href="([^"]+\.css)"/)![1]!, url))).text();
	expect(manifest.scope).toBe("/");
	expect(manifest.id).toBe("/events");
	expect(manifest.icons).toContainEqual(expect.objectContaining({ type: "image/svg+xml" }));
	expect(manifest.icons).toContainEqual(expect.objectContaining({ sizes: "512x512", purpose: "any maskable" }));
	expect(manifest.start_url).toBe("/");
	// The styles of components come last, so that they win over the ones for plain elements and shared classes.
	const firstModule = css.search(/\.(?:badge|banner|button|chart|hero|panel|slot|table|tabs)_[\w-]{6}\b/);
	expect(firstModule).toBeGreaterThan(Math.max(...["button:disabled", ".panel,", ".explorer-stage", ".search-results"].map(rule => css.lastIndexOf(rule))));
	for (const rule of ["button:disabled", ".panel,", ".explorer-stage", ".search-results"]) expect(css).toContain(rule);
	expect(css.match(/:root\s*\{[^}]*--background:\s*(#[\da-f]+)/)?.[1]).toBe(manifest.theme_color);
	for (const route of shellPaths) {
		const html = await (await fetch(new URL(route, url))).text();
		expect(html).toContain(`<meta name="theme-color" content="${manifest.theme_color}">`);
		expect(html).toContain('href="/manifest.webmanifest"');
		expect(html).toBe(home);
	}
	for (const [path, type] of [["/manifest.webmanifest", "application/manifest+json"], ["/sw.js", "text/javascript"]]) {
		const head = await fetch(new URL(path, url), { method: "HEAD" });
		expect(head.status).toBe(200);
		expect(head.headers.get("content-type")).toStartWith(type!);
		expect(await head.text()).toBe("");
	}
	const listeners = new Map<string, (event: unknown) => void>();
	runInNewContext(await (await fetch(new URL("/sw.js", url))).text(), {
		URL, self: { location: url, addEventListener: (name: string, listener: (event: unknown) => void) => listeners.set(name, listener) },
	});
	for (const path of ["/v1/dashboard/events", "/health", "/health/ready"]) {
		listeners.get("fetch")!({
			request: new Request(new URL(path, url)),
			respondWith() { throw new Error(`Worker intercepted ${path}`); },
		});
	}
});

for (const [hash, route] of [["events", "/backend/events"], ["commander", "/commander"], ["ingest", "/backend/ingest"],
	["storage", "/backend/storage"], ["backfill", "/backend/backfill"], ["galaxy", "/explorer"]]) {
	test(`the injected bridge opens ${route} from a legacy hash or tab click`, async () => {
		const url = tokenUi.server.url;
		const html = await (await fetch(new URL(`/dashboard#${hash}`, url))).text();
		expect(html).toContain(bridgeTag);
		const script = await (await fetch(new URL("/next/legacy-bridge.js", url))).text();
		for (const direct of [true, false]) {
			const destinations: string[] = [];
			let click: (() => void) | undefined;
			runInNewContext(script, {
				location: {
					hash: direct ? `#${hash}` : "",
					search: "?system=1",
					replace: (path: string) => destinations.push(path),
					assign: (path: string) => destinations.push(path),
				},
				document: { getElementById: (id: string) => id === `view-${hash}` ? {
					addEventListener: (_name: string, listener: (event: Event) => void) => {
						click = () => listener(new Event("click"));
					},
				} : null },
				window: { addEventListener() {} },
			});
			if (!direct) click!();
			expect(destinations).toEqual([`${route}?system=1`]);
		}
	});
}

test("Bun injects exactly one external bridge into the legacy shell and serves all other assets verbatim", async () => {
	const url = tokenUi.server.url;
	for (const path of ["/dashboard", "/dashboard/"]) {
		const response = await fetch(new URL(path, url));
		const body = await response.text();
		expect(body.split(bridgeTag)).toHaveLength(2);
		expect(body).toBe(fixtureShell.replace("</head>", bridgeTag + "</head>"));
		expect(await (await fetch(new URL(path, url), { method: "HEAD" })).text()).toBe("");
	}
	const bridge = await fetch(new URL("/next/legacy-bridge.js", url));
	expect(bridge.headers.get("content-type")).toStartWith("text/javascript");
	expect(await bridge.text()).toContain("location.replace(path + location.search)");
	for (const asset of ["app.js", "sw.js", "icons/icon.svg"]) {
		const response = await fetch(new URL(`/dashboard/${asset}`, url));
		expect(Buffer.from(await response.arrayBuffer())).toEqual(await readFile(join(directory, asset)));
	}
	const filename = join(directory, "index.html");
	const noHead = Buffer.from("<h1>Legacy fixture</h1>\n");
	try {
		await writeFile(filename, noHead);
		for (const path of ["/dashboard", "/dashboard/"]) {
			const response = await fetch(new URL(path, url));
			expect(response.status).toBe(200);
			expect(Buffer.from(await response.arrayBuffer())).toEqual(noHead);
		}
	} finally {
		await writeFile(filename, fixtureShell);
	}
});

test("native token auth accepts one correct bearer and rejects repeated Authorization lines", async () => {
	const server = tokenUi.server;
	const url = new URL(feed, server.url);
	expect((await fetch(url)).status).toBe(401);
	expect((await fetch(url, { headers: { authorization: "bearer wrong" } })).status).toBe(401);
	expect(await (await fetch(url, { headers: auth })).json()).toEqual({ status: "not_configured" });
	const imports = new URL("/v1/dashboard/galaxy/imports", server.url);
	expect((await fetch(imports)).status).toBe(401);
	expect(await (await fetch(imports, { headers: auth })).json()).toEqual({ status: "not_configured" });
	for (const path of ["/v1/galaxy/systems?q=sol", "/v1/galaxy/system/1"]) {
		expect((await fetch(new URL(path, server.url))).status).toBe(401);
		const proxied = await (await fetch(new URL(path, server.url), { headers: auth })).json();
		expect(proxied.authForwarded).toBe(true);
	}
	for (const duplicate of [auth.authorization, "Bearer synthetic-second-credential", ""]) {
		const raw = await rawGet(url, feed, [`Authorization: ${auth.authorization}`, `Authorization: ${duplicate}`]);
		expect(raw).toMatch(/^HTTP\/1\.1 (401|400) /);
	}
});

test("trusted mode checks origin at the edge and ignores credentials sent by the browser", async () => {
	const url = trustedUi.server.url;
	const headers = { origin: url.origin };
	expect((await fetch(new URL(feed, url), { headers })).status).toBe(200);
	for (const authorization of [auth.authorization, "Bearer stale-synthetic-credential", "", "malformed"]) {
		expect((await fetch(new URL(feed, url), { headers: { authorization } })).status).toBe(200);
		// The upstream fixture refuses any Authorization on this path.
		expect((await fetch(new URL(events, url), { headers: { ...headers, authorization } })).status).toBe(200);
	}
	for (const path of [feed, events, wsPath, "/v1/galaxy/systems?q=Sol", "/v1/galaxy/system/18446744073709551615"]) {
		for (const headers of [new Headers({ origin: "http://other.test" }), new Headers({ "sec-fetch-site": "cross-site" })]) {
			const response = await fetch(new URL(path, url), { headers });
			expect(response.status).toBe(403);
			expect(await response.json()).toEqual({ error: "dashboard_origin_refused" });
		}
	}
	// Changes need a same-origin Origin in trusted mode and refuse cross-site requests in both modes.
	for (const path of ["/v1/dashboard/maintenance", "/v1/dashboard/commander/expeditions"]) {
		for (const [ui, headers] of [[trustedUi, {}], [trustedUi, { "sec-fetch-site": "cross-site" }], [tokenUi, { ...auth, "sec-fetch-site": "cross-site" }]] as const) {
			const response = await fetch(new URL(path, ui.server.url), {
				method: "POST", headers: { ...headers, "content-type": "application/json" }, body: "{}",
			});
			expect(response.status).toBe(403);
			expect(await response.json()).toEqual({ error: "dashboard_origin_refused" });
		}
	}
	expect((await fetch(new URL(events, url), { headers })).status).toBe(200);
	expect((await fetch(new URL(events, tokenUi.server.url))).status).toBe(401);
});

test("trusted mode identifies itself upstream on dashboard routes only and rereads its token", async () => {
	const file = join(directory, "rotating.token");
	const ui = await start({ hostname: "127.0.0.1", port: 0, dashboardDir: directory, upstream: stub.url, trustedDevices: true, readerTokenFile: file });
	const forwarded = async (path: string, init?: RequestInit) =>
		(await (await fetch(new URL(path, ui.server.url), init)).json()).authForwarded;
	const search = { method: "POST", body: "{}", headers: { origin: ui.server.url.origin, authorization: "Bearer stale-synthetic-credential" } };
	try {
		// A missing token file does not stop an open dashboard.
		expect(await forwarded("/v1/dashboard/database")).toBe(false);
		await writeFile(file, token);
		expect(await forwarded("/v1/dashboard/database")).toBe(true);
		expect(await forwarded("/v1/galaxy/system/1")).toBe(true);
		expect(await forwarded("/v1/dashboard/commander/unsold-data")).toBe(true);
		expect(await forwarded("/v1/dashboard/search/galaxy/systems", search)).toBe(true);
		expect(await forwarded("/v1/dashboard/maintenance", search)).toBe(true);
		expect(await forwarded("/v1/dashboard/commander/expeditions", search)).toBe(true);
		for (const path of ["/v1/commander/context", "/v1/commander/unsold-data", "/v1/collector/events", "/v1/galaxy/find-station"]) {
			expect(await forwarded(path, { method: "POST", body: "{}" })).toBe(false);
		}
		const foreign = await fetch(new URL("/v1/dashboard/maintenance", ui.server.url), { ...search, headers: { origin: "https://foreign.example" } });
		expect(foreign.status).toBe(403);
		await writeFile(file, "short");
		expect(await forwarded("/v1/dashboard/database")).toBe(false);
	} finally {
		await ui.close();
	}
});

function rawUpgrade(url: URL, path: string, extra: string[] = []) {
	return new Promise<string>((resolve, reject) => {
		const socket = connect({ port: Number(url.port), host: "127.0.0.1" }, () => {
			socket.write([
				`GET ${path} HTTP/1.1`, `Host: ${url.host}`, "Connection: Upgrade", "Upgrade: websocket",
				"Sec-WebSocket-Version: 13", "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==", ...extra, "", "",
			].join("\r\n"));
		});
		socket.setTimeout(2000, () => socket.destroy(new Error("upgrade timed out")));
		socket.once("data", chunk => {
			resolve(Buffer.from(chunk).toString().split("\r\n")[0]);
			socket.destroy();
		});
		socket.on("error", reject);
	});
}

test("WebSocket upgrades require a same-origin Origin in both modes", async () => {
	for (const ui of [tokenUi, trustedUi]) {
		const url = ui.server.url;
		for (const extra of [[], ["Origin: http://other.test"], ["Origin: null"], [`Origin: ${url.origin}`, "Sec-Fetch-Site: cross-site"]]) {
			expect(await rawUpgrade(url, wsPath, [...extra, `Authorization: ${auth.authorization}`])).toMatch(/^HTTP\/1\.1 403 /);
		}
	}
	expect(await rawUpgrade(trustedUi.server.url, wsPath, [`Origin: ${trustedUi.server.url.origin}`, "Sec-WebSocket-Protocol: edd-test"])).toMatch(/^HTTP\/1\.1 101 /);
});

test("malformed Host is a 400, not a 500", async () => {
	expect(await rawGet(tokenUi.server.url, "/v1/example", [], "x/y?")).toMatch(/^HTTP\/1\.1 400 /);
});

test("proxies request and response, health routes, and strips hop-by-hop headers", async () => {
	const url = tokenUi.server.url;
	const response = await fetch(new URL("/v1/example?q=one", url), {
		method: "POST", body: "synthetic input", headers: { ...auth, "x-forwarded-host": "untrusted.test" },
	});
	expect(response.headers.has("x-hop")).toBe(false);
	expect(await response.json()).toEqual({
		path: "/v1/example", query: "?q=one", body: "synthetic input", authForwarded: true, forwardingHeader: false,
	});
	expect((await fetch(new URL("/health/ready", url))).status).toBe(200);
});

test("only public searches say who asked, after whatever the caller claims", async () => {
	const callers = async (path: string) => (await (await fetch(new URL(path, tokenUi.server.url), { headers: { ...auth, "x-forwarded-for": "192.0.2.1" } })).json()).callers;
	expect(await callers("/v1/public/search")).toBe("192.0.2.1, 127.0.0.1");
	expect(await callers("/v1/other")).toBeNull();
});

test("streams the first SSE event before the upstream ends", async () => {
	const response = await fetch(new URL(streamPath, trustedUi.server.url), { signal: AbortSignal.timeout(2000) });
	const reader = response.body!.getReader();
	try {
		expect(response.headers.get("content-type")).toBe("text/event-stream");
		expect(new TextDecoder().decode((await reader.read()).value)).toBe("data: first\n\n");
		expect(upstreamFinished).toBe(false);
		finishStream();
		expect(new TextDecoder().decode((await reader.read()).value)).toBe("data: second\n\n");
		expect((await reader.read()).done).toBe(true);
	} finally {
		await reader.cancel();
	}
});

test("bridges WebSocket text and binary in both directions and closes cleanly", async () => {
	const base = trustedUi.server.url;
	const url = new URL(wsPath, base);
	url.protocol = "ws:";
	const BunWebSocket = WebSocket as unknown as new (url: URL, options: Bun.WebSocketOptions) => WebSocket;
	const ws = new BunWebSocket(url, { headers: { origin: base.origin }, protocols: ["edd-test"] });
	ws.binaryType = "arraybuffer";
	try {
		const result = await new Promise<{ values: unknown[]; code: number }>((resolve, reject) => {
			const values: unknown[] = [];
			ws.addEventListener("error", () => reject(new Error("bridge failed")));
			ws.addEventListener("message", ({ data }) => {
				values.push(typeof data === "string" ? data : [...new Uint8Array(data)]);
				if (values.length === 1) ws.send("from client");
				if (values.length === 2) ws.send(new Uint8Array([21, 42]));
				if (values.length === 3) ws.close(1000);
			});
			ws.addEventListener("close", event => resolve({ values, code: event.code }));
		});
		expect(ws.protocol).toBe("edd-test");
		expect(result).toEqual({ values: ["ready", "from client", [21, 42]], code: 1000 });
	} finally {
		ws.close();
	}
});

test("unavailable upstream returns a redacted 502", async () => {
	const dead = Bun.serve({ hostname: "127.0.0.1", port: 0, fetch: () => new Response() });
	const upstream = dead.url;
	await dead.stop(true);
	const ui = await start({ hostname: "127.0.0.1", port: 0, dashboardDir: directory, upstream, trustedDevices: false });
	try {
		const response = await fetch(new URL("/health/ready", ui.server.url));
		expect(response.status).toBe(502);
		expect(await response.json()).toEqual({ error: "upstream_unavailable" });
	} finally {
		await ui.close();
	}
});

test("the galaxy directory proxy requires a reader credential in token mode", async () => {
	for (const path of ["/v1/galaxy/systems?q=Sol&limit=20", "/v1/galaxy/system/18446744073709551615"]) {
		const url = new URL(path, tokenUi.server.url);
		expect((await fetch(url)).status).toBe(401);
		const proxied = await fetch(url, { headers: auth });
		expect(proxied.status).toBe(200);
		expect(await proxied.json()).toMatchObject({
			path: url.pathname, query: url.search, authForwarded: true,
		});
	}
});

test("dashboard searches forward their body and only run for the dashboard's own origin", async () => {
	const body = '{"commodity":"gold","center":[0,0,0]}';
	const send = (ui: typeof trustedUi, path: string, headers: Record<string, string>) =>
		fetch(new URL(path, ui.server.url), { method: "POST", headers: { "content-type": "application/json", ...headers }, body });
	for (const path of ["/v1/dashboard/search/galaxy/markets", "/v1/dashboard/search/galaxy/stations", "/v1/dashboard/search/galaxy/systems"]) {
		const own = { origin: trustedUi.server.url.origin, "sec-fetch-site": "same-origin" };
		const trusted = await send(trustedUi, path, own);
		expect(trusted.status).toBe(200);
		expect(await trusted.json()).toMatchObject({ path, body, authForwarded: false });
		expect((await send(tokenUi, path, {})).status).toBe(401);
		expect(await (await send(tokenUi, path, auth)).json()).toMatchObject({ path, body, authForwarded: true });
		// Browsers attach Origin to every cross-origin POST, including forms and text/plain requests.
		for (const foreign of <Record<string, string>[]>[
			{ origin: "https://foreign.example" }, { origin: "null" }, { "sec-fetch-site": "cross-site" },
			{ ...own, origin: "https://foreign.example", "content-type": "text/plain" },
		]) {
			const refused = await send(trustedUi, path, foreign);
			expect(refused.status).toBe(403);
			expect(await refused.json()).toEqual({ error: "dashboard_origin_refused" });
		}
	}
});

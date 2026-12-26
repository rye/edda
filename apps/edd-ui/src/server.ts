import { dashboardAccess } from "./access";
import { movedSections, sectionSlug } from "./backend-paths";
import type { Config } from "./config";
import { explorerPath, explorerTilesPrefix, type ExplorerReader } from "./explorer";
import { galaxy } from "./galaxy";
import { dashboardAsset, json, originRefused, secured } from "./http";
import { proxyHttp, proxyWebSocket, upstreamUnavailable, websocket, type Bridge } from "./proxy";

// The Rust server (edd-ui) compiles in the same two files.
const manifest = await Bun.file(`${import.meta.dir}/next/manifest.json`).text();
const nextPage = await Bun.file(`${import.meta.dir}/next/page.html`).text();

const reactRoutes = new Set(["/", "/galaxy", "/explorer", "/search", "/commander", "/backend"]);
const aliases = new Map([
	["/next", "/"], ["/next/", "/"], ["/next/backfill", "/backend/backfill"], ["/next/galaxy", "/galaxy"], ["/backend/", "/backend"],
	...movedSections.map((id): [string, string] => [`/${id}`, `/backend/${id}`]),
]);

/** The client names unknown sections, so any well-formed one gets the shell. */
function isSection(path: string) {
	return path.startsWith("/backend/") && sectionSlug.test(path.slice("/backend/".length));
}

async function script(entry: string) {
	const bundle = await Bun.build({
		entrypoints: [`${import.meta.dir}/${entry}`],
		target: "browser",
		minify: true,
		define: { "process.env.NODE_ENV": '"production"' },
	});
	if (!bundle.success || bundle.outputs.length !== 1) throw new Error(`cannot build ${entry}`);
	return bundle.outputs[0]!;
}

// Tests may substitute the explorer's database reader.
export async function start(config: Config, explorer?: ExplorerReader) {
	const access = await dashboardAccess(config);
	const app = await script("next.tsx");
	// The orrery's 3D view is large, and only loaded by whoever looks at a system.
	const orrery = await script("next/orrery/engine.ts");
	const galaxyFeeds = await galaxy(config.database, config.dashboardSyncDir, config.scanTimeoutMs, explorer);
	const server = Bun.serve<Bridge>({
		hostname: config.hostname,
		port: config.port,
		websocket,
		development: false,
		error: () => json('{"error":"internal_error"}', 500),
		async fetch(request, server) {
			let incoming: URL;
			try {
				incoming = new URL(request.url);
			} catch {
				return json('{"error":"bad_request"}', 400);
			}
			const path = incoming.pathname;
			const head = request.method === "HEAD";
			const read = head || request.method === "GET";
			if (read && path === "/manifest.webmanifest") {
				return secured(head ? null : manifest, 200, { "content-type": "application/manifest+json" });
			}
			if (read && path === "/sw.js") {
				return secured(head ? null : Bun.file(`${import.meta.dir}/next/sw.js`), 200,
					{ "content-type": "text/javascript; charset=utf-8" });
			}
			if (read && path === "/dashboard/session") {
				return json(head ? "" : JSON.stringify({ trusted_devices: config.trustedDevices }));
			}
			if (read && (path === "/dashboard" || path.startsWith("/dashboard/"))) {
				return dashboardAsset(config.dashboardDir, path, head);
			}
			if (read && (path === "/next/app.css" || path === "/next/orrery.css")) {
				return secured(head ? null : Bun.file(`${import.meta.dir}/next/${path === "/next/app.css" ? "app.css" : "orrery/orrery.css"}`), 200,
					{ "content-type": "text/css; charset=utf-8" });
			}
			if (read && (path === "/next/app.js" || path === "/next/orrery.js")) {
				return secured(head ? null : path === "/next/app.js" ? app : orrery, 200, { "content-type": "text/javascript; charset=utf-8" });
			}
			if (read && path === "/next/legacy-bridge.js") {
				return secured(head ? null : Bun.file(`${import.meta.dir}/next/legacy-bridge.js`), 200,
					{ "content-type": "text/javascript; charset=utf-8" });
			}
			const alias = aliases.get(path) ?? (path.endsWith("/") && isSection(path.slice(0, -1)) ? path.slice(0, -1) : undefined);
			if (read && alias) return secured(null, 302, { location: alias + incoming.search });
			if (read && (reactRoutes.has(path) || isSection(path))) {
				return secured(head ? null : nextPage, 200, { "content-type": "text/html; charset=utf-8" });
			}

			const dashboard = path.startsWith("/v1/dashboard/") ||
				path === "/v1/galaxy/systems" || path.startsWith("/v1/galaxy/system/");
			const upgrade = request.headers.get("upgrade")?.toLowerCase() === "websocket";
			const maintenance = path === "/v1/dashboard/maintenance" && request.method === "POST";
			if (dashboard && (config.trustedDevices || upgrade || maintenance) && originRefused(request.headers, upgrade || (maintenance && config.trustedDevices))) {
				return json('{"error":"dashboard_origin_refused"}', 403);
			}
			const feed = galaxyFeeds.native.get(path);
			const tile = path.startsWith(explorerTilesPrefix);
			if (feed || tile || path === explorerPath) {
				if (!read) return secured(null, 405, { allow: "GET, HEAD" });
				if (!access.allows(request.headers, { method: request.method, path, native: true })) return secured(null, 401);
				if (tile) return galaxyFeeds.explorer.tile(path.slice(explorerTilesPrefix.length), head);
				if (!feed) return galaxyFeeds.explorer.manifest(head, incoming.searchParams);
				const { body, status } = await feed(incoming.searchParams);
				return json(head ? "" : body, status);
			}
			if (path.startsWith("/v1/") || path === "/health" || path.startsWith("/health/")) {
				// Keep an upstream in trusted mode from expanding the token-mode edge.
				if (dashboard && !access.allows(request.headers, { method: request.method, path, native: false })) return secured(null, 401);
				if (!config.upstream) return upstreamUnavailable();
				const url = new URL(config.upstream);
				url.pathname = path;
				url.search = incoming.search;
				server.timeout(request, 0);
				const identity = dashboard ? { authorization: await access.upstream(request.headers) } : undefined;
				return upgrade ? proxyWebSocket(request, url, identity, server) : proxyHttp(request, url, identity);
			}
			return secured(null, 404);
		},
	});
	return {
		server,
		async close() {
			await server.stop(true);
			await galaxyFeeds.close();
		},
	};
}

import { dashboardAccess } from "./access";
import { movedSections, sectionSlug } from "./backend-paths";
import type { Config } from "./config";
import { explorerPath, explorerTilesPrefix, type ExplorerReader } from "./explorer";
import { galaxy } from "./galaxy";
import { dashboardAsset, json, originRefused, secured } from "./http";
import { proxyHttp, proxyWebSocket, upstreamUnavailable, websocket, type Bridge } from "./proxy";

const theme = "#0c1622";
const manifest = {
	id: "/events", name: "Eddington Observatory", short_name: "Observatory",
	start_url: "/backend/events", scope: "/", display: "standalone", theme_color: theme, background_color: theme,
	icons: [
		{ src: "/dashboard/icons/icon.svg", sizes: "any", type: "image/svg+xml", purpose: "any" },
		{ src: "/dashboard/icons/icon-192.png", sizes: "192x192", type: "image/png", purpose: "any" },
		{ src: "/dashboard/icons/icon-512.png", sizes: "512x512", type: "image/png", purpose: "any maskable" },
	],
};

const nextPage = `<!doctype html>
<html lang="en">
<head>
	<meta charset="utf-8">
	<meta name="viewport" content="width=device-width, initial-scale=1">
	<meta name="theme-color" content="${theme}">
	<title>Eddington Observatory</title>
	<link rel="manifest" href="/manifest.webmanifest">
	<link rel="stylesheet" href="/next/app.css">
	<link rel="icon" href="/dashboard/icons/icon.svg">
	<script type="module" src="/next/app.js"></script>
</head>
<body>
	<div id="app"></div>
</body>
</html>`;

const reactRoutes = new Set(["/", "/galaxy", "/explorer", "/search", "/commander", "/backend"]);
const aliases = new Map([
	["/next", "/"], ["/next/", "/"], ["/next/backfill", "/backend/backfill"], ["/next/galaxy", "/galaxy"], ["/backend/", "/backend"],
	...movedSections.map((id): [string, string] => [`/${id}`, `/backend/${id}`]),
]);

/** The client names unknown sections, so any well-formed one gets the shell. */
function isSection(path: string) {
	return path.startsWith("/backend/") && sectionSlug.test(path.slice("/backend/".length));
}

// Tests may substitute the explorer's database reader.
export async function start(config: Config, explorer?: ExplorerReader) {
	const access = await dashboardAccess(config);
	const bundle = await Bun.build({
		entrypoints: [`${import.meta.dir}/next.tsx`],
		target: "browser",
		minify: true,
		define: { "process.env.NODE_ENV": '"production"' },
	});
	if (!bundle.success || bundle.outputs.length !== 1) throw new Error("cannot build the /next bundle");
	const [app] = bundle.outputs;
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
				return secured(head ? null : JSON.stringify(manifest), 200, { "content-type": "application/manifest+json" });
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
			if (read && path === "/next/app.css") {
				return secured(head ? null : Bun.file(`${import.meta.dir}/next/app.css`), 200,
					{ "content-type": "text/css; charset=utf-8" });
			}
			if (read && path === "/next/app.js") {
				return secured(head ? null : app, 200, { "content-type": "text/javascript; charset=utf-8" });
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

"use strict";

// Bump the version when changing the shell. Leave unrelated origin caches alone.
const CACHE_PREFIX = "edd-react-shell-";
const CACHE_NAME = CACHE_PREFIX + "v6";
const SHELL_PATHS = [
	"/", "/next/app.js", "/next/app.css", "/next/orrery.js",
	"/manifest.webmanifest", "/dashboard/icons/icon.svg",
	"/dashboard/icons/icon-192.png", "/dashboard/icons/icon-512.png",
];

// Every page is the same document, so "/" answers for them offline and the client
// router opens the path. The last four are earlier paths that the server redirects.
const PAGES = /^\/(?:galaxy|explorer|search|commander|account|backend(?:\/.*)?|system\/\d+|station\/\d+|backfill|events|ingest|storage)?\/?$/;

self.addEventListener("install", event => {
	event.waitUntil((async () => {
		const cache = await caches.open(CACHE_NAME);
		await cache.addAll(SHELL_PATHS.map(path => new Request(new URL(path, self.location.origin), {
			cache: "reload",
			credentials: "omit",
			redirect: "error",
		})));
	})());
});

self.addEventListener("activate", event => {
	event.waitUntil((async () => {
		const names = await caches.keys();
		await Promise.all(names.filter(name => name.startsWith(CACHE_PREFIX) && name !== CACHE_NAME)
			.map(name => caches.delete(name)));
		await self.clients.claim();
	})());
});

async function networkFirst(request) {
	let response;
	try {
		response = await fetch(request);
	} catch (error) {
		const cached = await caches.match(request, { cacheName: CACHE_NAME });
		if (cached) return cached;
		throw error;
	}
	if (response.status === 200 && !response.redirected && response.type === "basic") {
		try {
			const cache = await caches.open(CACHE_NAME);
			await cache.put(request, response.clone());
		} catch {
			// The online shell still works when cache storage is unavailable.
		}
	}
	return response;
}

async function networkOrShell(request) {
	try {
		// Pass redirects to the browser and leave pages uncached.
		return await fetch(request);
	} catch (error) {
		const shell = await caches.match(new URL("/", self.location.origin).href, { cacheName: CACHE_NAME });
		if (shell) return shell;
		throw error;
	}
}

self.addEventListener("fetch", event => {
	const { request } = event;
	const url = new URL(request.url);
	if (request.method !== "GET" || url.origin !== self.location.origin) return;
	if (!url.search && SHELL_PATHS.includes(url.pathname)) event.respondWith(networkFirst(request));
	else if (request.mode === "navigate" && PAGES.test(url.pathname)) event.respondWith(networkOrShell(request));
});

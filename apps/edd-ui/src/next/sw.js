"use strict";

// `bundle.ts` puts in where this build's files are, which of them each page needs, and the other
// parts. So each build has a cache of its own, with a page and the scripts that it names.
const BUILD = "/next/";
const FIRST = ["app.js", "app.css"];
const LATER = ["part.js"];
const BUILT = /^\/next\/[0-9a-f]{16}\//;
const CACHE_PREFIX = "edd-react-shell-";
const CACHE_NAME = CACHE_PREFIX + BUILD;
const SHELL_PATHS = [
	"/manifest.webmanifest", "/dashboard/icons/icon.svg",
	"/dashboard/icons/icon-192.png", "/dashboard/icons/icon-512.png",
];

// Every page is the same document, so "/" answers for them offline and the client
// router opens the path. The last four are earlier paths that the server redirects.
const PAGES = /^\/(?:galaxy|explorer|search|commander|account|backend(?:\/.*)?|system\/\d+|station\/\d+|backfill|events|ingest|storage)?\/?$/;

// The default cache mode takes what the page has just downloaded from the browser's own cache.
self.addEventListener("install", event => {
	event.waitUntil((async () => {
		const cache = await caches.open(CACHE_NAME);
		await cache.addAll(["/", ...FIRST.map(name => BUILD + name), ...SHELL_PATHS].map(path => new Request(new URL(path, self.location.origin), {
			credentials: "omit",
			redirect: "error",
		})));
	})());
});

// An idle page asks for the other parts. With them, it goes on working after the server has another build.
self.addEventListener("message", event => {
	if (event.data !== "parts") return;
	event.waitUntil((async () => {
		const cache = await caches.open(CACHE_NAME);
		const kept = new Set((await cache.keys()).map(({ url }) => new URL(url).pathname));
		await cache.addAll(LATER.map(name => BUILD + name).filter(path => !kept.has(path)));
	})().catch(() => { /* They load when somebody needs them. */ }));
});

// This waits until no page is left that an earlier worker answers, so none loses its files.
self.addEventListener("activate", event => {
	event.waitUntil((async () => {
		const names = await caches.keys();
		await Promise.all(names.filter(name => name.startsWith(CACHE_PREFIX) && name !== CACHE_NAME)
			.map(name => caches.delete(name)));
		await self.clients.claim();
	})());
});

const cached = request => caches.match(request, { cacheName: CACHE_NAME, ignoreVary: true });

async function networkFirst(request) {
	let response;
	try {
		response = await fetch(request);
	} catch (error) {
		const kept = await cached(request);
		if (kept) return kept;
		throw error;
	}
	await keep(request, response);
	return response;
}

/** The files of a build never change. A page can be of another build than this worker, which then may have a cache too. */
async function cacheFirst(request) {
	const kept = await caches.match(request, { ignoreVary: true });
	if (kept) return kept;
	const response = await fetch(request);
	if (new URL(request.url).pathname.startsWith(BUILD)) await keep(request, response);
	return response;
}

async function keep(request, response) {
	if (response.status === 200 && !response.redirected && response.type === "basic") {
		try {
			const cache = await caches.open(CACHE_NAME);
			await cache.put(request, response.clone());
		} catch {
			// The online shell still works when cache storage is unavailable.
		}
	}
}

async function networkOrShell(request) {
	try {
		// Pass redirects to the browser and leave pages uncached.
		return await fetch(request);
	} catch (error) {
		const shell = await cached(new URL("/", self.location.origin).href);
		if (shell) return shell;
		throw error;
	}
}

self.addEventListener("fetch", event => {
	const { request } = event;
	const url = new URL(request.url);
	if (request.method !== "GET" || url.origin !== self.location.origin) return;
	if (BUILT.test(url.pathname)) event.respondWith(cacheFirst(request));
	else if (!url.search && SHELL_PATHS.includes(url.pathname)) event.respondWith(networkFirst(request));
	else if (request.mode === "navigate" && PAGES.test(url.pathname)) event.respondWith(networkOrShell(request));
});

"use strict";

// Bump the version when changing the shell. Leave unrelated origin caches alone.
const CACHE_PREFIX = "edda-observatory-shell-";
const CACHE_NAME = CACHE_PREFIX + "v5";
const SHELL_PATHS = [
	"/dashboard",
	"/dashboard/",
	"/dashboard/app.js",
	"/dashboard/commander.js",
	"/dashboard/galaxy.js",
	"/dashboard/pwa.js",
	"/dashboard/voice.js",
	"/dashboard/style.css",
	"/dashboard/manifest.webmanifest",
	"/dashboard/icons/icon.svg",
	"/dashboard/icons/icon-180.png",
	"/dashboard/icons/icon-192.png",
	"/dashboard/icons/icon-512.png"
];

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

self.addEventListener("fetch", event => {
	const { request } = event;
	const url = new URL(request.url);
	if (request.method !== "GET" || url.origin !== self.location.origin ||
		url.search || !SHELL_PATHS.includes(url.pathname)) return;
	event.respondWith(networkFirst(request));
});

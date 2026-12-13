"use strict";

(() => {
	const routes = new Map([["#commander", "/commander"], ["#events", "/events"], ["#ingest", "/ingest"], ["#storage", "/storage"], ["#backfill", "/backfill"], ["#galaxy", "/galaxy"]]);
	function followHash() {
		const path = routes.get(location.hash);
		if (path) location.replace(path);
	}
	for (const [hash, path] of routes) {
		document.getElementById(`view-${hash.slice(1)}`)?.addEventListener("click", event => {
			event.stopImmediatePropagation();
			location.assign(path);
		}, { capture: true });
	}
	window.addEventListener("hashchange", followHash);
	followHash();
})();

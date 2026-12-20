"use strict";

const offlineNotice = document.getElementById("api-offline");

async function fetchDashboard(path, options) {
	try {
		const response = await fetch(path, options);
		if (response.ok && !options.signal?.aborted) offlineNotice.hidden = navigator.onLine !== false;
		return response;
	} catch (error) {
		if (!options.signal?.aborted) offlineNotice.hidden = false;
		throw error;
	}
}

if (navigator.onLine === false) offlineNotice.hidden = false;
window.addEventListener("offline", () => { offlineNotice.hidden = false; });
window.addEventListener("online", () => {
	if (!offlineNotice.hidden) {
		void fetchDashboard("/dashboard/session", { cache: "no-store", credentials: "omit", redirect: "error" })
			.catch(() => {});
	}
});

if ("serviceWorker" in navigator) {
	navigator.serviceWorker.register("/dashboard/sw.js", { scope: "/dashboard" }).catch(error => {
		console.warn("Eddington dashboard offline shell unavailable", error);
	});
}

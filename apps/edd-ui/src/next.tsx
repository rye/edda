import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { RouterProvider } from "@tanstack/react-router";
import { createRoot } from "react-dom/client";
// First, so that a component's own styles win over the shared ones.
import "./next/styles/index.css";
import { dashboardRouter } from "./next/shell";

const client = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: 0 } } });
const router = dashboardRouter();

const quietMs = 5_000, longestMs = 60_000;

/** Runs something once nothing has loaded for a while, or after a minute on a page that always loads something. */
function whenIdle(run: () => void) {
	const until = performance.now() + longestMs;
	let timer: number | undefined;
	const wait = () => {
		window.clearTimeout(timer);
		timer = window.setTimeout(() => {
			loads.disconnect();
			run();
		}, Math.min(quietMs, until - performance.now()));
	};
	const loads = new PerformanceObserver(wait);
	loads.observe({ type: "resource" });
	wait();
}

// What the worker keeps must not hold up the page. A worker that is already there answers from the start.
whenIdle(() => navigator.serviceWorker?.register("/sw.js", { scope: "/" }).then(registration => {
	// After an update, the worker of this page's build waits until the pages of the earlier one are closed.
	(registration.installing ?? registration.waiting ?? registration.active)?.postMessage("parts");
}).catch(error => {
	console.warn("Eddington dashboard offline shell unavailable", error);
}));

createRoot(document.getElementById("app")!).render(
	<QueryClientProvider client={client}><RouterProvider router={router} /></QueryClientProvider>,
);

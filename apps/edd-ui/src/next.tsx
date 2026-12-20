import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { RouterProvider } from "@tanstack/react-router";
import { createRoot } from "react-dom/client";
import { dashboardRouter } from "./next/shell";

const client = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: 0 } } });
const router = dashboardRouter();

navigator.serviceWorker?.register("/sw.js", { scope: "/" }).catch(error => {
	console.warn("Eddington dashboard offline shell unavailable", error);
});

createRoot(document.getElementById("app")!).render(
	<QueryClientProvider client={client}><RouterProvider router={router} /></QueryClientProvider>,
);

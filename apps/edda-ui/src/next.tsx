import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createRootRoute, createRoute, createRouter, Link, Outlet, RouterProvider } from "@tanstack/react-router";
import { useContext } from "react";
import { createRoot } from "react-dom/client";
import { DashboardAccess, sessionContext } from "./next/access";
import { BackfillView } from "./next/backfill-view";
import { useFeed, type CoverageFeed, type ImportFeed, type TimingFeed } from "./next/feeds";
import { GalaxyView } from "./next/galaxy-view";

const client = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: 0 } } });

function Dashboard() {
	return <>
		<header className="site-header">
			<div className="header-content">
				<span className="brand">Edda</span>
				<nav aria-label="Dashboard">
					<Link to="/galaxy" activeOptions={{ exact: true }}>Galaxy</Link>
					<Link to="/backfill" activeOptions={{ exact: true }}>Backfill</Link>
				</nav>
				<a className="legacy" href="/dashboard">Legacy dashboard</a>
			</div>
		</header>
		<main><DashboardAccess><Outlet /></DashboardAccess></main>
	</>;
}

function GalaxyRoute() {
	const coverage = useFeed<CoverageFeed>("coverage", useContext(sessionContext));
	return <GalaxyView {...coverage} />;
}

function BackfillRoute() {
	const credentials = useContext(sessionContext);
	const imports = useFeed<ImportFeed>("imports", credentials);
	const timing = useFeed<TimingFeed>("write-timing", credentials);
	return <BackfillView imports={imports.data} importStatus={imports.status} timing={timing.data} timingStatus={timing.status} />;
}

const root = createRootRoute({ component: Dashboard });
const home = createRoute({ getParentRoute: () => root, path: "/", component: GalaxyRoute });
const galaxy = createRoute({ getParentRoute: () => root, path: "/galaxy", component: GalaxyRoute });
const backfill = createRoute({ getParentRoute: () => root, path: "/backfill", component: BackfillRoute });
const router = createRouter({ routeTree: root.addChildren([home, galaxy, backfill]), basepath: "/next" });

createRoot(document.getElementById("app")!).render(
	<QueryClientProvider client={client}><RouterProvider router={router} /></QueryClientProvider>,
);

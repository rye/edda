import { createPortal } from "react-dom";
import { createRootRoute, createRoute, createRouter, defaultParseSearch, defaultStringifySearch, Link, Outlet, useRouterState, type RouterHistory } from "@tanstack/react-router";
import { useContext, useState } from "react";
import { DashboardAccess, sessionContext } from "./access";
import { BackfillView } from "./backend/backfill";
import { CommanderView } from "./commander-view";
import { EventsSession, EventsView } from "./events";
import { ExplorerRoute } from "./explorer-view";
import { useFeed, type CoverageFeed, type ImportFeed, type TimingFeed } from "./feeds";
import { IngestSession, IngestView } from "./ingest-view";
import { GalaxyDirectoryView } from "./galaxy-view";
import { SystemDirectory, SystemSearch } from "./system-directory";
import { StorageView } from "./storage-view";

function Dashboard() {
	const [searchSlot, setSearchSlot] = useState<HTMLDivElement | null>(null);
	// The explorer fills the viewport below the header and carries its own search box.
	const explorer = useRouterState({ select: state => state.location.pathname === "/explorer" });
	return <>
		<header className="site-header">
			<div className="header-content">
				<span className="brand">Edda</span>
				<nav aria-label="Dashboard">
					<Link to="/backfill" activeOptions={{ exact: true }}>Backfill</Link>
					<Link to="/galaxy" activeOptions={{ exact: true }}>Galaxy</Link>
					<Link to="/explorer" activeOptions={{ exact: true, includeSearch: false }}>Explorer</Link>
					<Link to="/events" activeOptions={{ exact: true }}>Live events</Link>
					<Link to="/commander" activeOptions={{ exact: true }}>Commander</Link>
					<Link to="/ingest" activeOptions={{ exact: true }}>Ingest</Link>
					<Link to="/storage" activeOptions={{ exact: true }}>Storage &amp; maintenance</Link>
				</nav>
				<div className="system-search-slot" ref={setSearchSlot} />
			</div>
		</header>
		<main className={explorer ? "explorer-main" : undefined}><DashboardAccess><SystemDirectory>
			{searchSlot && !explorer && createPortal(<SystemSearch />, searchSlot)}
			<EventsSession><IngestSession><Outlet /></IngestSession></EventsSession>
		</SystemDirectory></DashboardAccess></main>
	</>;
}

function GalaxyRoute() {
	const credentials = useContext(sessionContext);
	const coverage = useFeed<CoverageFeed>("coverage", credentials);
	// The timeline reads the live Spansh chain and import states from the imports feed.
	const imports = useFeed<ImportFeed>("imports", credentials);
	return <GalaxyDirectoryView {...coverage} imports={imports.data} />;
}

function BackfillRoute() {
	const credentials = useContext(sessionContext);
	const imports = useFeed<ImportFeed>("imports", credentials);
	const timing = useFeed<TimingFeed>("write-timing", credentials);
	return <BackfillView imports={imports.data} importStatus={imports.status} timing={timing.data} timingStatus={timing.status} />;
}

export function dashboardRouter(history?: RouterHistory) {
	const root = createRootRoute({ component: Dashboard });
	const home = createRoute({ getParentRoute: () => root, path: "/", component: BackfillRoute });
	const galaxy = createRoute({ getParentRoute: () => root, path: "/galaxy", component: GalaxyRoute });
	const backfill = createRoute({ getParentRoute: () => root, path: "/backfill", component: BackfillRoute });
	const events = createRoute({ getParentRoute: () => root, path: "/events", component: EventsView });
	const commander = createRoute({ getParentRoute: () => root, path: "/commander", component: CommanderView });
	const ingest = createRoute({ getParentRoute: () => root, path: "/ingest", component: IngestView });
	const storage = createRoute({ getParentRoute: () => root, path: "/storage", component: StorageView });
	const explorer = createRoute({ getParentRoute: () => root, path: "/explorer", component: ExplorerRoute });
	return createRouter({
		history,
		routeTree: root.addChildren([home, galaxy, backfill, events, commander, ingest, storage, explorer]),
		parseSearch: value => {
			const system = new URLSearchParams(value).get("system");
			const parsed = defaultParseSearch(value);
			return system === null ? parsed : { ...parsed, system };
		},
		stringifySearch: ({ system, ...rest }) => {
			const search = new URLSearchParams(defaultStringifySearch(rest));
			if (typeof system === "string") search.set("system", system);
			return search.size ? `?${search}` : "";
		},
	});
}

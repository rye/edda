import { createRootRoute, createRoute, createRouter, Link, Outlet, type RouterHistory } from "@tanstack/react-router";
import { useContext } from "react";
import { DashboardAccess, sessionContext } from "./access";
import { BackfillView } from "./backfill-view";
import { CommanderView } from "./commander-view";
import { EventsSession, EventsView } from "./events";
import { useFeed, type CoverageFeed, type ImportFeed, type TimingFeed } from "./feeds";
import { GalaxyView } from "./galaxy-view";

const legacyTabs = [
	["ingest", "Ingest"], ["storage", "Storage & maintenance"],
];

function Dashboard() {
	return <>
		<header className="site-header">
			<div className="header-content">
				<span className="brand">Edda</span>
				<nav aria-label="Dashboard">
					<Link to="/backfill" activeOptions={{ exact: true }}>Backfill</Link>
					<Link to="/galaxy" activeOptions={{ exact: true }}>Galaxy</Link>
					<Link to="/events" activeOptions={{ exact: true }}>Live events</Link>
					<Link to="/commander" activeOptions={{ exact: true }}>Commander</Link>
					{legacyTabs.map(([hash, label]) => <a key={hash} href={`/dashboard#${hash}`}>{label}</a>)}
				</nav>
			</div>
		</header>
		<main><DashboardAccess><EventsSession><Outlet /></EventsSession></DashboardAccess></main>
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

export function dashboardRouter(history?: RouterHistory) {
	const root = createRootRoute({ component: Dashboard });
	const home = createRoute({ getParentRoute: () => root, path: "/", component: BackfillRoute });
	const galaxy = createRoute({ getParentRoute: () => root, path: "/galaxy", component: GalaxyRoute });
	const backfill = createRoute({ getParentRoute: () => root, path: "/backfill", component: BackfillRoute });
	const events = createRoute({ getParentRoute: () => root, path: "/events", component: EventsView });
	const commander = createRoute({ getParentRoute: () => root, path: "/commander", component: CommanderView });
	return createRouter({ history, routeTree: root.addChildren([home, galaxy, backfill, events, commander]) });
}

import { createPortal } from "react-dom";
import { createRootRoute, createRoute, createRouter, defaultParseSearch, defaultStringifySearch, Link, Outlet, redirect, useRouterState, type RouterHistory } from "@tanstack/react-router";
import { useContext, useState } from "react";
import { movedSections } from "../backend-paths";
import { DashboardAccess, sessionContext, useAccessMode } from "./access";
import { AccountView, ConfirmView, EnrollView } from "./account";
import { BackendView } from "./backend/backend-view";
import { sections } from "./backend/sections";
import { PairView } from "./collectors";
import { CommanderView } from "./commander-view";
import { CommanderAccess, CommanderSelect } from "./commander-choice";
import { EventsSession } from "./events";
import { ExplorerRoute } from "./explorer-view";
import { mapFeed, useFeed, type CoverageFeed, type EddnStatusFeed, type ImportFeed } from "./feeds";
import { GalaxyDirectoryView } from "./galaxy-view";
import { SearchView } from "./search-view";
import { SystemDirectory, SystemSearch } from "./system-directory";

/** Top-level pages. Each needs a route below, and a path in `edd-ui/src/routes.rs` and in `reactRoutes` in `server.ts`. */
const pages = [
	{ to: "/galaxy", label: "Coverage" },
	{ to: "/explorer", label: "Explorer" },
	{ to: "/search", label: "Search" },
	{ to: "/commander", label: "Commander" },
	{ to: "/backend", label: "Maintenance" },
];

function Dashboard() {
	const [searchSlot, setSearchSlot] = useState<HTMLDivElement | null>(null);
	// The explorer fills the viewport below the header and carries its own search box.
	const path = useRouterState({ select: state => state.location.pathname });
	const explorer = path === "/explorer";
	const accounts = useAccessMode().data?.accounts;
	// Whoever opens a link may have no session.
	const fromLink = path === "/enroll" || path === "/confirm";
	// "/backend" redirects here, so following it from here must not add a history entry.
	const backendHome = path === `/backend/${sections[0].id}`;
	return <>
		<header className="site-header">
			<div className="header-content">
				<span className="brand">Eddington</span>
				<nav aria-label="Dashboard">
					{pages.map(({ to, label }) => <Link key={to} to={to} replace={to === "/backend" && backendHome}
						activeOptions={{ includeSearch: false }}>{label}</Link>)}
					{accounts && <Link to="/account">Account</Link>}
				</nav>
				<div className="system-search-slot" ref={setSearchSlot} />
			</div>
		</header>
		<main className={explorer ? "explorer-main" : undefined}>{fromLink ? <Outlet /> : <DashboardAccess><CommanderAccess><SystemDirectory>
			{searchSlot && createPortal(<><CommanderSelect />{!explorer && <SystemSearch />}</>, searchSlot)}
			{/* The collector stream stays open on every page: voice and Commander depend on it. */}
			<EventsSession><Outlet /></EventsSession>
		</SystemDirectory></CommanderAccess></DashboardAccess>}</main>
	</>;
}

function GalaxyRoute() {
	const credentials = useContext(sessionContext);
	const coverage = useFeed<CoverageFeed>(mapFeed(credentials), credentials);
	// The timeline reads the live Spansh chain and import states from the imports feed.
	const timeline = credentials.canMaintain !== false;
	const imports = useFeed<ImportFeed>("imports", credentials, timeline);
	const eddn = useFeed<EddnStatusFeed>("eddn-status", credentials, timeline);
	return <GalaxyDirectoryView {...coverage} timeline={timeline} imports={imports.data} eddn={eddn.data} eddnError={eddn.status} />;
}

export function dashboardRouter(history?: RouterHistory) {
	const root = createRootRoute({ component: Dashboard });
	const moved = (path: string, to: string) => createRoute({
		getParentRoute: () => root, path,
		beforeLoad: ({ search }) => { throw redirect({ to, search, replace: true }); },
	});
	const galaxy = createRoute({ getParentRoute: () => root, path: "/galaxy", component: GalaxyRoute });
	const commander = createRoute({ getParentRoute: () => root, path: "/commander", component: CommanderView });
	const backend = createRoute({ getParentRoute: () => root, path: "/backend/$section", component: BackendView });
	const explorer = createRoute({ getParentRoute: () => root, path: "/explorer", component: ExplorerRoute });
	const search = createRoute({ getParentRoute: () => root, path: "/search", component: SearchView });
	const account = createRoute({ getParentRoute: () => root, path: "/account", component: AccountView });
	const pair = createRoute({ getParentRoute: () => root, path: "/pair", component: PairView });
	const enroll = createRoute({ getParentRoute: () => root, path: "/enroll", component: EnrollView });
	const confirm = createRoute({ getParentRoute: () => root, path: "/confirm", component: ConfirmView });
	return createRouter({
		history,
		routeTree: root.addChildren([
			galaxy, commander, explorer, search, backend, account, pair, enroll, confirm,
			moved("/", "/galaxy"), moved("/backend", `/backend/${sections[0].id}`),
			...movedSections.map(id => moved(`/${id}`, `/backend/${id}`)),
		]),
		parseSearch: value => {
			const raw = new URLSearchParams(value);
			const parsed: Record<string, unknown> = defaultParseSearch(value);
			const system = raw.get("system");
			if (system !== null) parsed.system = system;
			// Unquoted search text such as "1e3" or a long address is not a number.
			for (const key of ["commodity", "q"]) {
				const [text, ...others] = raw.getAll(key);
				if (text !== undefined && !others.length && typeof parsed[key] !== "string") parsed[key] = text;
			}
			return parsed;
		},
		stringifySearch: ({ system, ...rest }) => {
			const search = new URLSearchParams(defaultStringifySearch(rest));
			if (typeof system === "string") search.set("system", system);
			return search.size ? `?${search}` : "";
		},
	});
}

import { createPortal } from "react-dom";
import { createRootRoute, createRoute, createRouter, defaultParseSearch, defaultStringifySearch, lazyRouteComponent, Link, Outlet, redirect, useRouterState, type RouterHistory } from "@tanstack/react-router";
import { lazy, Suspense, useState, type ComponentProps, type ReactNode } from "react";
import { firstSection, movedSections } from "../backend-paths";
import { DashboardAccess, useAccessMode } from "./access";
import { AccountView, ConfirmView, EnrollView, type GuestPage } from "./account";
import { signedOut, useAccount } from "./account-state";
import { PairView } from "./collectors";
import { BookmarksProvider } from "./bookmarks/state";
import { CommanderAccess, CommanderSelect } from "./commander-choice";
import { EventsSession } from "./events";
import { Listening, useListening, type MapAudio } from "./explorer/audio/controls";
import { ExplorerRoute } from "./explorer-view";
import styles from "./shell.module.css";
import { FindBar } from "./find/find-bar";
import { StancesProvider } from "./stances/state";
import { SystemDirectory } from "./system-directory";
import { Icon, type IconName } from "./ui/icon";
import { ErrorNotice } from "./ui/states";

/** Pages for everyone. Each needs a route below, and a path in `edd-ui/src/routes.rs` and in `reactRoutes` in `server.ts`. */
const pages: { to: string; label: string; icon: IconName }[] = [
	{ to: "/explorer", label: "Galaxy", icon: "orbit" },
	{ to: "/search", label: "Search", icon: "search" },
	{ to: "/bookmarks", label: "Bookmarks", icon: "bookmark" },
	{ to: "/commander", label: "Commander", icon: "rocket" },
];

/** A star with a planet on a tilted orbit. */
const Mark = () => <svg viewBox="0 0 32 32" aria-hidden="true" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round">
	<path d="M20.6 8.1C25.9 6 29.9 6 30.6 7.9c1.1 2.9-5.3 8.4-14.3 12.3S-.4 24.7 1.2 22.1c.6-1 2.3-2.4 4.7-3.9" />
	<circle cx="16" cy="15" r="6.4" fill="currentColor" stroke="none" />
	<circle cx="26.5" cy="24" r="2.3" fill="currentColor" stroke="none" />
</svg>;

function Navigation({ path, fromLink }: { path: string; fromLink: boolean }) {
	const session = useAccessMode();
	const accounts = session.data?.accounts;
	const account = useAccount(Boolean(accounts) && !fromLink);
	const user = signedOut(account.error) ? undefined : account.data;
	// Until the session is known, nobody is shown a page that they may not open.
	const mayMaintain = session.isSuccess && (!accounts || user?.can.maintain === true);
	if (accounts && !user) return null;
	// "/backend" redirects to its first section, so following it from there must not add a history entry.
	const home = path === `/backend/${firstSection}`;
	return <nav className={styles.nav} aria-label="Dashboard">
		{pages.map(({ to, label, icon }) => <Link key={to} to={to} activeOptions={{ includeSearch: false }}>
			<Icon name={icon} /><span>{label}</span></Link>)}
		{mayMaintain && <Link to="/backend" replace={home} className={`${styles.side} ${styles.push}`} activeOptions={{ includeSearch: false }}>
			<Icon name="wrench" /><span>Maintenance</span></Link>}
		{accounts && <Link to="/account" className={mayMaintain ? styles.side : `${styles.side} ${styles.push}`}>
			<Icon name="account" /><span>Account</span></Link>}
	</nav>;
}

// Only active playback travels between pages. Key this component by path
// so mute and failure keep the button focused until the user leaves.
function PageSound({ audio, slot }: { audio: MapAudio; slot: HTMLDivElement }) {
	const [listeningOnArrival] = useState(audio.state === "on" || audio.state === "loading");
	if (!listeningOnArrival) return null;
	return <>
		{createPortal(<button className={styles.sound} type="button" title={audio.label} aria-label={audio.label} onClick={audio.toggle}>
			<Icon name={audio.error ? "refresh-cw" : audio.state === "off" ? "play" : audio.state === "loading" ? "x" : "volume-2"} />
		</button>, slot)}
		{audio.error && <ErrorNotice>{audio.error}</ErrorNotice>}
	</>;
}

// Keep the outlet element stable when only playback controls change.
// Access loss unmounts the session. Navigation and commander changes do not.
function DashboardPages({ slot, path, children }: { slot: HTMLDivElement | null; path: string; children: ReactNode }) {
	const listening = useListening();
	const { audio } = listening;
	const explorer = path === "/explorer";
	return <Listening.Provider value={listening}>
		{slot && createPortal(<><CommanderSelect />{!explorer && <FindBar />}</>, slot)}
		{slot && !explorer && <PageSound key={path} audio={audio} slot={slot} />}
		{children}
	</Listening.Provider>;
}

const GuestSearch = lazy(() => import("./public-search").then(({ GuestSearch }) => ({ default: GuestSearch }),
	// Without its script, visitors can still sign in.
	() => ({ default: ({ page }: ComponentProps<GuestPage>) => <>{page}</> })));
/** Search, for those who are not signed in. */
const SearchGuest: GuestPage = props => <Suspense fallback={<Loading />}><GuestSearch {...props} /></Suspense>;

function Dashboard() {
	const [searchSlot, setSearchSlot] = useState<HTMLDivElement | null>(null);
	// The page that shows. The router's address is already the next one's while the script of that page loads.
	const path = useRouterState({ select: state => state.matches.at(-1)?.pathname ?? state.location.pathname });
	// The map fills the window below the header and has its own search box.
	const explorer = path === "/explorer";
	// Whoever opens a link may have no session.
	const fromLink = path === "/enroll" || path === "/confirm";
	return <>
		<header className={styles.bar}>
			<Link to="/explorer" className={styles.brand} activeOptions={{ includeSearch: false }}><Mark /><span>Eddington</span></Link>
			<Navigation path={path} fromLink={fromLink} />
			<div className={styles.tools} ref={setSearchSlot} />
		</header>
		<main className={explorer ? styles.fill : styles.main}>{fromLink ? <Outlet /> : <DashboardAccess Guest={path === "/search" ? SearchGuest : undefined}><CommanderAccess><SystemDirectory><BookmarksProvider><StancesProvider>
			<DashboardPages slot={searchSlot} path={path}>
				{/* The collector stream stays open on every page: voice and Commander depend on it. */}
				<EventsSession><Outlet /></EventsSession>
			</DashboardPages>
		</StancesProvider></BookmarksProvider></SystemDirectory></CommanderAccess></DashboardAccess>}</main>
	</>;
}

/** Also for a page whose script isn't there, because the server was updated or can't be reached. The router has then reloaded once already. */
const Broken = () => <p role="alert">This page couldn't be shown. <button type="button" onClick={() => window.location.reload()}>Reload the page</button></p>;

/** Shows when a page's script takes a moment. */
const Loading = () => <p role="status">Loading…</p>;

export function dashboardRouter(history?: RouterHistory) {
	const root = createRootRoute({ component: Dashboard });
	const moved = (path: string, to: string) => createRoute({
		getParentRoute: () => root, path,
		beforeLoad: ({ search }) => { throw redirect({ to, search, replace: true }); },
	});
	// The map is what most visits begin with. The parts of the other pages load when somebody opens them.
	const commander = createRoute({ getParentRoute: () => root, path: "/commander", component: lazyRouteComponent(() => import("./commander/page"), "CommanderView") });
	const bookmarks = createRoute({ getParentRoute: () => root, path: "/bookmarks", component: lazyRouteComponent(() => import("./bookmarks/page"), "BookmarksView") });
	const backend = createRoute({ getParentRoute: () => root, path: "/backend/$section", component: lazyRouteComponent(() => import("./backend/backend-view"), "BackendView") });
	const explorer = createRoute({ getParentRoute: () => root, path: "/explorer", component: ExplorerRoute });
	const search = createRoute({ getParentRoute: () => root, path: "/search", component: lazyRouteComponent(() => import("./search-view"), "SearchView") });
	const system = createRoute({ getParentRoute: () => root, path: "/system/$address", component: lazyRouteComponent(() => import("./places/system-view"), "SystemView") });
	const station = createRoute({ getParentRoute: () => root, path: "/station/$id", component: lazyRouteComponent(() => import("./places/station-view"), "StationView") });
	const account = createRoute({ getParentRoute: () => root, path: "/account", component: AccountView });
	const pair = createRoute({ getParentRoute: () => root, path: "/pair", component: PairView });
	const enroll = createRoute({ getParentRoute: () => root, path: "/enroll", component: EnrollView });
	const confirm = createRoute({ getParentRoute: () => root, path: "/confirm", component: ConfirmView });
	return createRouter({
		history,
		// Going back returns to the same place in a list. A given history is not the browser's, and has no window that scrolls.
		scrollRestoration: !history,
		defaultErrorComponent: Broken,
		defaultPendingComponent: Loading,
		defaultPendingMs: 300,
		// Only gets the script of the page that a link leads to. No route has a loader, so this asks for no data.
		defaultPreload: "intent",
		routeTree: root.addChildren([
			commander, bookmarks, explorer, search, system, station, backend, account, pair, enroll, confirm,
			moved("/", "/explorer"), moved("/galaxy", "/explorer"), moved("/backend", `/backend/${firstSection}`),
			...movedSections.map(id => moved(`/${id}`, `/backend/${id}`)),
		]),
		parseSearch: value => {
			const raw = new URLSearchParams(value);
			const parsed: Record<string, unknown> = defaultParseSearch(value);
			const system = raw.get("system");
			if (system !== null) parsed.system = system;
			// Unquoted search text such as "1e3" or a long address is not a number.
			for (const key of ["commodity", "q", "name"]) {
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

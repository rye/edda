import { QueryClient, QueryClientProvider, useQuery } from "@tanstack/react-query";
import { createRootRoute, createRoute, createRouter, Link, Outlet, RouterProvider } from "@tanstack/react-router";
import { createContext, useContext, useState } from "react";
import { createRoot } from "react-dom/client";
import { BackfillView } from "./next/backfill-view";
import { readJson, useFeed, type CoverageFeed, type Credentials, type ImportFeed, type TimingFeed } from "./next/feeds";
import { GalaxyView } from "./next/galaxy-view";

const rememberedToken = "edda.readerToken";
const client = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: 0 } } });
const sessionContext = createContext<Credentials>({ revision: 0 });

function savedToken() {
	try { return localStorage.getItem(rememberedToken) ?? ""; } catch { return ""; }
}

function Dashboard() {
	const session = useQuery({
		queryKey: ["session"],
		queryFn: ({ signal }) => readJson<{ trusted_devices: boolean }>("/dashboard/session", signal),
	});
	const [input, setInput] = useState(savedToken);
	const [token, setToken] = useState(input);
	const [remember, setRemember] = useState(input !== "");
	const [revision, refresh] = useState(0);
	const trusted = session.data?.trusted_devices === true;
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
		<main>
			{session.isPending && <p role="status">Loading session…</p>}
			{session.isError && <p role="alert">Session unavailable.</p>}
			{session.isSuccess && !trusted && <form className="controls auth" onSubmit={event => {
				event.preventDefault();
				const secret = input.trim();
				if (!secret) return;
				try {
					if (remember) localStorage.setItem(rememberedToken, secret);
					else localStorage.removeItem(rememberedToken);
				} catch { /* The browser may disable persistence. */ }
				setToken(secret);
				refresh(value => value + 1);
			}}>
				<label>Reader token <input type="password" autoComplete="off" required value={input} onChange={event => setInput(event.target.value)} /></label>
				<label><input type="checkbox" checked={remember} onChange={event => setRemember(event.target.checked)} /> Remember on this device</label>
				<button type="submit">Connect</button>
				{token && <button type="button" onClick={() => {
					try { localStorage.removeItem(rememberedToken); } catch { /* The browser may disable persistence. */ }
					setInput("");
					setToken("");
					setRemember(false);
					refresh(value => value + 1);
				}}>Forget token</button>}
			</form>}
			{session.isSuccess && (trusted || token) && <sessionContext.Provider value={{ token: trusted ? undefined : token, revision }}>
				<Outlet />
			</sessionContext.Provider>}
		</main>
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

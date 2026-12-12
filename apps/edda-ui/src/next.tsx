import { QueryClient, QueryClientProvider, useQuery } from "@tanstack/react-query";
import { createRootRoute, createRoute, createRouter, Outlet, RouterProvider } from "@tanstack/react-router";
import { useState } from "react";
import { createRoot } from "react-dom/client";

const rememberedToken = "edda.readerToken";
const client = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: 0 } } });

async function readJson(path: string, token?: string) {
	const response = await fetch(path, {
		credentials: "omit",
		cache: "no-store",
		redirect: "error",
		headers: token ? { authorization: `Bearer ${token}` } : undefined,
	});
	if (!response.ok) throw new Error(response.status === 401 ? "Reader credential refused." : "Feed unavailable.");
	return JSON.parse(await response.text(), (_key: string, value: unknown, context?: { source?: string }) =>
		typeof value === "number" && context?.source !== undefined ? context.source : value);
}

function display(value: unknown): string {
	if (value === null || value === undefined) return "—";
	return typeof value === "object" ? JSON.stringify(value) : String(value);
}

function Feed({ name, path, token, revision }: { name: string; path: string; token?: string; revision: number }) {
	const query = useQuery({
		queryKey: [path, revision],
		queryFn: () => readJson(`/v1/dashboard/galaxy/${path}`, token),
		refetchInterval: 20_000,
	});
	const phases = query.data?.phases as { source_kind: string; phase: string; latest: Record<string, unknown> }[] | undefined;
	const snapshots = query.data?.snapshots as Record<string, Record<string, unknown>> | undefined;
	return <section>
		<h2>{name}</h2>
		{query.isPending && <p>Loading…</p>}
		{query.error && <p role="alert">{query.error.message}</p>}
		{query.data?.status && query.data.status !== "available" && <p>{query.data.status.replaceAll("_", " ")}</p>}
		{phases && <table>
			<thead><tr><th>Source</th><th>Phase</th><th>Rows/s</th><th>Operations/s</th><th>p95 (µs)</th><th>Max (µs)</th></tr></thead>
			<tbody>{phases.map(row => <tr key={JSON.stringify([row.source_kind, row.phase])}>
				<td>{row.source_kind}</td><td>{row.phase}</td><td>{display(row.latest?.rows_per_second)}</td>
				<td>{display(row.latest?.operations_per_second)}</td><td>{display(row.latest?.p95_micros)}</td>
				<td>{display(row.latest?.max_micros)}</td>
			</tr>)}</tbody>
		</table>}
		{snapshots && <table>
			<thead><tr><th>Kind</th><th>Source</th><th>Observed at</th><th>Ordinal</th><th>Complete</th></tr></thead>
			<tbody>{Object.entries(snapshots).map(([kind, row]) => <tr key={kind}>
				<td>{kind}</td><td>{display(row.source)}</td><td>{display(row.observed_at)}</td>
				<td>{display(row.ordinal)}</td><td>{display(row.complete)}</td>
			</tr>)}</tbody>
		</table>}
	</section>;
}

function savedToken() {
	try { return localStorage.getItem(rememberedToken) ?? ""; } catch { return ""; }
}

function Dashboard() {
	const session = useQuery({ queryKey: ["session"], queryFn: () => readJson("/dashboard/session") });
	const [input, setInput] = useState(savedToken);
	const [token, setToken] = useState(input);
	const [remember, setRemember] = useState(input !== "");
	const [revision, refresh] = useState(0);
	const trusted = session.data?.trusted_devices === true;
	return <main>
		<h1>Edda galaxy dashboard</h1>
		<a href="/dashboard">Legacy dashboard</a>
		{session.isPending && <p>Loading session…</p>}
		{session.isError && <p role="alert">Session unavailable.</p>}
		{session.isSuccess && !trusted && <form onSubmit={event => {
			event.preventDefault();
			const secret = input.trim();
			try {
				if (remember && secret) localStorage.setItem(rememberedToken, secret);
				else localStorage.removeItem(rememberedToken);
			} catch { /* The browser may disable persistence. */ }
			setToken(secret);
			refresh(value => value + 1);
		}}>
			<p><label>Reader token <input type="password" autoComplete="off" value={input} onChange={event => setInput(event.target.value)} /></label></p>
			<p><label><input type="checkbox" checked={remember} onChange={event => setRemember(event.target.checked)} /> Remember on this device</label></p>
			<button type="submit">Connect</button>
		</form>}
		{session.isSuccess && (trusted || token) && <>
			<Feed name="Write timing" path="write-timing" token={trusted ? undefined : token} revision={revision} />
			<Feed name="Coverage" path="coverage" token={trusted ? undefined : token} revision={revision} />
		</>}
	</main>;
}

const root = createRootRoute({ component: Outlet });
const home = createRoute({ getParentRoute: () => root, path: "/", component: Dashboard });
const nested = createRoute({ getParentRoute: () => root, path: "$", component: Dashboard });
const router = createRouter({ routeTree: root.addChildren([home, nested]), basepath: "/next" });

createRoot(document.getElementById("app")!).render(
	<QueryClientProvider client={client}><RouterProvider router={router} /></QueryClientProvider>,
);

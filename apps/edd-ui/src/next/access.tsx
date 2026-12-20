import { useQuery } from "@tanstack/react-query";
import { createContext, useCallback, useEffect, useState, type ReactNode } from "react";
import { ReaderRefused, readJson, type Credentials } from "./feeds";

const rememberedToken = "eddington.readerToken";
const refusedRetryMs = 5000;
export const sessionContext = createContext<Credentials>({ revision: 0 });

function savedToken() {
	try { return localStorage.getItem(rememberedToken) ?? ""; } catch { return ""; }
}

function forgetSavedToken() {
	try { localStorage.removeItem(rememberedToken); } catch { /* The browser may disable persistence. */ }
}

export function DashboardAccess({ children }: { children: ReactNode }) {
	const session = useQuery({
		queryKey: ["session"],
		queryFn: ({ signal }) => readJson<{ trusted_devices: boolean }>("/dashboard/session", signal),
		staleTime: Infinity,
		refetchInterval: query => query.state.status === "error" ? 5000 : false,
	});
	const [input, setInput] = useState(savedToken);
	const [token, setToken] = useState(input);
	const [remember, setRemember] = useState(input !== "");
	const [revision, refresh] = useState(0);
	const [refused, setRefused] = useState(false);
	const trusted = session.data?.trusted_devices === true;
	const forget = useCallback(() => {
		forgetSavedToken();
		setInput("");
		setToken("");
		setRemember(false);
	}, []);
	const { refetch } = session;
	const onRefused = useCallback(() => {
		// The server may have changed its access mode since this page loaded.
		void refetch();
		if (!trusted) forget();
		setRefused(true);
	}, [forget, refetch, trusted]);
	const reconnect = useCallback(() => {
		setRefused(false);
		refresh(value => value + 1);
	}, []);
	useEffect(() => {
		if (trusted) forget();
	}, [trusted, forget]);
	useEffect(() => {
		if (!trusted || !refused) return;
		const timer = setTimeout(reconnect, refusedRetryMs);
		return () => clearTimeout(timer);
	}, [trusted, refused, reconnect]);
	return <>
		{session.isPending && <p role="status">Loading session…</p>}
		{session.isError && <p role="alert">{session.error instanceof ReaderRefused ? session.error.message : "Session unavailable."}</p>}
		{refused && !trusted && <p role="alert">Reader authentication was refused. Enter a valid reader token to reconnect.</p>}
		{refused && trusted && <p role="alert">The Eddington API refused a request from this dashboard. Retrying shortly. <button type="button" onClick={reconnect}>Retry now</button></p>}
		{session.isSuccess && !trusted && <form className="controls auth" onSubmit={event => {
			event.preventDefault();
			const secret = input.trim();
			if (!secret) return;
			try {
				if (remember) localStorage.setItem(rememberedToken, secret);
				else localStorage.removeItem(rememberedToken);
			} catch { /* The browser may disable persistence. */ }
			setToken(secret);
			setRefused(false);
			refresh(value => value + 1);
		}}>
			<label>Reader token <input type="password" autoComplete="off" required value={input} onChange={event => setInput(event.target.value)} /></label>
			<label><input type="checkbox" checked={remember} onChange={event => setRemember(event.target.checked)} /> Remember on this device</label>
			<button type="submit">Connect</button>
			{token && <button type="button" onClick={() => {
				forget();
				refresh(value => value + 1);
			}}>Forget token</button>}
		</form>}
		{session.isSuccess && (trusted || (token && !refused)) && <sessionContext.Provider value={{ token: trusted ? undefined : token, revision, onRefused }}>
			{children}
		</sessionContext.Provider>}
	</>;
}

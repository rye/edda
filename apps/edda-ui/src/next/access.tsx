import { useQuery } from "@tanstack/react-query";
import { createContext, useCallback, useEffect, useState, type ReactNode } from "react";
import { ReaderRefused, readJson, type Credentials } from "./feeds";

const rememberedToken = "edda.readerToken";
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
	const onRefused = useCallback(() => {
		forget();
		setRefused(true);
	}, [forget]);
	useEffect(() => {
		if (trusted) forget();
	}, [trusted, forget]);
	return <>
		{session.isPending && <p role="status">Loading session…</p>}
		{session.isError && <p role="alert">{session.error instanceof ReaderRefused ? session.error.message : "Session unavailable."}</p>}
		{refused && <p role="alert">Reader authentication was refused.{!trusted && " Enter a valid reader token to reconnect."}</p>}
		{trusted && refused && <button type="button" onClick={() => {
			setRefused(false);
			refresh(value => value + 1);
		}}>Reconnect</button>}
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
		{session.isSuccess && !refused && (trusted || token) && <sessionContext.Provider value={{ token: trusted ? undefined : token, revision, onRefused }}>
			{children}
		</sessionContext.Provider>}
	</>;
}

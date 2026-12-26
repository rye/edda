import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { account, failure, type Account } from "./account-api";
import { FeedHttpError } from "./feeds";

export const refusedRetryMs = 5000;

export const useAccount = (enabled = true) => useQuery({
	queryKey: ["account"],
	enabled,
	queryFn: ({ signal }) => account<Account>("", "GET", undefined, signal),
	staleTime: Infinity,
	// Someone may have made this person an administrator, or no longer one.
	refetchOnWindowFocus: "always",
	refetchInterval: query => query.state.status === "error" && !signedOut(query.state.error) ? refusedRetryMs : false,
});
export const signedOut = (error: unknown) => error instanceof FeedHttpError && error.status === 401;

/** Runs one action at a time and says how it went. */
export function useAction() {
	const client = useQueryClient();
	const [busy, setBusy] = useState(false);
	const [message, setMessage] = useState<{ text: string; failed: boolean }>();
	const run = async (action: () => Promise<unknown>, done?: string) => {
		setBusy(true);
		setMessage(undefined);
		try {
			await action();
			if (done) setMessage({ text: done, failed: false });
		} catch (error) {
			setMessage({ text: failure(error), failed: true });
			// The passkey check is too old by now, which the account says after another look.
			if (error instanceof FeedHttpError && error.code === "verify_again") {
				await client.invalidateQueries({ queryKey: ["account"] });
			}
		} finally {
			setBusy(false);
		}
	};
	return { busy, run, status: message && <p role={message.failed ? "alert" : "status"}>{message.text}</p> };
}

/**
 * The token in the link that opened this page. Browsers send the fragment to no server.
 * The page keeps the token to itself, because a used-up address in the history helps nobody.
 */
export function useToken() {
	const [token, setToken] = useState(() => location.hash.slice(1));
	useEffect(() => {
		const take = () => {
			const next = location.hash.slice(1);
			if (!next) return;
			setToken(next);
			history.replaceState(history.state, "", location.pathname);
		};
		take();
		addEventListener("hashchange", take);
		return () => removeEventListener("hashchange", take);
	}, []);
	return token;
}

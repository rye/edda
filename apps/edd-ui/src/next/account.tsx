import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { useCallback, useEffect, useState, type FormEvent, type ReactNode } from "react";
import { account, addPasskey, deviceName, enroll, failure, passkeysSupported, signIn, verify, type Account } from "./account-api";
import { FeedHttpError, time, type Credentials } from "./feeds";

const refusedRetryMs = 5000;

const useAccount = () => useQuery({
	queryKey: ["account"],
	queryFn: ({ signal }) => account<Account>("", "GET", undefined, signal),
	staleTime: Infinity,
	refetchInterval: query => query.state.status === "error" && !signedOut(query.state.error) ? refusedRetryMs : false,
});
const signedOut = (error: unknown) => error instanceof FeedHttpError && error.status === 401;

/** Runs one action at a time and says how it went. */
function useAction() {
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
		} finally {
			setBusy(false);
		}
	};
	return { busy, run, status: message && <p role={message.failed ? "alert" : "status"}>{message.text}</p> };
}

const Unsupported = () => <p role="alert">This browser cannot use passkeys here. Open the page over HTTPS in a current browser.</p>;

function SignIn({ onDone }: { onDone: () => Promise<unknown> }) {
	const { busy, run, status } = useAction();
	return <section className="panel account">
		<h1>Sign in</h1>
		{passkeysSupported() ? <button type="button" autoFocus disabled={busy}
			onClick={() => void run(async () => { await signIn(); await onDone(); })}>Sign in with a passkey</button> : <Unsupported />}
		{status}
		<p className="caption">New here, or lost your passkeys? Ask an administrator for an enrollment link.</p>
	</section>;
}

/** Shows the dashboard to a signed-in user, and the sign-in page to everyone else. */
export function AccountAccess({ children }: { children: (credentials: Credentials) => ReactNode }) {
	const client = useQueryClient();
	const user = useAccount();
	const [revision, refresh] = useState(0);
	const [refused, setRefused] = useState(false);
	const { refetch } = user;
	const onRefused = useCallback(() => {
		// The session may have ended, which the account answers.
		void refetch();
		setRefused(true);
	}, [refetch]);
	const reconnect = useCallback(() => {
		setRefused(false);
		refresh(value => value + 1);
	}, []);
	useEffect(() => {
		if (!refused) return;
		const timer = setTimeout(reconnect, refusedRetryMs);
		return () => clearTimeout(timer);
	}, [refused, reconnect]);
	if (user.isPending) return <p role="status">Loading account…</p>;
	if (signedOut(user.error)) {
		return <SignIn onDone={async () => {
			// Nothing that an earlier user loaded may stay.
			client.removeQueries({ predicate: query => query.queryKey[0] !== "session" && query.queryKey[0] !== "account" });
			await refetch();
			reconnect();
		}} />;
	}
	if (!user.data) return <p role="alert">{failure(user.error)}</p>;
	if (refused) {
		return <p role="alert">The Eddington API refused a request from this dashboard. Retrying shortly. <button type="button" onClick={reconnect}>Retry now</button></p>;
	}
	return children({ revision, onRefused, canMaintain: user.data.account.is_admin });
}

export function EnrollView() {
	const navigate = useNavigate();
	const client = useQueryClient();
	// Browsers send the fragment to no server, so the token stays here until it is used.
	const [link] = useState(() => location.hash.slice(1));
	const [name, setName] = useState(deviceName);
	const { busy, run, status } = useAction();
	const submit = (event: FormEvent) => {
		event.preventDefault();
		void run(async () => {
			await enroll(link, name);
			client.removeQueries({ queryKey: ["account"] });
			await navigate({ to: "/account", replace: true });
		});
	};
	return <section className="panel account">
		<h1>Create your passkey</h1>
		<p>You sign in to Eddington with a passkey, which your device or password manager keeps. There is no password.</p>
		{!link ? <p role="alert">This link is incomplete. Open it exactly as you received it.</p>
			: !passkeysSupported() ? <Unsupported />
			: <form className="controls" onSubmit={submit}>
				<label>Name for this passkey <input type="text" required maxLength={64} value={name} onChange={event => setName(event.target.value)} /></label>
				<button type="submit" disabled={busy}>Create passkey</button>
			</form>}
		{status}
	</section>;
}

export function AccountView() {
	const client = useQueryClient();
	const { data, refetch } = useAccount();
	const [name, setName] = useState(deviceName);
	const { busy, run, status } = useAction();
	if (!data) return null;
	const change = (action: () => Promise<unknown>, done: string) => run(async () => {
		try { await action(); } finally { await refetch(); }
	}, done);
	const locked = busy || !data.recently_verified;
	return <div className="account">
		<section className="panel">
			<div className="controls"><h1>{data.account.name}</h1>
				<button type="button" disabled={busy} onClick={() => void run(async () => {
					await account("/sign-out", "POST");
					await client.resetQueries({ queryKey: ["account"] });
				})}>Sign out</button></div>
			<p className="caption">{data.account.email}{data.account.is_admin && " · administrator"}</p>
			{status}
		</section>
		<section className="panel">
			<h2>Passkeys</h2>
			<p className="caption">Add one on every device you use, so that losing a device does not lock you out.</p>
			{!data.recently_verified && <p className="controls">
				<button type="button" disabled={busy} onClick={() => void change(verify, "Confirmed. You can change your passkeys for five minutes.")}>Confirm it's you</button>
				<span>to add or remove passkeys.</span></p>}
			<div className="storage-scroll"><table>
				<thead><tr><th scope="col">Name</th><th scope="col">Works on</th><th scope="col">Added</th><th scope="col">Last used</th><th scope="col"><span className="visually-hidden">Actions</span></th></tr></thead>
				<tbody>{data.passkeys.map(key => <tr key={key.id}>
					<th scope="row">{key.name}</th><td>{key.domain}</td><td>{time(key.created_at_unix)}</td><td>{time(key.last_used_at_unix)}</td>
					<td><button type="button" disabled={locked} aria-label={`Remove ${key.name}`} onClick={() => {
						if (confirm(`Remove “${key.name}”? This also ends the sessions it started.`)) {
							void change(() => account(`/passkeys/${key.id}`, "DELETE"), `Removed ${key.name}.`);
						}
					}}>Remove</button></td>
				</tr>)}</tbody>
			</table></div>
			<form className="controls" onSubmit={event => {
				event.preventDefault();
				void change(() => addPasskey(name), `Added ${name}.`);
			}}>
				<label>Name <input type="text" required maxLength={64} disabled={locked} value={name} onChange={event => setName(event.target.value)} /></label>
				<button type="submit" disabled={locked}>Add a passkey</button>
			</form>
		</section>
		<section className="panel">
			<h2>Where you're signed in</h2>
			<div className="storage-scroll"><table>
				<thead><tr><th scope="col">Browser</th><th scope="col">Signed in</th><th scope="col">Last seen</th><th scope="col"><span className="visually-hidden">Actions</span></th></tr></thead>
				<tbody>{data.sessions.map(session => <tr key={session.id}>
					<th scope="row" className="device">{session.device}</th><td>{time(session.created_at_unix)}</td><td>{time(session.last_seen_at_unix)}</td>
					<td>{session.id === data.session ? "This browser" : <button type="button" disabled={busy}
						onClick={() => void change(() => account(`/sessions/${session.id}`, "DELETE"), "Signed that browser out.")}>Sign out</button>}</td>
				</tr>)}</tbody>
			</table></div>
		</section>
	</div>;
}

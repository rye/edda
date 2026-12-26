import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useNavigate, useRouterState } from "@tanstack/react-router";
import { useCallback, useEffect, useState, type FormEvent, type ReactNode } from "react";
import { account, addPasskey, deviceName, enroll, failure, passkeysSupported, signIn, verify, type Account, type Link, type Person } from "./account-api";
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
		<p className="caption">New here, or lost your passkeys? Ask an administrator for a link.</p>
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
	return <><MoveNotice user={user.data} refetch={refetch} />{children({ revision, onRefused, canMaintain: user.data.account.is_admin })}</>;
}

const Incomplete = () => <p role="alert">This link is incomplete. Open it exactly as you received it.</p>;

/**
 * The token of the link that opened this page. Browsers send the fragment to no server.
 * The page keeps the token to itself, because a used-up address in the history helps nobody.
 */
function useToken() {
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

/** Looks at a link without using it, because mail scanners open links too. */
const useLink = (link: string) => useQuery({
	queryKey: ["link", link],
	queryFn: ({ signal }) => account<Link>("/link", "POST", { link }, signal),
	enabled: link !== "", retry: false, staleTime: Infinity,
});

/** On an earlier sign-in address, offers a passkey for the main one. */
function MoveNotice({ user, refetch }: { user: Account; refetch: () => Promise<unknown> }) {
	const { busy, run, status } = useAction();
	const { moved } = user;
	if (!moved) return null;
	return <aside className="panel account" aria-label="New address">
		<p>Eddington has moved to <strong>{moved.origin}</strong>. This address will stop working.</p>
		{moved.is_ready ? <a href={moved.origin}>Open the new address</a>
			: <button type="button" disabled={busy} onClick={() => void run(async () => {
				if (!user.recently_verified) {
					await verify();
					await refetch();
				}
				const { url } = await account<{ url: string }>("/move", "POST");
				location.assign(url);
			})}>Move my account</button>}
		{status}
	</aside>;
}

export function EnrollView() {
	const navigate = useNavigate();
	const client = useQueryClient();
	const link = useToken();
	const [name, setName] = useState(deviceName);
	const { data, error } = useLink(link);
	const { busy, run, status } = useAction();
	const recovers = data?.purpose === "recover";
	const moves = data?.purpose === "move";
	const submit = (event: FormEvent) => {
		event.preventDefault();
		void run(async () => {
			await enroll(link, name);
			client.removeQueries({ queryKey: ["account"] });
			await navigate({ to: "/account", hash: recovers ? "recovered" : undefined, replace: true });
		});
	};
	return <section className="panel account">
		<h1>{recovers ? "Get back into your account" : moves ? "Move your account here" : "Create your passkey"}</h1>
		<p>You sign in to Eddington with a passkey, which your device or password manager keeps. There is no password.</p>
		{!link ? <Incomplete /> : error ? <p role="alert">{failure(error)}</p>
			: !passkeysSupported() ? <Unsupported />
			: data && <form className="controls" onSubmit={submit}>
				<p>This is for <strong>{data.name}</strong>, {data.email}.{recovers && " Every other browser will be signed out."}
					{moves && " Go on only if this is your account. Then sign in here with the new passkey."}</p>
				<label>Name for this passkey <input type="text" required maxLength={64} value={name} onChange={event => setName(event.target.value)} /></label>
				<button type="submit" disabled={busy}>Create passkey</button>
			</form>}
		{status}
	</section>;
}

/** Confirms a new address. The person may be signed in on another device, or not at all. */
export function ConfirmView() {
	const link = useToken();
	const { data, error } = useLink(link);
	const [done, setDone] = useState(false);
	const { busy, run, status } = useAction();
	return <section className="panel account">
		<h1>Confirm your address</h1>
		{!link ? <Incomplete /> : error ? <p role="alert">{failure(error)}</p>
			: done ? <p role="status">Your address is now {data?.sent_to}.</p>
			: data?.purpose === "change_email" ? <>
				<p>Use <strong>{data.sent_to}</strong> for the Eddington account of {data.name}, instead of {data.email}?</p>
				<button type="button" disabled={busy} onClick={() => void run(async () => {
					await account("/email/confirm", "POST", { link });
					setDone(true);
				})}>Use this address</button>
			</> : data && <p role="alert">This link is not for an address.</p>}
		{status}
	</section>;
}

const linkStatus = (person: Person, moving: boolean) => person.is_disabled ? "Disabled"
	: person.link_expires_at_unix !== null ? `Link sent, works until ${time(person.link_expires_at_unix)}`
	: !Number(person.passkeys) ? "Has not joined" : moving && !person.is_ready ? "Has not moved" : "";

function People({ locked, sendsMail }: { locked: boolean; sendsMail: boolean }) {
	const people = useQuery({
		queryKey: ["people"],
		queryFn: ({ signal }) => account<{ people: Person[]; moving_to: string | null }>("/people", "GET", undefined, signal),
	});
	const [name, setName] = useState("");
	const [email, setEmail] = useState("");
	const { busy, run, status } = useAction();
	const change = (action: () => Promise<unknown>, done: string) => run(async () => {
		try { await action(); } finally { await people.refetch(); }
	}, done);
	const off = locked || busy || !sendsMail;
	return <section className="panel">
		<h2>People</h2>
		<p className="caption">Everyone here can see every commander.{!sendsMail && " This server is not set up to send email, so links come from the command line."}</p>
		{status}
		{people.error && <p role="alert">{failure(people.error)}</p>}
		{people.data?.moving_to && <p>{people.data.people.filter(person => !person.is_disabled && !person.is_ready).length} without
			a passkey for {people.data.moving_to} yet.</p>}
		{people.data && <div className="storage-scroll"><table>
			<thead><tr><th scope="col">Name</th><th scope="col">Address</th><th scope="col">Passkeys</th><th scope="col">Status</th><th scope="col"><span className="visually-hidden">Actions</span></th></tr></thead>
			<tbody>{people.data.people.map(person => <tr key={person.id}>
				<th scope="row">{person.name}{person.is_admin && " (administrator)"}</th>
				<td>{person.email}{!person.is_verified && " (not confirmed)"}</td><td>{person.passkeys}</td><td>{linkStatus(person, Boolean(people.data.moving_to))}</td>
				<td><button type="button" disabled={off || person.is_disabled} onClick={() => {
					const recovers = Number(person.passkeys) > 0;
					if (!recovers || confirm(`Send ${person.name} a link to recover the account? Do this only if they asked for it.`)) {
						void change(() => account(`/people/${person.id}/link`, "POST"), `Sent a link to ${person.email}.`);
					}
				}}>{Number(person.passkeys) ? "Send recovery link" : "Send invite again"}</button></td>
			</tr>)}</tbody>
		</table></div>}
		<form className="controls" onSubmit={event => {
			event.preventDefault();
			void change(async () => {
				await account("/people", "POST", { name, email });
				setName("");
				setEmail("");
			}, `Invited ${email}.`);
		}}>
			<label>Name of the person <input type="text" required maxLength={64} disabled={off} value={name} onChange={event => setName(event.target.value)} /></label>
			<label>Address <input type="email" required maxLength={254} disabled={off} value={email} onChange={event => setEmail(event.target.value)} /></label>
			<button type="submit" disabled={off}>Send invite</button>
		</form>
	</section>;
}

export function AccountView() {
	const client = useQueryClient();
	const { data, refetch } = useAccount();
	const recovered = useRouterState({ select: state => state.location.hash === "recovered" });
	const [name, setName] = useState(deviceName);
	const [email, setEmail] = useState("");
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
			{!data.recently_verified && <p className="controls">
				<button type="button" disabled={busy} onClick={() => void change(verify, "Confirmed. You can make changes for five minutes.")}>Confirm it's you</button>
				<span>to make changes.</span></p>}
			{status}
			{data.sends_mail && <form className="controls" onSubmit={event => {
				event.preventDefault();
				void change(() => account("/email", "POST", { email }), `Open the link that was sent to ${email} to confirm it.`);
			}}>
				<label>New address <input type="email" required maxLength={254} disabled={locked} value={email} onChange={event => setEmail(event.target.value)} /></label>
				<button type="submit" disabled={locked}>Change address</button>
			</form>}
		</section>
		<section className="panel">
			<h2>Passkeys</h2>
			{recovered && data.passkeys.length > 1 && <p role="alert">You're back in. Remove every passkey below that you no longer have, so that nobody else can use it.</p>}
			<p className="caption">Add one on every device you use, so that losing a device does not lock you out.</p>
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
		{data.account.is_admin && <People locked={!data.recently_verified} sendsMail={data.sends_mail} />}
	</div>;
}

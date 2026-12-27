import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useNavigate, useRouterState } from "@tanstack/react-router";
import { Fragment, lazy, Suspense, useCallback, useEffect, useState, type ComponentProps, type ComponentType, type FormEvent, type ReactNode } from "react";
import { account, addPasskey, deviceName, enroll, failure, passkeysSupported, signIn, verify, type Account, type AccountEvent, type Link, type Person, type PersonChange } from "./account-api";
import { refusedRetryMs, signedOut, useAccount, useAction, useToken } from "./account-state";
import { Collectors } from "./collectors";
import { time, type Credentials } from "./feeds";
import { useRefusalNote } from "./refusal";
import { Button, Hero } from "./ui";

const Unsupported = () => <p role="alert">This browser cannot use passkeys here. Open the page over HTTPS in a current browser.</p>;

/** Comes after the page, which has room for it from the start and works without it. */
const WelcomeArt = lazy<ComponentType>(() => import("./welcome-art").then(({ WelcomeArt }) => ({ default: WelcomeArt }), () => ({ default: () => null })));

/** Signs in with a passkey, or says why this browser can't. */
function SignInButton({ onDone, ...rest }: { onDone: () => Promise<unknown> } & Pick<ComponentProps<typeof Button>, "look" | "autoFocus">) {
	const { busy, run, status } = useAction();
	return <>
		{passkeysSupported() ? <Button {...rest} icon="key-round" disabled={busy}
			onClick={() => void run(async () => { await signIn(); await onDone(); })}>Sign in with a passkey</Button> : <Unsupported />}
		{status}
	</>;
}

function SignIn({ onDone }: { onDone: () => Promise<unknown> }) {
	return <Hero title="Sign in" seed="Eddington" art={<Suspense><WelcomeArt /></Suspense>}
		lede={<p>New here, or lost your passkeys? Ask an administrator for a link.</p>}
		actions={<SignInButton look="primary" autoFocus onDone={onDone} />} />;
}

/**
 * What a page shows to those who are not signed in. `button` signs in, and `page` is the sign-in page,
 * for when there is nothing else to show.
 */
export type GuestPage = ComponentType<{ button: ReactNode; page: ReactNode }>;

/** Shows the dashboard to a signed-in user, and the sign-in page or `Guest` to everyone else. */
export function AccountAccess({ Guest, children }: { Guest?: GuestPage; children: (credentials: Credentials) => ReactNode }) {
	const client = useQueryClient();
	const user = useAccount();
	const [revision, refresh] = useState(0);
	const [refused, setRefused] = useState(false);
	const { refetch } = user;
	const { keep, clear, note } = useRefusalNote();
	const onRefused = useCallback((note?: string) => {
		keep(note);
		// The session may have ended, which the account answers.
		void refetch();
		setRefused(true);
	}, [refetch, keep]);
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
		const onDone = async () => {
			clear();
			// Nothing that an earlier user loaded may stay.
			client.removeQueries({ predicate: query => query.queryKey[0] !== "session" && query.queryKey[0] !== "account" });
			await refetch();
			reconnect();
		};
		const page = <SignIn onDone={onDone} />;
		return <>{note}{Guest ? <Guest button={<SignInButton onDone={onDone} />} page={page} /> : page}</>;
	}
	if (!user.data) return <p role="alert">{failure(user.error)}</p>;
	if (refused) {
		return <>{note}<p role="alert">The Eddington API refused a request from this dashboard. Retrying shortly. <button type="button" onClick={reconnect}>Retry now</button></p></>;
	}
	// Another tab may sign in as somebody else, for whom nothing here may stay.
	const { account: { id }, can } = user.data;
	return <Fragment key={id}>{note}<MoveNotice user={user.data} refetch={refetch} />{children({ account: id, revision: `${id} ${revision}`, onRefused, canMaintain: can.maintain })}</Fragment>;
}

const Incomplete = () => <p role="alert">This link is incomplete. Open it exactly as you received it.</p>;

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
	: person.link_expires_at_unix !== null ? `Unused link, works until ${time(person.link_expires_at_unix)}`
	: !Number(person.passkeys) ? "Has not joined" : moving && !person.is_ready ? "Has not moved" : "";

const events: Record<string, string> = {
	admin_made: "Made an administrator", admin_removed: "No longer an administrator",
	disabled: "Disabled", enabled: "Enabled", signed_out: "Signed out everywhere",
	link_printed: "Link created", invite_sent: "Invite sent", recovery_sent: "Recovery link sent",
};

/** The latest changes to all accounts, loaded when someone opens it. */
function History() {
	const [open, setOpen] = useState(false);
	const history = useQuery({
		queryKey: ["people", "history"], enabled: open,
		queryFn: ({ signal }) => account<{ events: AccountEvent[] }>("/people/history", "GET", undefined, signal),
	});
	return <details onToggle={event => setOpen(event.currentTarget.open)}>
		<summary>History</summary>
		{history.error && <p role="alert">{failure(history.error)}</p>}
		{history.data && <div className="storage-scroll"><table>
			<thead><tr><th scope="col">When</th><th scope="col">Account</th><th scope="col">Change</th><th scope="col">By</th></tr></thead>
			<tbody>{history.data.events.map((event, index) => <tr key={index}>
				<td>{time(Date.parse(event.at) / 1000)}</td><th scope="row">{event.account}</th>
				<td>{events[event.kind] ?? event.kind.replaceAll("_", " ")}{event.detail && `: ${event.detail}`}</td><td>{event.actor}</td>
			</tr>)}</tbody>
		</table></div>}
	</details>;
}

/** Everything that administrators do with accounts. */
function People({ own, locked, sendsMail }: { own: string; locked: boolean; sendsMail: boolean }) {
	const client = useQueryClient();
	const people = useQuery({
		queryKey: ["people"],
		queryFn: ({ signal }) => account<{ people: Person[]; moving_to: string | null }>("/people", "GET", undefined, signal),
	});
	const [name, setName] = useState("");
	const [email, setEmail] = useState("");
	const [created, setCreated] = useState<{ name: string; link: string }>();
	const { busy, run, status } = useAction();
	const change = (action: () => Promise<unknown>, done: string) => run(async () => {
		setCreated(undefined);
		try { await action(); } finally { await client.invalidateQueries({ queryKey: ["people"] }); }
	}, done);
	const off = locked || busy;
	/** A server without email answers with the link instead of sending it. */
	const link = (name: string, email: string, path: string, body?: object) => change(async () => {
		const { link } = await account<{ link: string | null }>(path, "POST", body);
		if (link) setCreated({ name, link });
		if (body) {
			setName("");
			setEmail("");
		}
	}, sendsMail ? `Sent a link to ${email}.` : `Created a link for ${name}.`);
	const edit = (person: Person, what: PersonChange, question: string, done: string) => {
		if (confirm(question)) void change(() => account(`/people/${person.id}`, "POST", { change: what }), done);
	};
	return <section className="panel">
		<h2>People</h2>
		<p className="caption">Everyone here can see every commander. Only administrators can change anything besides their own account and collectors.
			{!sendsMail && " This server does not send email, so you pass on the links yourself."}</p>
		{status}
		{created && <div role="alert">
			<p>Send this link to {created.name} privately. Whoever opens it first can sign in as {created.name}. It works once, for one day, and is not shown again.</p>
			<div className="controls">
				<label>Link <input type="text" readOnly value={created.link} onFocus={event => event.target.select()} /></label>
				<button type="button" onClick={() => void navigator.clipboard.writeText(created.link)}>Copy</button>
			</div>
		</div>}
		{people.error && <p role="alert">{failure(people.error)}</p>}
		{people.data?.moving_to && <p>{people.data.people.filter(person => !person.is_disabled && !person.is_ready).length} without
			a passkey for {people.data.moving_to} yet.</p>}
		{people.data && <div className="storage-scroll"><table>
			<thead><tr><th scope="col">Name</th><th scope="col">Address</th><th scope="col">Passkeys</th><th scope="col">Status</th><th scope="col"><span className="visually-hidden">Actions</span></th></tr></thead>
			<tbody>{people.data.people.map(person => <tr key={person.id}>
				<th scope="row">{person.name}{person.is_admin && " (administrator)"}</th>
				<td>{person.email}{!person.is_verified && " (not confirmed)"}</td><td>{person.passkeys}</td><td>{linkStatus(person, Boolean(people.data.moving_to))}</td>
				<td><div className="controls">
					<button type="button" disabled={off || person.is_disabled} onClick={() => {
						if (!Number(person.passkeys) || confirm(`${sendsMail ? "Send" : "Create"} a link for ${person.name} to recover the account? Do this only if they asked for it.`)) {
							void link(person.name, person.email, `/people/${person.id}/link`);
						}
					}}>{Number(person.passkeys) ? sendsMail ? "Send recovery link" : "Create recovery link" : sendsMail ? "Send invite again" : "Create new link"}</button>
					{person.id !== own && <>
						<button type="button" disabled={off} onClick={() => person.is_admin
							? edit(person, "remove_admin", `Make ${person.name} an ordinary user, who can only read?`, `${person.name} is no longer an administrator.`)
							: edit(person, "make_admin", `Make ${person.name} an administrator, who can manage everything and everyone?`, `${person.name} is an administrator.`)}>
							{person.is_admin ? "Remove administrator" : "Make administrator"}</button>
						<button type="button" disabled={off || person.is_disabled} onClick={() =>
							edit(person, "sign_out", `Sign ${person.name} out everywhere? Unused links stop working too.`, `Signed ${person.name} out.`)}>Sign out</button>
						<button type="button" disabled={off} onClick={() => person.is_disabled
							? edit(person, "enable", `Let ${person.name} sign in again?`, `Enabled ${person.name}.`)
							: edit(person, "disable", `Disable ${person.name}? They are signed out, and their collectors stop uploading until you enable them again.`, `Disabled ${person.name}.`)}>
							{person.is_disabled ? "Enable" : "Disable"}</button>
					</>}
				</div></td>
			</tr>)}</tbody>
		</table></div>}
		<form className="controls" onSubmit={event => {
			event.preventDefault();
			void link(name, email, "/people", { name, email });
		}}>
			<label>Name of the person <input type="text" required maxLength={64} disabled={off} value={name} onChange={event => setName(event.target.value)} /></label>
			<label>Address <input type="email" required maxLength={254} disabled={off} value={email} onChange={event => setEmail(event.target.value)} /></label>
			<button type="submit" disabled={off}>{sendsMail ? "Send invite" : "Create account"}</button>
		</form>
		<History />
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
		<Collectors locked={!data.recently_verified} />
		{data.can.manage_people && <People own={data.account.id} locked={!data.recently_verified} sendsMail={data.sends_mail} />}
	</div>;
}

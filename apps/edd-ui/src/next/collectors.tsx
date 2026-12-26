import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useState, type FormEvent } from "react";
import { account, failure, passkeysSupported, verify, type Collector, type Pairing } from "./account-api";
import { useAccount, useAction, useToken } from "./account-state";
import { time } from "./feeds";

/** Approves the collector that shows a code. */
export function PairView() {
	const client = useQueryClient();
	const { data: user, refetch } = useAccount();
	const fromLink = useToken();
	const [typed, setTyped] = useState<string>();
	const [entered, setEntered] = useState("");
	const [answered, setAnswered] = useState<{ name: string; approved: boolean }>();
	const { busy, run, status } = useAction();
	// A new link replaces what was typed before it.
	const [seen, setSeen] = useState(fromLink);
	if (seen !== fromLink) {
		setSeen(fromLink);
		setTyped(undefined);
		setEntered("");
		setAnswered(undefined);
	}
	const code = entered || fromLink;
	const { data, error, isFetching } = useQuery({
		queryKey: ["pairing", code],
		queryFn: ({ signal }) => account<Pairing>("/pairing", "POST", { code }, signal),
		enabled: code !== "" && !answered, retry: false, gcTime: 0, staleTime: Infinity, refetchOnWindowFocus: false,
	});
	if (!user) return null;
	const answer = (name: string, approve: boolean) => run(async () => {
		if (approve && !user.recently_verified) {
			await verify();
			await refetch();
		}
		await account("/pairing/answer", "POST", { code, approve });
		setAnswered({ name, approved: approve });
		await client.invalidateQueries({ queryKey: ["collectors"] });
	});
	return <section className="panel account">
		<h1>Pair a collector</h1>
		{answered ? <p role="status">{answered.approved
			? <><strong>{answered.name}</strong> is paired. If its journal names a new commander, accept it on <Link to="/account">your account page</Link>.</>
			: <><strong>{answered.name}</strong> was not paired.</>}</p> : <>
			<p>The collector on your gaming PC shows a code. Enter it here.</p>
			<form className="controls" onSubmit={(event: FormEvent) => {
				event.preventDefault();
				setEntered((typed ?? code).trim());
			}}>
				<label>Code <input type="text" required autoComplete="off" autoCapitalize="characters" spellCheck={false} maxLength={16}
					value={typed ?? code} onChange={event => setTyped(event.target.value)} /></label>
				<button type="submit" disabled={busy || isFetching}>Find</button>
			</form>
			{error && <p role="alert">{failure(error)}</p>}
			{data && <>
				<p>Let <strong>{data.name}</strong> upload game events? {data.is_known
					? "It was paired before. Its earlier credential will stop working."
					: "It can't read anything."}</p>
				<p>Go on only if you started this yourself, just now, and the collector on your PC shows the code <strong>{code.toUpperCase()}</strong>.
					Nobody else may ask you to enter a code.</p>
				{passkeysSupported() || user.recently_verified ? <div className="controls">
					<button type="button" disabled={busy} onClick={() => void answer(data.name, true)}>Pair {data.name}</button>
					<button type="button" disabled={busy} onClick={() => void answer(data.name, false)}>Refuse</button>
				</div> : <p role="alert">This browser cannot use passkeys here. Open the page over HTTPS in a current browser.</p>}
			</>}
		</>}
		{status}
	</section>;
}

const refreshMs = 15_000;

/** The collectors that the user approved, or for an administrator all of them. */
export function Collectors({ locked }: { locked: boolean }) {
	const collectors = useQuery({
		queryKey: ["collectors"],
		queryFn: ({ signal }) => account<{ collectors: Collector[] }>("/collectors", "GET", undefined, signal),
		refetchInterval: refreshMs,
	});
	const { busy, run, status } = useAction();
	const change = (action: () => Promise<unknown>, done: string) => run(async () => {
		try { await action(); } finally { await collectors.refetch(); }
	}, done);
	const list = collectors.data?.collectors ?? [];
	const off = locked || busy;
	return <section className="panel">
		<h2>Collectors</h2>
		<p>A collector uploads the journals of a gaming PC. To add one, start it there and <Link to="/pair">enter its code</Link>.</p>
		{status}
		{collectors.error && <p role="alert">{failure(collectors.error)}</p>}
		{list.length > 0 && <div className="storage-scroll"><table>
			<thead><tr><th scope="col">Name</th><th scope="col">Commanders</th><th scope="col">Approved</th><th scope="col">Last upload</th><th scope="col"><span className="visually-hidden">Actions</span></th></tr></thead>
			<tbody>{list.map(collector => <tr key={collector.id}>
				<th scope="row">{collector.name}</th>
				<td>{collector.commanders.length ? <ul className="plain">{collector.commanders.map(({ frontier_id, name, commander, is_accepted }) => {
					const answer = (accept: boolean) => void change(
						() => account(`/collectors/${collector.id}/commanders`, "POST", { frontier_id, accept }),
						accept ? `Accepted ${name}. The journal arrives within a minute.` : `Declined ${name}.`);
					return <li key={frontier_id}>{name} ({frontier_id}){" "}
						{commander === null && is_accepted === null && <>is new. <button type="button" disabled={off} onClick={() => answer(true)}>Add {name}</button>{" "}
							<button type="button" disabled={off} onClick={() => answer(false)}>Decline {name}</button></>}
						{commander === null && is_accepted === false && <>was declined. <button type="button" disabled={off} onClick={() => answer(true)}>Add {name}</button></>}
						{commander === null && is_accepted && "is being added."}</li>;
				})}</ul> : "None yet"}</td>
				<td>{time(collector.approved_at_unix)} by {collector.approved_by}</td><td>{time(collector.last_used_at_unix)}</td>
				<td>{collector.is_revoked ? "Revoked" : <button type="button" disabled={off} aria-label={`Revoke ${collector.name}`} onClick={() => {
					if (confirm(`Revoke “${collector.name}”? It can't upload until it is paired again. What it has uploaded stays.`)) {
						void change(() => account(`/collectors/${collector.id}`, "DELETE"), `Revoked ${collector.name}.`);
					}
				}}>Revoke</button>}</td>
			</tr>)}</tbody>
		</table></div>}
	</section>;
}

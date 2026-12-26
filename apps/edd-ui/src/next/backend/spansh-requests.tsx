import { useQueryClient } from "@tanstack/react-query";
import { useContext, useEffect, useRef, useState } from "react";
import { sessionContext } from "../access";
import type { ImportFeed, SpanshRequest } from "../feeds";
import { moment } from "./eddn-health";

type Tier = SpanshRequest["tier"];
type State = SpanshRequest["state"];

const label: Record<Tier, string> = { day: "Daily", week: "Weekly" };
const explanation: Record<State, string> = {
	ready: "Not requested yet.",
	queued: "Queued. The worker looks for requests every five seconds between scheduled checks.",
	running: "Running. Backfill shows the import's progress.",
	unchanged: "No newer dump. Nothing was imported.",
	completed: "Imported.",
	failed: "Failed. Nothing about the automatic schedule changed. The worker's log and maintenance.json have the cause.",
	expired: "Expired. The worker did not take it within 15 minutes, so it will not run. Request it again.",
	interrupted: "Interrupted. The worker stopped before it finished. A later check can resume a partial import.",
};

export function SpanshControls({ feed, unavailable }: { feed: ImportFeed; unavailable: boolean }) {
	const credentials = useContext(sessionContext);
	const client = useQueryClient();
	const pending = useRef(false);
	const [busy, setBusy] = useState(false);
	const [notice, setNotice] = useState("");
	// The feed can repeat an older sample after a request was accepted. Until it shows
	// another request time than this one, the request counts as queued.
	const [accepted, setAccepted] = useState<Partial<Record<Tier, string | null>>>({});
	const requests = feed.spansh_requests?.map(item =>
		accepted[item.tier] === item.requested_at ? { ...item, state: "queued" as const, requested_at: null } : item);
	const ready = !unavailable && feed.spansh_worker_ready === true;

	// A click between the answer and the next render must not send a second request.
	useEffect(() => { if (!busy) pending.current = false; }, [busy]);

	const states = JSON.stringify(requests?.map(({ tier, state }) => [tier, state]) ?? []);
	const seen = useRef<Map<Tier, State>>(new Map());
	useEffect(() => {
		const current = new Map<Tier, State>(JSON.parse(states));
		const changed = [...current].filter(([tier, state]) => seen.current.has(tier) && seen.current.get(tier) !== state);
		for (const [tier, state] of current) seen.current.set(tier, state);
		if (changed.length) setNotice(changed.map(([tier, state]) => `${label[tier]} sync: ${explanation[state]}`).join(" "));
	}, [states]);

	if (credentials.canMaintain === false) return <p>Only an administrator can request a sync.</p>;
	if (!requests?.length) return <p>Manual sync is unavailable for this dashboard.</p>;

	async function request(tier: Tier) {
		if (!ready || pending.current) return;
		pending.current = true;
		setBusy(true);
		setNotice(`Sending ${label[tier].toLowerCase()} request…`);
		const refresh = () => client.invalidateQueries({ queryKey: ["imports", credentials.revision] });
		try {
			const response = await fetch("/v1/dashboard/maintenance", {
				method: "POST", mode: "same-origin", referrerPolicy: "same-origin", credentials: "same-origin", redirect: "error",
				headers: { "content-type": "application/json",
					...(credentials.token && { authorization: `Bearer ${credentials.token}` }) },
				body: JSON.stringify({ spansh: tier, apply: true }),
				signal: AbortSignal.timeout(10000),
			});
			if (response.status === 401 || response.status === 403) {
				setNotice("Dashboard access refused.");
				credentials.onRefused?.();
			} else if (response.status === 409) {
				setNotice("No new request accepted. One is already pending, or the worker is busy or stopped.");
				await refresh();
			} else {
				const result = await response.json();
				if (response.status !== 202 || result.status !== "queued" || result.tier !== tier) throw new Error();
				const previous = feed.spansh_requests?.find(item => item.tier === tier)?.requested_at ?? null;
				setAccepted(earlier => ({ ...earlier, [tier]: previous }));
				void refresh();
			}
		} catch {
			setNotice("Could not confirm the request. Check its status before retrying.");
			await refresh();
		} finally {
			setBusy(false);
		}
	}
	return <div className="spansh-requests">
		<p className="caption">Request one dump. The worker skips unchanged data. Unclaimed requests expire after 15 minutes.</p>
		{requests.map(({ tier, state, requested_at }) => <div className="controls" key={tier}>
			<button type="button" disabled={!ready || busy || state === "queued" || state === "running"}
				aria-describedby={`spansh-${tier}`}
				onClick={() => void request(tier)}>Request {label[tier].toLowerCase()} sync</button>
			<span id={`spansh-${tier}`} className={state === "failed" || state === "expired" || state === "interrupted" ? "attention" : undefined}>
				{explanation[state]}{requested_at && ` Requested ${moment(requested_at)}.`}</span>
		</div>)}
		{!ready && <p className="caption">{unavailable ? "Requests need a current imports feed."
			: "The worker cannot take a request now. It is busy or stopped, or it has no baseline yet."}</p>}
		<p role="status">{notice}</p>
	</div>;
}

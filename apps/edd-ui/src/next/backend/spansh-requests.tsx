import { useQueryClient } from "@tanstack/react-query";
import { useContext, useEffect, useRef, useState } from "react";
import { sessionContext } from "../access";
import type { ImportFeed, SpanshDump } from "../feeds";
import { moment } from "./eddn-health";

type Tier = SpanshDump["tier"];
type State = SpanshDump["state"];

const label: Record<Tier, string> = { month: "30-day", week: "7-day", day: "1-day" };
const explanation: Record<State, string> = {
	ready: "Not requested yet.",
	queued: "Queued. The worker runs requests one after another, between its scheduled checks.",
	running: "Running. Backfill shows the import's progress.",
	unchanged: "The latest dump was already imported.",
	completed: "Imported.",
	failed: "Failed. The automatic schedule goes on.",
	expired: "Expired. The worker did not take it in time, so it will not run. Request it again.",
	interrupted: "Interrupted. The worker stopped during this import several times. Request it again to continue.",
};
const reasons: Record<string, string> = {
	no_baseline: "Nothing is imported yet that this dump could extend.",
	month_pending: "A pinned monthly import has to finish first.",
	gap: "This dump starts after the end of coverage, so it would leave a gap. Request a longer one.",
	check_failed: "The dump site could not be read.",
	download_failed: "The download did not finish.",
	no_space: "The worker's disk or budget has no room for it.",
	import_failed: "The import stopped with an error. The worker's log has the cause.",
};

function describe({ state, reason, latest }: SpanshDump) {
	const parts = [explanation[state]];
	if (state === "failed" && reason) parts.push(reasons[reason] ?? "The worker's log has the cause.");
	if (state === "unchanged" && latest?.imported_at) parts.push(`Imported ${moment(latest.imported_at)}.`);
	return parts.join(" ");
}

export function SpanshControls({ feed, unavailable }: { feed: ImportFeed; unavailable: boolean }) {
	const credentials = useContext(sessionContext);
	const client = useQueryClient();
	const pending = useRef(false);
	const [busy, setBusy] = useState(false);
	const [notice, setNotice] = useState("");
	// The feed can repeat an older sample after a request was accepted. Until it shows
	// another request time than this one, the request counts as queued.
	const [accepted, setAccepted] = useState<Partial<Record<Tier, string | null>>>({});
	const requests = feed.spansh_dumps?.map(item =>
		accepted[item.tier] === item.requested_at ? { ...item, state: "queued" as const, can_request: false, requested_at: null } : item);

	// A click between the answer and the next render must not send a second request.
	useEffect(() => { if (!busy) pending.current = false; }, [busy]);

	const states = JSON.stringify(requests?.map(item => [item.tier, item.state, describe(item)]) ?? []);
	const seen = useRef<Map<Tier, State>>(new Map());
	useEffect(() => {
		const current: [Tier, State, string][] = JSON.parse(states);
		const changed = current.filter(([tier, state]) => seen.current.has(tier) && seen.current.get(tier) !== state);
		for (const [tier, state] of current) seen.current.set(tier, state);
		if (changed.length) setNotice(changed.map(([tier, , text]) => `${label[tier]} import: ${text}`).join(" "));
	}, [states]);

	if (credentials.canMaintain === false) return <p>Only an administrator can request an import.</p>;
	if (!requests?.length) return <p>Manual imports are unavailable for this dashboard.</p>;

	async function request(tier: Tier) {
		if (unavailable || pending.current) return;
		pending.current = true;
		setBusy(true);
		setNotice(`Sending ${label[tier]} request…`);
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
				const { error } = await response.json().catch(() => ({}));
				setNotice(error === "request_pending" ? `No new request accepted. A ${label[tier]} import is already pending.`
					: "No new request accepted. The worker is stopped, or it cannot take this one yet.");
				await refresh();
			} else {
				const result = await response.json();
				if (response.status !== 202 || result.status !== "queued" || result.tier !== tier) throw new Error();
				const previous = feed.spansh_dumps?.find(item => item.tier === tier)?.requested_at ?? null;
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
		<p className="caption">Each button imports the latest dump of its length, even if its dates are covered already. Requests wait for each other.</p>
		{requests.map(item => <div className="controls" key={item.tier}>
			<button type="button" disabled={unavailable || busy || !item.can_request}
				aria-describedby={`spansh-${item.tier}`}
				onClick={() => void request(item.tier)}>Import latest {label[item.tier]} dump</button>
			<span id={`spansh-${item.tier}`} className={["failed", "expired", "interrupted"].includes(item.state) ? "attention" : undefined}>
				{describe(item)}{item.requested_at && ` Requested ${moment(item.requested_at)}.`}</span>
		</div>)}
		{(unavailable || !feed.spansh_worker_ready) && <p className="caption">{unavailable ? "Requests need a current imports feed."
			: "The worker cannot take a request now. It is stopped, or it has no baseline yet."}</p>}
		<p role="status">{notice}</p>
	</div>;
}

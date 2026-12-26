import { Link } from "@tanstack/react-router";
import { useContext } from "react";
import { sessionContext } from "../access";
import { FEED_STALE_SECONDS, verdictLabels, type Assessment } from "../eddn-health";
import { readOutcomes } from "../eddn-outcomes";
import { bytes, number, statusLabel, useFeed, type ImportFeed } from "../feeds";
import { FeedStatus } from "../shared";
import { Alerts } from "./alerts";
import { SpanshControls } from "./spansh-requests";
import { moment, useEddnHealth } from "./eddn-health";
import { busyNote, isBusy, isHandling, review, stateLabel, tierLabel, type SpanshInput } from "./maintenance";

export function SpanshSummary({ data, status }: { data?: ImportFeed; status?: string }) {
	const maintenance = data?.maintenance;
	const chain = maintenance?.chain_state;
	return <>
		<h2>Spansh updates</h2>
		<FeedStatus data={data} status={status} />
		{maintenance ? <>
			<p><strong>{stateLabel(maintenance)}</strong> · as last reported</p>
			{isBusy(maintenance) && <p className="caption">{busyNote}</p>}
			{maintenance.tier && <p>{isHandling(maintenance) ? "Current" : "Last"} update · {tierLabel(maintenance.tier)}</p>}
			<p>Next check · {moment(maintenance.next_poll)}</p>
			<p>Covered until · {moment(chain?.chain?.covered_until)}</p>
			<details>
				<summary>Daily and weekly import windows</summary>
				{(["day", "week"] as const).map(kind => {
					const generation = chain?.latest_generations?.find(item => item.kind === kind);
					const label = tierLabel(kind).toLowerCase();
					return <p key={kind}>{generation ? <>
						Latest {label} import · {generation.complete ? "Complete" : "Incomplete"}<br />
						{moment(generation.window_start)} → {moment(generation.effective_cutoff)}
					</> : `No ${label} import reported`}</p>;
				})}
				<p className="caption">Reported imports only. A missing date means the worker has no verified bound.</p>
			</details>
		</> : <p>{data ? "No maintenance report" : status ? "Status unavailable" : "Checking schedule…"}</p>}
	</>;
}

export function OverviewView({ result, ...spansh }: { result: Assessment } & SpanshInput) {
	const { headline, pending, alerts } = review({ result, ...spansh });
	const { imports, importStatus } = spansh;
	const current = imports?.received_at_ms != null && spansh.now - imports.received_at_ms <= FEED_STALE_SECONDS * 1000;
	const { backlog, checking, stale } = result;
	const held = readOutcomes(result.worker?.outcomes).outcomes?.held;
	return <div className="maintenance-grid">
		<section className="panel maintenance-alerts" aria-label="What needs attention">
			<h2><span role="status" aria-busy={pending}>{headline}</span></h2>
			<Alerts alerts={alerts} linked />
		</section>
		<section className="panel">
			<h2>Live galaxy feed</h2>
			<p><strong>{checking ? "Checking…" : verdictLabels[result.verdict]}</strong> · {result.reason}</p>
			{backlog && <p>Waiting to be processed{stale && " at the last report"} · {number(backlog.pending.toString())}</p>}
			{held !== undefined && <p>Kept for replay{stale && " at the last report"} · {number(held.toString())}</p>}
			<Link to="/backend/ingest">Inspect EDDN messages</Link>
		</section>
		<section className="panel">
			<SpanshSummary data={imports} status={importStatus} />
			{imports && <SpanshControls feed={imports} unavailable={!current || !!importStatus || imports.status !== "available"} />}
			<Link to="/backend/backfill">View imports and schedule</Link>
			<Link to="/galaxy">Inspect the coverage timeline</Link>
		</section>
		<section className="panel">
			<h2>Database</h2>
			<p>{imports?.database_bytes != null ? `Size at last report · ${bytes(imports.database_bytes)}`
				: imports ? statusLabel(imports.status) + " · size unknown" : "Size unknown"}</p>
			<Link to="/backend/storage">Inspect storage and locks</Link>
			<Link to="/backend/query-performance">Investigate slow queries</Link>
			<Link to="/backend/timing">Check write speed</Link>
		</section>
		<section className="panel">
			<h2>Evidence</h2>
			<Link to="/backend/events">Inspect the commander journal</Link>
			<Link to="/backend/snapshots">Compare store and import snapshots</Link>
		</section>
	</div>;
}

export function Overview() {
	const { result, now, resumed } = useEddnHealth();
	const imports = useFeed<ImportFeed>("imports", useContext(sessionContext));
	return <OverviewView result={result} imports={imports.data} importStatus={imports.status} now={now} resumed={resumed} />;
}

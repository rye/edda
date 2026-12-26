import { Link } from "@tanstack/react-router";
import { useContext } from "react";
import { sessionContext } from "../access";
import { verdictLabels } from "../eddn-health";
import { readOutcomes } from "../eddn-outcomes";
import { bytes, number, statusLabel, useFeed, type ImportFeed } from "../feeds";
import { FeedStatus } from "../shared";
import { moment, useEddnHealth } from "./eddn-health";

export function SpanshSummary({ data, status }: { data?: ImportFeed; status?: string }) {
	const maintenance = data?.maintenance;
	const chain = maintenance?.chain_state;
	return <>
		<h2>Spansh updates</h2>
		<FeedStatus data={data} status={status} />
		{maintenance ? <>
			<p><strong>{maintenance.phase}{maintenance.tier && " · " + maintenance.tier}</strong> · last reported</p>
			<p>Next check · {moment(maintenance.next_poll)}</p>
			<p>Covered through · {moment(chain?.chain?.covered_until)}</p>
			{(chain?.broken_chain || !!chain?.chain?.gaps.length) && <p className="attention">Coverage gap reported</p>}
			<details>
				<summary>Daily and weekly import windows</summary>
				{(["day", "week"] as const).map(kind => {
					const generation = chain?.latest_generations?.find(item => item.kind === kind);
					const label = kind === "day" ? "daily" : "weekly";
					return <p key={kind}>{generation ? <>
						Latest {label} import · {generation.complete ? "complete" : "incomplete"}<br />
						{moment(generation.window_start)} → {moment(generation.effective_cutoff)}
					</> : `No ${label} import reported`}</p>;
				})}
				<p className="caption">Reported imports only. A missing date means the worker has no verified bound.</p>
			</details>
			{maintenance.last_error && <p className="attention">{maintenance.last_error}</p>}
		</> : <p>{data ? "No maintenance report" : status ? "Status unavailable" : "Checking schedule…"}</p>}
	</>;
}

export function Overview() {
	const { result } = useEddnHealth();
	const imports = useFeed<ImportFeed>("imports", useContext(sessionContext));
	const held = readOutcomes(result.worker?.outcomes).outcomes?.held;
	return <div className="maintenance-grid">
		<section className="panel">
			<h2>Live galaxy feed</h2>
			<p><strong>{verdictLabels[result.verdict]}</strong> · {result.reason}</p>
			{result.backlog && <p>Pending at last report · {number(result.backlog.pending.toString())}</p>}
			{held !== undefined && <p>Kept for replay · {number(held.toString())}</p>}
			<Link to="/backend/ingest">Inspect EDDN messages</Link>
		</section>
		<section className="panel">
			<SpanshSummary {...imports} />
			<Link to="/backend/backfill">View imports and schedule</Link>
			<Link to="/galaxy">Inspect the coverage timeline</Link>
		</section>
		<section className="panel">
			<h2>Database</h2>
			<p>{imports.data?.database_bytes != null ? bytes(imports.data.database_bytes)
				: imports.data ? statusLabel(imports.data.status) + " · size unknown" : "Size unknown"}</p>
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

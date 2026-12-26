import { useContext } from "react";
import { sessionContext } from "../access";
import { Density, useDensityColors, type ColorProps } from "../density-figure";
import { number, supportedData, useFeed, type CoverageFeed, type Snapshot } from "../feeds";
import { FeedStatus, Metrics } from "../shared";

export function SnapshotsSection() {
	return <SnapshotsView {...useFeed<CoverageFeed>("coverage", useContext(sessionContext))} />;
}

export function SnapshotsView({ data, status }: { data?: CoverageFeed; status?: string }) {
	const colors = useDensityColors();
	return <>
		<FeedStatus data={data} status={status} />
		<div className="snapshots">
			<SnapshotCard kind="store" snapshot={data?.snapshots?.store} {...colors} />
			<SnapshotCard kind="import" snapshot={data?.snapshots?.import} {...colors} />
		</div>
	</>;
}

function SnapshotCard({ kind, snapshot, colors, setColors }: { kind: "import" | "store"; snapshot?: Snapshot } & ColorProps) {
	const data = supportedData(snapshot);
	const gap = snapshot?.resumed_gap_ordinals;
	const chain = data?.spansh_coverage?.chain;
	const nominalEnd = data?.spansh_coverage?.nominal_covered_until;
	return <section className="panel" data-snapshot={kind}>
		<h2>{kind === "store" ? "Store snapshot" : "Import snapshot"}</h2>
		<p className="caption" title={snapshot?.source}>{snapshot ? [
			snapshot.source, snapshot.complete ? "Complete" : "Incomplete", snapshot.observed_at,
		].filter(Boolean).join(" · ") : "No snapshot"}</p>
		<Metrics values={[
			["Systems", number(data?.systems)], ["Populated", number(data?.populated)],
			["Population unknown", number(data?.population_unknown)], ["People", number(data?.people)],
			["Ordinal", number(snapshot?.ordinal)],
		]} />
		<p className="caption">{snapshot && !data ? "Unsupported snapshot schema" :
			[gap != null && BigInt(gap) > 0n ? `${number(gap)} earlier ordinals omitted` : "",
				data?.truncated ? "Truncated snapshot" : ""].filter(Boolean).join(" · ") || " "}</p>
		{chain && <section>
			<h3>Spansh coverage</h3>
			<Metrics values={[
				["Baseline", chain.baseline_status],
				["Anchor artifact", chain.anchor?.artifact ?? "—"],
				["Continuous since", chain.baseline_status === "anchored" ? "Start (full dump)" : chain.continuous_since ?? "—"],
				["Covered until", chain.covered_until ?? "—"],
				...nominalEnd && nominalEnd !== chain.covered_until
					? [["Nominal end", nominalEnd] as [string, string]] : [],
			]} />
			{chain.gaps.length > 0 && <details>
				<summary>Gaps ({chain.gaps.length})</summary>
				<ul>{chain.gaps.map(({ from, until }) => <li key={from}>{from} to {until}</li>)}</ul>
			</details>}
		</section>}
		<Density data={data} colors={colors} setColors={setColors} />
	</section>;
}

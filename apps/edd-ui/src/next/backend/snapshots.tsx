import { useContext } from "react";
import { sessionContext } from "../access";
import { Density, useDensityColors, type ColorProps } from "../density-figure";
import { number, supportedData, useFeed, type CoverageFeed, type Numeric, type Snapshot } from "../feeds";
import { Ago, Badge, Empty, Facts, Grid, Panel, Stat, StatStrip, type Fact } from "../ui";
import { moment } from "./eddn-health";
import { FeedNotice } from "./freshness";
import reports from "./report.module.css";

export function SnapshotsSection() {
	return <SnapshotsView {...useFeed<CoverageFeed>("coverage", useContext(sessionContext))} />;
}

export function SnapshotsView({ data, status }: { data?: CoverageFeed; status?: string }) {
	const colors = useDensityColors();
	return <>
		<FeedNotice data={data} status={status} subject="The snapshot report" />
		{data && <Grid min="26rem">
			<SnapshotCard kind="store" snapshot={data.snapshots?.store} {...colors} />
			<SnapshotCard kind="import" snapshot={data.snapshots?.import} {...colors} />
		</Grid>}
	</>;
}

const count = (value?: Numeric | null) => value == null ? undefined : number(value);
const compact = new Intl.NumberFormat("en", { notation: "compact", maximumFractionDigits: 1 });
/** Large totals in few digits, with all of them in the tooltip. */
const large = (value?: Numeric | null) => value == null ? undefined : BigInt(value) < 10_000_000n ? number(value) : <span title={number(value)}>{compact.format(BigInt(value))}</span>;
const baselines: Record<string, string> = { anchored: "A full import", "baseline incomplete": "A full import that is not complete", unanchored: "No full import" };

function SnapshotCard({ kind, snapshot, colors, setColors }: { kind: "import" | "store"; snapshot?: Snapshot } & ColorProps) {
	const data = supportedData(snapshot);
	const gap = snapshot?.resumed_gap_ordinals;
	const chain = data?.spansh_coverage?.chain;
	const nominalEnd = data?.spansh_coverage?.nominal_covered_until;
	const notes = [snapshot && !data && "This page cannot read this version of the snapshot.",
		gap != null && BigInt(gap) > 0n && `${number(gap)} earlier records are not in it.`, data?.truncated && "It was cut off, so the numbers are too low."].filter(Boolean);
	return <div data-snapshot={kind}><Panel title={kind === "store" ? "Everything stored" : "The last import"}
		note={snapshot && <>Counted <Ago time={snapshot.observed_at} unknown="at an unknown time" /></>}
		actions={snapshot && <Badge tone={snapshot.complete ? "ok" : "warn"}>{snapshot.complete ? "Complete" : "Incomplete"}</Badge>}>
		{!snapshot ? <Empty title="No snapshot yet" icon="clock">{kind === "store" ? "One is taken each day." : "An import leaves one behind."}</Empty> : <div className={reports.stack}>
			{notes.length > 0 && <p className={reports.note}>{notes.join(" ")}</p>}
			<StatStrip>
				<Stat label="Systems" value={large(data?.systems)} />
				<Stat label="Populated" value={large(data?.populated)} />
				<Stat label="People" value={large(data?.people)} />
			</StatStrip>
			<Density data={data} colors={colors} setColors={setColors} />
			<details>
				<summary>Details</summary>
				<Facts min="12rem" facts={[
					["Source", snapshot.source], ["Counted", moment(snapshot.observed_at)], ["Records read", count(snapshot.ordinal)], ["Population unknown", count(data?.population_unknown)],
					...chain ? [
						["Starts from", chain.anchor && chain.baseline_status === "unanchored" ? "A full import, with gaps after it" : baselines[chain.baseline_status] ?? chain.baseline_status], ["Full import", chain.anchor?.artifact ?? "None"],
						["Continuous since", chain.baseline_status === "anchored" ? "The very beginning" : moment(chain.continuous_since)],
						["Covered until", moment(chain.covered_until)],
						...nominalEnd && nominalEnd !== chain.covered_until ? [["Nominal end", moment(nominalEnd)]] satisfies Fact[] : [],
					] satisfies Fact[] : [],
				]} />
				{chain && chain.gaps.length > 0 && <>
					<h3>{chain.gaps.length === 1 ? "1 gap" : `${chain.gaps.length} gaps`}</h3>
					<ul>{chain.gaps.map(({ from, until }) => <li key={from}>{moment(from)} to {moment(until)}</li>)}</ul>
				</>}
			</details>
		</div>}
	</Panel></div>;
}

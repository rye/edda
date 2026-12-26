import { useContext, useMemo } from "react";
import { sessionContext } from "../access";
import { coverageAt, coverageOf, lastCutoff, timeName } from "../coverage-days";
import { CoverageTimeline } from "../coverage-timeline";
import { duration, FEED_STALE_SECONDS } from "../eddn-health";
import { statusLabel, useFeed, type CoverageFeed, type EddnStatusFeed, type ImportFeed } from "../feeds";
import { useServerClock } from "../server-clock";
import { chainOf } from "../timeline-data";
import { Loading, Notice, Panel } from "../ui";
import { DaysPanel } from "./days";
import { useClock } from "./eddn-health";
import { ImportPanel } from "./imports";

/** What the imported dumps and the live feed cover, and the buttons that import more. */
export function CoverageSection() {
	const credentials = useContext(sessionContext);
	const coverage = useFeed<CoverageFeed>("coverage", credentials);
	const imports = useFeed<ImportFeed>("imports", credentials);
	const eddn = useFeed<EddnStatusFeed>("eddn-status", credentials);
	return <CoverageView coverage={coverage.data} coverageError={coverage.status} imports={imports.data} importError={imports.status} eddn={eddn.data} eddnError={eddn.status} />;
}

export function CoverageView({ coverage, coverageError, imports, importError, eddn, eddnError }: {
	coverage?: CoverageFeed; coverageError?: string; imports?: ImportFeed; importError?: string; eddn?: EddnStatusFeed; eddnError?: string;
}) {
	const { now: tick } = useClock();
	const clock = useServerClock(eddn, imports, coverage);
	const now = clock?.now ?? tick;
	const [spansh, source] = useMemo(() => chainOf(imports, coverage), [imports, coverage]);
	const imported = useMemo(() => coverageOf(spansh), [spansh]);
	const last = coverageAt(spansh, lastCutoff(now))?.days[1];
	const age = imports?.received_at_ms == null ? undefined : (tick - imports.received_at_ms) / 1000;
	const stale = age === undefined || age > FEED_STALE_SECONDS;
	const answered = imports?.status === "available";
	const unavailable = stale || Boolean(importError) || !answered;
	const waiting = !imports && !importError || !spansh && !coverage && !coverageError;
	const observed = source === "snapshot" ? coverage?.snapshots?.store?.data.spansh_coverage ? coverage.snapshots.store.observed_at : coverage?.snapshots?.import?.observed_at : undefined;
	return <>
		{imports && answered && (stale || importError) && <Notice tone="warn">
			{stale ? `The server last answered ${age === undefined ? "at an unknown time" : `${duration(age)} ago`}, so this may have changed since.` : `The last request to the server failed. This is from ${duration(age)} ago.`}
			{" "}This page keeps trying. Until it answers, nothing can be imported.</Notice>}
		{!answered && !waiting && <Notice tone="danger">The import status cannot be read{imports && imports.status !== "unavailable" ? `: ${statusLabel(imports.status).toLowerCase()}` : ""}. This page keeps trying. If it stays like this, check the API server and its database.</Notice>}
		{waiting ? <Panel><Loading label="Reading the coverage…" lines={5} /></Panel>
			: <DaysPanel spansh={spansh} now={now} dumps={imports?.spansh_dumps} nextCheck={imports?.maintenance?.lease_holder ? imports.maintenance.next_poll : undefined}
				asOf={observed ? timeName(Date.parse(observed)) : undefined}
				unknown={answered ? imports?.maintenance ? "The import worker has not finished an import yet, so there is nothing to measure." : "There is no report from an import worker. Either none has run yet, or the dashboard's database login cannot read edda_galaxy.maintenance_status."
					: "Neither the import worker nor a snapshot could be read."} />}
		<ImportPanel feed={answered ? imports : undefined} coverage={imported} last={last} now={now} unavailable={unavailable} />
		<CoverageTimeline imports={imports} coverage={coverage} eddn={eddn} eddnError={eddnError} clock={clock} />
	</>;
}

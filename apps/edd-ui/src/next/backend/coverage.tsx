import { useContext } from "react";
import { sessionContext } from "../access";
import { CoverageTimeline } from "../coverage-timeline";
import { FEED_STALE_SECONDS } from "../eddn-health";
import { useFeed, type CoverageFeed, type EddnStatusFeed, type ImportFeed } from "../feeds";
import { FeedStatus } from "../shared";
import { useClock } from "./eddn-health";
import { SpanshControls } from "./spansh-requests";

/** What the imported dumps and the live feed cover, and the buttons that import more. */
export function CoverageSection() {
	const credentials = useContext(sessionContext);
	const coverage = useFeed<CoverageFeed>("coverage", credentials);
	const imports = useFeed<ImportFeed>("imports", credentials);
	const eddn = useFeed<EddnStatusFeed>("eddn-status", credentials);
	const { now } = useClock();
	return <div className="coverage-section">
		<RequestImports imports={imports.data} status={imports.status} now={now} />
		<CoverageTimeline imports={imports.data} coverage={coverage.data} eddn={eddn.data} eddnError={eddn.status} />
	</div>;
}

export function RequestImports({ imports, status, now }: { imports?: ImportFeed; status?: string; now: number }) {
	const current = imports?.received_at_ms != null && now - imports.received_at_ms <= FEED_STALE_SECONDS * 1000;
	return <section className="panel" aria-labelledby="request-imports">
		<h2 id="request-imports">Request an import</h2>
		<FeedStatus data={imports} status={status} />
		{imports && <SpanshControls feed={imports} unavailable={!current || Boolean(status) || imports.status !== "available"} />}
	</section>;
}

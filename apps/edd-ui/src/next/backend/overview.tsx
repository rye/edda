import { Link } from "@tanstack/react-router";
import { useContext, type ReactNode } from "react";
import { sessionContext } from "../access";
import { verdictLabels, type Assessment } from "../eddn-health";
import { readOutcomes } from "../eddn-outcomes";
import { bytes, number, statusLabel, useFeed, type ImportFeed } from "../feeds";
import { Badge, Facts, Grid, Icon, Panel, Verdict, type Fact } from "../ui";
import { Alerts } from "./alerts";
import { healthLooks, useEddnHealth } from "./eddn-health";
import { FeedNotice, since, Updated } from "./freshness";
import { busyNote, isBusy, isHandling, review, stateLabel, tierLabel, type SpanshInput } from "./maintenance";
import styles from "./report.module.css";
import type { TilesFeed } from "./tiles";

const More = ({ to, children }: { to: string; children: ReactNode }) =>
	<Link to={to}>{children}<Icon name="chevron-right" /></Link>;

export function SpanshSummary({ data, status }: { data?: ImportFeed; status?: string }) {
	const maintenance = data?.maintenance;
	return <>
		<FeedNotice data={data} status={status} subject="The import report" lines={3} />
		{maintenance ? <>
			<p className={styles.lead}>{stateLabel(maintenance)}</p>
			{isBusy(maintenance) && <p className={styles.quiet}>{busyNote}</p>}
			<Facts facts={[
				["Covered until", since(maintenance.chain_state?.chain?.covered_until)],
				["Next check", since(maintenance.next_poll) ?? "Not planned"],
				...maintenance.tier ? [[`${isHandling(maintenance) ? "Current" : "Last"} update`, tierLabel(maintenance.tier)] satisfies Fact] : [],
			]} />
		</> : data?.status === "available" && <p className={styles.lead}>No report from the import worker</p>}
	</>;
}

const tones = { urgent: "danger", warning: "warn", unknown: "quiet" } as const;

export function OverviewView({ result, tiles, ...spansh }: { result: Assessment; tiles?: TilesFeed } & SpanshInput) {
	const { headline, pending, alerts } = review({ result, tiles, ...spansh });
	const { imports, importStatus } = spansh;
	const { backlog, checking, stale, verdict, reason, worker } = result;
	const held = readOutcomes(worker?.outcomes).outcomes?.held;
	const look = healthLooks[verdict];
	const as = (label: string) => stale ? `${label} at the last report` : label;
	return <>
		<Verdict tone={alerts.length ? tones[alerts[0].level] : pending ? "quiet" : "ok"}
			note={!alerts.length && !pending && "The live feed and the imports report no problem."}
			title={<span role="status" aria-busy={pending}>{headline}</span>}>
			<Alerts alerts={alerts} linked />
		</Verdict>
		<Grid min="22rem" className={styles.equal}>
			<Panel title="Live capture" actions={!checking && <Badge tone={look.tone} icon={look.icon}>{verdictLabels[verdict]}</Badge>}>
				<p className={styles.lead}>{checking ? "Checking…" : reason}</p>
				{(backlog || held !== undefined) && <Facts facts={[
					...backlog ? [[as("Waiting to be processed"), number(backlog.pending.toString())] satisfies Fact] : [],
					...held !== undefined ? [[as("Kept for replay"), number(held.toString())] satisfies Fact] : [],
				]} />}
				<nav aria-label="Live capture"><More to="/backend/ingest">Live capture</More><More to="/backend/timing">Write speed</More></nav>
			</Panel>
			<Panel title="Imports">
				<SpanshSummary data={imports} status={importStatus} />
				<nav aria-label="Imports"><More to="/backend/coverage">Coverage &amp; imports</More><More to="/backend/backfill">Import worker</More></nav>
			</Panel>
			<Panel title="Database" note={imports?.database_bytes != null && <Updated data={imports} />}>
				<p className={styles.lead}>{imports?.database_bytes != null ? <>{bytes(imports.database_bytes)} in use</>
					: imports && imports.status !== "available" ? `${statusLabel(imports.status)}, size unknown` : "Size unknown"}</p>
				<nav aria-label="Database"><More to="/backend/storage">Storage</More><More to="/backend/query-performance">Slow queries</More><More to="/backend/search-requests">Search results</More></nav>
			</Panel>
			<Panel title="Look closer">
				<p className={styles.lead}>Raw data and map settings</p>
				<nav aria-label="Look closer"><More to="/backend/events">Live events</More><More to="/backend/map-tiles">Map tiles</More><More to="/backend/snapshots">Snapshots</More><More to="/backend/map-sound">Map sound</More></nav>
			</Panel>
		</Grid>
	</>;
}

export function Overview() {
	const { result, now, resumed } = useEddnHealth();
	const session = useContext(sessionContext);
	const imports = useFeed<ImportFeed>("imports", session), tiles = useFeed<TilesFeed>("tiles", session);
	return <OverviewView result={result} tiles={tiles.data} imports={imports.data} importStatus={imports.status} now={now} resumed={resumed} />;
}

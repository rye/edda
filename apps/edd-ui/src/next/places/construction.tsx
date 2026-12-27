import { useMemo } from "react";
import { Link } from "@tanstack/react-router";
import { Ago, Badge, Empty, ErrorNotice, Icon, Loading, Meter, Notice, Panel, Ring, Table, type Column } from "../ui";
import { LineChart, type Series } from "../ui/chart";
import { milliseconds, useNow } from "../ui/time";
import { explain, useDepotHistory, type Depot, type Requirement } from "./api";
import styles from "./construction.module.css";
import { percentText, totals, type Build } from "./construction-data";

const tons = (amount: number) => `${amount.toLocaleString("en")} t`;
const percent = (value: number) => value >= 100 ? "100%" : value > 0 ? percentText(value / 100) : "0%";

/** What the report means, in one sentence. */
function meaning(build: Build) {
	const at = build.at === undefined ? "at an unknown time" : <Ago time={new Date(build.at)} />;
	switch (build.stage) {
		case "complete": return <>The station is built. The game said so {at}.</>;
		case "failed": return <>The construction failed. The game said so {at}.</>;
		case "delivered": return <>Everything had been delivered {at}. The game had not called the station finished yet.</>;
		case "building": return <>This is what the site reported when you docked there, {at}. Others may have delivered more since.</>;
		case "unknown": return <>You were there {at}, but the report did not say how far it was.</>;
	}
}

export function ConstructionPanel({ id, system, build, depot }: { id: string; system?: string; build?: Build; depot: { data?: Depot | null; error: unknown; isPending: boolean; refetch: () => unknown } }) {
	const failure = Boolean(depot.error) && <ErrorNotice retry={() => void depot.refetch()}>Your construction reports could not be {depot.data ? "refreshed" : "loaded"}. {explain(depot.error)}</ErrorNotice>;
	if (!depot.data && depot.isPending) return <Panel title="Construction"><Loading label="Loading the construction report" lines={6} /></Panel>;
	if (!build) return <>{failure}{!depot.error && <Panel title="Construction"><Empty title="Progress unknown" icon="hard-hat">
		Only the site itself says how far it is, to those who dock there. Dock there once with your collector running, and its needs appear here.</Empty></Panel>}</>;
	const resources = depot.data?.snapshot?.resources ?? [];
	const listed = resources.length > 0;
	const sum = totals(resources);
	const closed = build.stage === "complete" || build.stage === "failed";
	const columns: Column<Requirement>[] = [
		{ id: "name", label: "Commodity", value: row => row.display_name },
		{ id: "progress", label: "Delivered", value: row => row.required ? row.provided / row.required : 1, descending: true,
			cell: row => <Meter bare label={`${row.display_name} delivered`} value={row.provided} max={Math.max(1, row.required)} tone={row.remaining === 0 ? "ok" : "accent"} text={`${row.provided.toLocaleString("en")} of ${tons(row.required)}`} /> },
		{ id: "remaining", label: "Still needed", end: true, descending: true, value: row => row.remaining,
			cell: row => row.remaining === 0 ? <Badge tone="ok" icon="check">Done</Badge> : <strong className={styles.needed}>{tons(row.remaining)}</strong> },
		{ id: "payment", label: "Pays", end: true, descending: true, value: row => row.payment, cell: row => row.payment == null ? undefined : `${row.payment.toLocaleString("en")} cr/t` },
		...closed || !system ? [] : [{ id: "find", label: "Where to buy", end: true, cell: (row: Requirement) => row.remaining === 0 ? <span className={styles.quiet}>Not needed</span>
			: <Link to="/search" search={{ commodity: row.display_name, system } as never}>Find sellers<span className="visually-hidden"> of {row.display_name}</span></Link> }],
	];
	return <>
		{failure}
		<Panel className={styles.panel}>
			<div className={styles.top}>
				<Ring label="Built" size="11rem" value={build.progress} max={1} text={build.text} tone={build.stage === "complete" ? "ok" : build.stage === "failed" ? "danger" : "accent"}>
					<span className={styles.center}><strong>{build.stage === "complete" ? <Icon name="check" size="3rem" /> : build.progress === undefined ? "?" : percentText(build.progress).replace("Under ", "<")}</strong><small>{build.stage === "complete" ? "Complete" : build.stage === "failed" ? "Failed" : "built"}</small></span>
				</Ring>
				<div className={styles.words}>
					<h2>{build.stage === "complete" ? "Finished" : build.stage === "failed" ? "Construction failed" : build.stage === "delivered" ? "Everything is delivered" : "Under construction"}</h2>
					<p>{meaning(build)}</p>
					{listed && build.stage !== "complete" && <dl>
						<div><dt>Delivered</dt><dd>{tons(sum.provided)}<small> of {tons(sum.required)}</small></dd></div>
						<div><dt>Still needed</dt><dd>{tons(sum.remaining)}</dd></div>
						<div><dt>Commodities done</dt><dd>{sum.done}<small> of {sum.kinds}</small></dd></div>
					</dl>}
				</div>
			</div>
			{!listed && !closed && <Notice tone="quiet">The report did not list what the site needs, so nobody can tell what is missing.</Notice>}
			{build.outdated && <Notice tone="info">You delivered something after this report. It counts here once you dock again.</Notice>}
			{build.unread && <Notice tone="warn">A newer report from this site could not be read, so this may be out of date.</Notice>}
			{depot.data?.transport_gap && !closed && <Notice tone="quiet">Some of your journal has not arrived yet, so a newer report may still come.</Notice>}
		</Panel>
		{listed && <Panel title={build.stage === "complete" ? "What it took" : "What it needs"} note={build.stage === "building" ? "The largest gaps first." : undefined}>
			<Table label="Commodities for the construction" columns={columns} rows={resources} rowKey={row => row.name} sort={closed ? ["name"] : ["remaining", true]} remember={`${id} needs`} /></Panel>}
		<Progress id={id} closed={closed} />
	</>;
}

/** How far each report said it was. Nothing changes after the last one of a site that is `closed`. */
function Progress({ id, closed }: { id: string; closed: boolean }) {
	const history = useDepotHistory(id);
	const now = useNow();
	const series = useMemo((): Series[] => {
		const points = (history.data?.observations ?? []).flatMap(report => {
			const at = milliseconds(report.evidence?.observed_at);
			const value = report.construction_complete ? 1 : report.construction_progress;
			return at === undefined || value == null ? [] : [[at, value * 100] as const];
		}).sort((a, b) => a[0] - b[0]);
		const last = points.at(-1);
		return last ? [{ id: "progress", label: "Built", color: 1, points: closed ? points : [...points, [Math.max(now, last[0]), last[1]]] }] : [];
	}, [history.data, now, closed]);
	const failure = Boolean(history.error) && <ErrorNotice retry={() => void history.refetch()}>Your earlier reports from this site could not be {history.data ? "refreshed" : "loaded"}. {explain(history.error)}</ErrorNotice>;
	const steps = series.length ? series[0].points.length - (closed ? 0 : 1) : 0;
	// One report is no progress. The panel above has it.
	if (steps < 2) return failure || null;
	return <Panel title="Progress over time" note={<>{history.data?.has_more ? `The last ${steps.toLocaleString("en")} times` : `All ${steps.toLocaleString("en")} times`} that your reports said something new.{history.data?.has_more && " Earlier ones are not shown."} Each holds until the next one{closed ? "" : ", and dots follow the last"}.</>}>
		{failure}
		<LineChart label="How much was built" series={series} format={percent} until={closed ? undefined : series[0].points.at(-2)![0]} area steps zero height={240} /></Panel>;
}

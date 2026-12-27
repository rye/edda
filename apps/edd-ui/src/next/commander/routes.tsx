/** Which systems of a plotted route the public catalog lacked before the plot. */
import { useNavigate } from "@tanstack/react-router";
import { useMemo, useState } from "react";
import type { CheckedRoute, PlottedRoute, RouteBaseline, RouteCheck, RouteCount, RouteWaypoint, WaypointClass, WaypointDoubt } from "../commander-api";
import { usePageLocation } from "../page-location";
import { Ago, Badge, Button, Empty, Facts, Field, Notice, Panel, relativeTime, Table, useNow, type Column, type Tone } from "../ui";
import { milliseconds } from "../ui/time";
import styles from "./commander.module.css";
import { Loaded, SystemLink, Trust } from "./parts";
import { useRead } from "./reads";
import { count, plural } from "./words";

const kinds: readonly (readonly [id: Exclude<WaypointClass, "uncertain">, label: string, meaning: string, tone: Tone])[] = [
	["not_in_catalog", "Not in the catalog", "Missing from the public catalog before you plotted.", "accent"],
	["route_only", "Known only from routes", "Other routes named it. Nobody had reported from there.", "info"],
	["survey_incomplete", "Survey incomplete", "Somebody reported from there, but bodies or their number were missing.", "warn"],
	["count_matches", "Body count matches", "As many bodies were cataloged as a scan had counted.", "ok"],
];
const doubts: Readonly<Record<WaypointDoubt, string>> = {
	not_checked: "The catalog was not checked for it.",
	catalog_incomplete: "No verified catalog check covers the time you plotted.",
	may_have_come_from_plot: "It could have arrived later, perhaps only because of this route.",
	reported_since_plot: "A new report came in between the plot and the check.",
	undated_facts: "The catalog has facts about it that say no time.",
};
const doubtText = (reason: string | null) => doubts[reason as WaypointDoubt] ?? "Nothing proves what the catalog had.";

/** The start is a system, and no jump. */
const jumpsOf = ({ waypoint_count }: PlottedRoute) => waypoint_count === null ? null : Math.max(0, Number(waypoint_count) - 1);
const endpoints = (route: PlottedRoute) => route.first_system && route.last_system ? `${route.first_system.star_system} to ${route.last_system.star_system}` : "A route";
const title = (route: PlottedRoute, now: number) => [
	endpoints(route),
	jumpsOf(route) !== null && plural(jumpsOf(route)!, "jump"), route.plotted_at && relativeTime(milliseconds(route.plotted_at)!, now),
].filter(Boolean).join(", ");

export function Routes() {
	const read = useRead("routes"), navigate = useNavigate(), now = useNow();
	const { route, compare } = usePageLocation().search as { route?: unknown; compare?: unknown };
	const choose = (change: { route?: string; compare?: string }) => void navigate({ to: ".", search: ((search: object) => ({ ...search, ...change })) as never, resetScroll: false });
	return <Loaded read={read} lines={8}>{({ routes, coverage }) => {
		// The journal alone says that there was a plot, and not where it went.
		const captured = routes.filter((route): route is PlottedRoute & { route_id: string } => route.route_id !== null), latest = routes[0];
		const chosen = captured.find(({ route_id }) => route_id === route) ?? captured[0];
		if (!chosen) return <><Trust of={{ "your routes": read }} dated /><Empty title="No route yet" icon="route">{latest ? "The game said that you plotted one, but its waypoints did not arrive." : "Plot one in the galaxy map, and it shows up here."}</Empty></>;
		const other = captured.find(({ route_id }) => route_id === compare && route_id !== chosen.route_id);
		return <>
			<div className={`${styles.controls} ${styles.routeChoices}`}>
				<Field label="Route"><select value={chosen.route_id} onChange={({ target }) => choose({ route: target.value === captured[0].route_id ? undefined : target.value, compare: target.value === other?.route_id ? undefined : other?.route_id })}>
					{captured.map(route => <option key={route.route_id} value={route.route_id}>{title(route, now)}</option>)}
				</select></Field>
				{captured.length > 1 && <Field label="Compare with"><select value={other?.route_id ?? ""} onChange={({ target }) => choose({ compare: target.value || undefined })}>
					<option value="">Nothing</option>
					{captured.filter(route => route !== chosen).map(route => <option key={route.route_id} value={route.route_id}>{title(route, now)}</option>)}
				</select></Field>}
			</div>
			{latest.route_id === null && <Notice>You plotted another route after these, but its waypoints did not arrive.</Notice>}
			{(coverage.history_truncated || coverage.transport_gap) && <p className={styles.trust}>Some of your earlier plots may be missing here.</p>}
			<Check key={`${chosen.route_id} ${other?.route_id}`} id={chosen.route_id} other={other?.route_id} routes={read} />
		</>;
	}}</Loaded>;
}

function Check({ id, other, routes }: { id: string; other?: string; routes: ReturnType<typeof useRead<"routes">> }) {
	const [offset, setOffset] = useState(0);
	const at = (offset: number) => `&route_id=${encodeURIComponent(id)}${other ? `&compare_to=${encodeURIComponent(other)}` : ""}${offset ? `&offset=${offset}` : ""}`;
	// The totals are those of the whole route on every page, and stay while another page loads.
	const first = useRead("routeCheck", at(0)), read = useRead("routeCheck", at(offset));
	return <>
		<Trust of={{ "your routes": routes, "the check of this route": first, ...offset > 0 && { "these waypoints": read } }} dated />
		<Loaded read={first} lines={8}>{check => check.route && check.baseline && check.summary ? <>
			<Summary check={{ route: check.route, baseline: check.baseline, summary: check.summary }} compared={check.compared_with} caveat={check.caveat} />
			<Loaded read={read} lines={8}>{({ page, compared_with }) => page && <Waypoints page={page} compared={compared_with !== null} go={setOffset} />}</Loaded>
		</> : <p className={styles.quiet}>Not available right now.</p>}</Loaded>
	</>;
}

const units = (value: RouteCount) => `${plural(value.jumps, "jump")}, ${plural(value.systems, "system")}`;

function Baseline({ baseline, about }: { baseline: RouteBaseline; about: string }) {
	const { status, first_checked_at: checked, catalog } = baseline;
	if (status === "pending") return <Notice>The catalog is still to be checked for {about}. Until then, nothing here counts as missing.</Notice>;
	if (status === "not_configured") return <Notice>This server has no galaxy catalog, so nobody can say what {about} had that is new.</Notice>;
	if (status === "unreadable") return <Notice tone="warn">What the catalog had before {about} could not be read. Nothing here counts as missing.</Notice>;
	if (status === "not_retained") return <Notice>What the catalog had before {about} is no longer kept. The catalog of today cannot say it.</Notice>;
	return <>
		{status === "partial" && <Notice tone="warn">The catalog was checked for only some systems of {about}. The others are uncertain.</Notice>}
		<p className={styles.trust}>The public catalog was checked for {about} <Ago time={checked} />.{catalog?.dump_loaded_at ? <> The full catalog import was verified <Ago time={catalog.dump_loaded_at} />.</> : <> The full import could not be verified at that check. Missing entries from it stay uncertain.</>}
			{catalog?.last_merged_at && <> The latest reports were added <Ago time={catalog.last_merged_at} />.</>}</p>
	</>;
}

type Kind = (typeof kinds)[number];
function Summary({ check: { route, baseline, summary }, compared, caveat }: { check: CheckedRoute; compared: RouteCheck["compared_with"]; caveat: string }) {
	const columns = useMemo((): Column<Kind>[] => [
		{ id: "kind", label: "Before the plot", wrap: true, name: ([, label]) => label, cell: ([, label, meaning, tone]) => <span className={styles.named}><span><Badge tone={tone}>{label}</Badge></span><small className={styles.quiet}>{meaning}</small></span> },
		{ id: "jumps", label: "Jumps", end: true, cell: ([id]) => count(summary.classes[id].jumps) },
		{ id: "systems", label: "Different systems", end: true, cell: ([id]) => count(summary.classes[id].systems) },
		...compared ? [
			{ id: "otherJumps", label: "Other route: jumps", end: true, cell: ([id]: Kind) => count(compared.summary.classes[id].jumps) },
			{ id: "otherSystems", label: "Other route: systems", end: true, cell: ([id]: Kind) => count(compared.summary.classes[id].systems) },
		] : [],
	], [summary, compared]);
	return <Panel title="What the catalog had" note={<>{route.plotted_at && <>Plotted <Ago time={route.plotted_at} />{route.ended_at && <>, {route.end_reason === "cleared" ? "cleared" : "replaced"} <Ago time={route.ended_at} /></>}. </>}The start counts as a system, but not as a jump.</>}>
		<div className={styles.stack}>
			<Baseline baseline={baseline} about={endpoints(route)} />
			{compared && <Baseline baseline={compared.baseline} about={endpoints(compared.route)} />}
			<Facts facts={[["Whole route", units(summary)], ...compared ? [["Other route", units(compared.summary)], ["On both routes", plural(compared.shared_systems, "system")]] as const : []].map(([label, value]) => [label, value])} min="14rem" />
			<Table label="What the catalog had" columns={columns} rows={kinds} rowKey={([id]) => id} />
			<Uncertain summary={summary} about={compared ? "Uncertain on this route" : "Uncertain"} />
			{compared && <Uncertain summary={compared.summary} about="Uncertain on the other route" />}
			{Number(summary.absent_at_earlier_check.systems) > 0 && <p>{units(summary.absent_at_earlier_check)}: missing when an earlier route was checked, though not proved missing before this one.</p>}
			<p className={styles.trust}>{caveat}</p>
		</div>
	</Panel>;
}

function Uncertain({ summary, about }: { summary: CheckedRoute["summary"]; about: string }) {
	if (!Number(summary.classes.uncertain.systems)) return null;
	return <div>
		<h3>{about}: {units(summary.classes.uncertain)}</h3>
		<ul className={styles.tally}>{Object.entries(summary.uncertain_because).map(([reason, value], _, reasons) => <li key={reason}><span>{doubtText(reason)}</span>{reasons.length > 1 && <b>{units(value)}</b>}</li>)}</ul>
	</div>;
}

const bodies = ({ catalog }: RouteWaypoint) => !catalog || catalog.route_only ? null
	: catalog.reported_total === null ? `${count(catalog.cataloged)} of an unknown number` : `${count(catalog.cataloged)} of ${count(catalog.reported_total)}`;
const waypointColumns: readonly Column<RouteWaypoint>[] = [
	{ id: "system", label: "System", name: row => row.star_system, cell: row => <span className={styles.named}><span><SystemLink name={row.star_system} address={row.system_address} /></span><small className={styles.quiet}>{row.is_start ? "Start" : `Jump ${count(row.index)}`}, class {row.star_class}</small></span> },
	{ id: "class", label: "Before the plot", wrap: true, cell: row => {
		const kind = kinds.find(([id]) => id === row.class);
		return <span className={styles.named}><span>{kind ? <Badge tone={kind[3]}>{kind[1]}</Badge> : <Badge>Uncertain</Badge>}</span>
			{!kind && <small className={styles.quiet}>{doubtText(row.uncertain_because)}</small>}
			{row.absent_at_earlier_check && <small className={styles.quiet}>Missing when an earlier route was checked, <Ago time={row.absent_at_earlier_check} />.</small>}</span>;
	} },
	{ id: "bodies", label: "Bodies cataloged", cell: row => bodies(row) ?? <span className={styles.quiet}>None known</span> },
	{ id: "reported", label: "Last report", cell: row => row.catalog?.last_reported_at ? <Ago time={row.catalog.last_reported_at} /> : <span className={styles.quiet}>None known</span> },
];
const both: Column<RouteWaypoint> = { id: "both", label: "Other route", cell: row => row.on_other_route ? "Also there" : <span className={styles.quiet}>Not there</span> };
const comparedColumns = [...waypointColumns, both];

function Waypoints({ page: { rows, offset, total, next_offset: next }, compared, go }: { page: NonNullable<RouteCheck["page"]>; compared: boolean; go: (offset: number) => void }) {
	const start = Number(offset), end = start + rows.length;
	return <Panel title="Waypoints" note="In the order of the route, with what the catalog had when it was checked.">
		<Table label="Waypoints" columns={compared ? comparedColumns : waypointColumns} rows={rows} rowKey={row => String(row.index)} />
		{(start > 0 || next !== null) && <div className={styles.rest}>
			<p role="status">Waypoints {count(start + 1)} to {count(end)} of {count(total)}.</p>
			<span className={styles.tags}>{start > 0 && <Button onClick={() => go(Math.max(0, start - 64))}>Earlier</Button>}{next !== null && <Button onClick={() => go(Number(next))}>Later</Button>}</span>
		</div>}
	</Panel>;
}

import { useMemo, useState } from "react";
import { usePageLocation } from "../page-location";
import { Ago, Badge, Choices, Empty, ErrorNotice, Icon, Loading, Panel, Table, useChoice, type Column } from "../ui";
import { LineChart, seriesStyle, toggled } from "../ui/chart";
import { milliseconds, useNow } from "../ui/time";
import { words } from "../words";
import { explain, useHistory, type Conflict, type SystemRecord } from "./api";
import { WithStance } from "../stances/button";
import styles from "./influence.module.css";
import { influenceOf, spans, type FactionRow } from "./influence-data";
import { stateTone } from "./names";

const percent = (value: number) => `${value.toFixed(1)}%`;

function States({ faction }: { faction: FactionRow }) {
	const active = faction.active_states ?? (faction.state && faction.state !== "none" ? [faction.state] : []);
	const others = [...(faction.pending_states ?? []).map(state => [state, "soon"] as const), ...(faction.recovering_states ?? []).map(state => [state, "ending"] as const)];
	if (!active.length && !others.length) return <span className={styles.quiet}>{faction.state == null && !faction.active_states ? "Unknown" : "None"}</span>;
	return <span className={styles.states}>
		{active.map(state => <Badge key={state} tone={stateTone(state)}>{words(state)}</Badge>)}
		{others.map(([state, when]) => <Badge key={`${state} ${when}`}>{words(state)}, {when}</Badge>)}
	</span>;
}

/** How influence moved, the list of factions that is also the chart's legend, and who fights whom. */
export function InfluencePanel({ record }: { record: SystemRecord }) {
	const now = useNow();
	const { days: asked } = usePageLocation().search as { days?: unknown };
	// A year has the shorter spans too. Only "all" can need more.
	const history = useHistory(record.address, asked === "all" ? 3650 : 365);
	const told = milliseconds(history.data?.influence_since);
	// It outlasts an answer that failed, so that the other time spans stay within reach.
	const [first, setFirst] = useState(told);
	if (told !== undefined && told !== first) setFirst(told);
	const choices = useMemo(() => spans(first, now), [first, now]);
	// The longest span up to a year.
	const initial = choices.findLast(({ id }) => id === 365)?.id ?? "all";
	const chosen = useChoice(choices, "days", initial);
	const days = chosen === "all" ? undefined : Number(chosen);
	const [hidden, setHidden] = useState<ReadonlySet<string>>(new Set());
	const [active, setActive] = useState<string>();
	const factions = record.factions ?? [];
	const { rows, series, since, until, from } = useMemo(() => influenceOf(record.factions ?? [], history.data, now, days), [record.factions, history.data, now, days]);
	const drawn = useMemo(() => new Set(since === undefined ? [] : series.map(({ id }) => id)), [series, since]);
	const columns = useMemo((): Column<FactionRow>[] => [
		{ id: "name", label: "Faction", value: row => row.name, cell: row => <span className={styles.name}>
			{drawn.has(row.name) && <button type="button" className={styles.swatch} style={seriesStyle(row)} data-dashed={row.color > 8 || undefined} aria-pressed={!hidden.has(row.name)} aria-label={`Show the line of ${row.name}`} onClick={() => setHidden(before => toggled(before, row.name))}><i /></button>}
			<span><strong><WithStance kind="faction" name={row.name} /></strong>{row.name === record.controlling_faction && <Badge tone="accent" icon="crown">In charge</Badge>}
				<small>{row.left !== undefined ? <>Left <Ago time={new Date(row.left)} /></> : [row.government, row.allegiance].filter(Boolean).map(name => words(name!)).join(", ") || "Government unknown"}</small></span>
		</span> },
		{ id: "states", label: "State", cell: row => row.left === undefined ? <States faction={row} /> : <span className={styles.quiet}>Gone</span> },
		{ id: "change", label: "Change", end: true, descending: true, value: row => row.change, cell: row => row.start === "new" ? <span className={styles.quiet}>New here</span> : row.change === undefined ? undefined
			: <span className={styles.change}>{Math.abs(row.change) < .05 ? <span className={styles.quiet}>No change</span>
				: <span className={row.change > 0 ? styles.up : styles.down}><Icon name={row.change > 0 ? "trending-up" : "trending-down"} /> {row.change > 0 ? "+" : "−"}{Math.abs(row.change).toFixed(1)}</span>}
				{row.start && <small>{row.start === "seen" ? "since first seen" : "since it came back"}</small>}</span> },
		{ id: "influence", label: "Influence", end: true, descending: true, value: row => row.left === undefined ? row.influence_percent : 0,
			cell: row => row.left !== undefined ? <span className={styles.quiet}>0%</span> : row.influence_percent == null ? undefined
				: <span className={styles.share} style={seriesStyle(row)}><span aria-hidden="true"><i style={{ width: `${Math.min(100, row.influence_percent)}%` }} /></span><b>{percent(row.influence_percent)}</b></span> },
	], [hidden, drawn, record.controlling_faction]);
	if (!factions.length && !rows.length) return <Panel title="Minor factions"><Empty title={record.population === 0 ? "Nobody lives here" : "No factions reported"} icon="flag">
		{record.population === 0 ? "Systems without people have no factions." : "They appear here as soon as somebody jumps into the system."}</Empty></Panel>;
	return <Panel title="Minor faction influence" className={styles.panel} actions={choices.length > 1 && <Choices choices={choices} label="Time to show" name="days" initial={initial} />}
		note={series.length > 0 && since !== undefined && <>A line holds the last reported value, also through times without reports. It has dots where no report is known. Change is in percentage points over the time shown.</>}>
		{series.length > 0 && since !== undefined ? <LineChart label={`Influence of the factions in ${record.name}`} series={series} format={percent} height={420} steps zero named
			from={from} until={until} hidden={hidden} emphasis={active} />
			: history.isPending ? <Loading label="Loading the influence history" lines={7} />
				: history.error ? null : <p className={styles.note}>No change of influence is stored for this system yet, so there is no line to draw. The table has what was reported last.</p>}
		{history.error && <ErrorNotice retry={() => void history.refetch()}>The influence history could not be {history.data ? "refreshed" : "loaded"}. {explain(history.error)}{" "}
			{history.data ? "The chart shows what was loaded before." : "The table still has today's influence."}</ErrorNotice>}
		<Table label="Minor factions" columns={columns} rows={rows} rowKey={row => row.name} sort={["influence", true]} onActive={row => setActive(row && !hidden.has(row.name) ? row.name : undefined)} />
		<p className={styles.note}>
			{until !== undefined ? <>Factions last reported <Ago time={new Date(until)} />{series.length > 0 && now - until > 86_400_000 && ", and the lines after that assume that nothing changed"}. </> : <>Factions last reported <Ago time={record.factions_at} unknown="at an unknown time" />. </>}
		</p>
	</Panel>;
}

const kinds: Record<string, string> = { war: "War", civil_war: "Civil war", election: "Election" };
/** Days won, as marks. Four days win. */
const Days = ({ won }: { won: number }) => <span className={styles.days} aria-hidden="true">{[0, 1, 2, 3].map(day => <i key={day} data-won={day < won || undefined} />)}</span>;

export function Conflicts({ conflicts, controlling }: { conflicts: readonly Conflict[]; controlling?: string | null }) {
	return <Panel title="Conflicts"><ul className={styles.conflicts}>{conflicts.map(({ kind, status, first, second }) => <li key={`${first.faction} ${second.faction}`}>
		<header><Icon name={kind === "election" ? "scroll-text" : "swords"} /><strong>{kinds[kind ?? ""] ?? "Conflict"}</strong>
			<Badge tone={status === "active" ? kind === "election" ? "info" : "danger" : "quiet"}>{status === "active" ? "Now" : status === "pending" ? "Starts soon" : status === "concluded" ? "Over" : "Status unknown"}</Badge></header>
		{[first, second].map(side => <div key={side.faction}>
			<span><strong><WithStance kind="faction" name={side.faction} /></strong>{side.faction === controlling && <Badge tone="accent" icon="crown">In charge</Badge>}<small>{side.stake ? `Would lose ${side.stake}` : "Nothing at stake"}</small></span>
			{side.days_won != null && <><Days won={side.days_won} /><b>{side.days_won}<span className="visually-hidden"> days won</span></b></>}
		</div>)}
	</li>)}</ul></Panel>;
}

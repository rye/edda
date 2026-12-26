import { Link } from "@tanstack/react-router";
import { useContext, useEffect, useMemo, useState } from "react";
import { sessionContext } from "../access";
import { latency, latencyFields, phaseFamily, seriesNames, tableFields, windows } from "../chart-data";
import { time, useFeed, type Phase, type TimingFeed, type TimingPoint } from "../feeds";
import { seriesClass, TimingChart, type TimingSeries } from "../timing-chart";
import { Button, Field, Panel } from "../ui";
import { FeedNotice, Updated } from "./freshness";
import reports from "./report.module.css";

const noPoints: TimingPoint[] = [];
const preferredPhases = ["apply", "commit", "checkpoint"];
// Stored keys keep their earlier names so saved choices survive.
const layoutKey = "edda-backfill-latency-layout";
const seriesKey = "edda-ingest-latency-series";
const earlierSeriesKey = "edda-backfill-latency-series";
type LatencyLayout = "combined" | "family";

function savedLayout(): LatencyLayout {
	try {
		return window.localStorage.getItem(layoutKey) === "family" ? "family" : "combined";
	} catch {
		return "combined";
	}
}

type LatencyField = typeof latencyFields[number];
const byName = (a: string, b: string) => a.localeCompare(b);

function phasePoints(phase: Phase) {
	return phase.trend.length ? phase.trend : phase.latest ? [phase.latest] : noPoints;
}

// Fixed categorical slots (dataviz rule: by entity, never by rank or visible order).
// The eight most-used write-timing phases (edd-galaxy `Phase`) own one hue each;
// the defaults take slots 0-2, which stay distinct for every pair of hues.
const phaseSlots: Record<string, number> = {
	apply: 0, commit: 1, checkpoint: 2, decode: 3,
	entity_upsert: 4, evidence_insert: 5, entity_lock: 6, evidence_refs: 7,
};
// Remaining known phases reuse a slot plus point markers, chosen so a marked phase
// shares its hue with a phase from a different stage of the write path.
const markedSlots: Record<string, number> = {
	evidence_prune: 5, record_chunk: 0, record_location: 1, record_maintenance: 2,
};

export function phaseTone(name: string, sourceKind: string) {
	let slot = phaseSlots[name];
	let marked = false;
	if (slot === undefined) {
		marked = true;
		slot = markedSlots[name];
		if (slot === undefined) {
			// Unknown phases hash the name alone, so new phases and toggles never repaint others.
			let hash = 0;
			for (const character of name) hash = Math.imul(hash, 31) + character.codePointAt(0)!;
			slot = (hash >>> 0) % 8;
		}
	}
	// EDDN series reuse their phase hue at reduced opacity; the legend and readout name the source.
	return `hue-${slot}${marked ? " marked" : ""}${sourceKind === "import" ? "" : " source-eddn"}`;
}

export function timingPhases(phases: Phase[]) {
	const counts = new Map<string, number>();
	for (const { phase } of phases) counts.set(phase, (counts.get(phase) ?? 0) + 1);
	return [...phases].sort((a, b) => byName(a.phase, b.phase) || byName(a.source_kind, b.source_kind)).map(phase => ({
		...phase,
		id: JSON.stringify([phase.source_kind, phase.phase]),
		label: phase.source_kind === "import" && counts.get(phase.phase) === 1 ? phase.phase : `${phase.source_kind} · ${phase.phase}`,
		tone: phaseTone(phase.phase, phase.source_kind),
		family: phaseFamily(phase.phase),
		points: phasePoints(phase),
	}));
}

type TimingPhase = ReturnType<typeof timingPhases>[number];
const seriesId = (phase: TimingPhase, field: LatencyField) => `${phase.id}:${field}`;

export function defaultSeries(phases: TimingPhase[]) {
	const names = [...new Set(phases.map(phase => phase.phase))];
	const defaults = names.filter(name => preferredPhases.includes(name));
	const chosen = defaults.length ? defaults : names.slice(0, 3);
	const eddn = phases.find(phase => phase.source_kind === "eddn" && !chosen.includes(phase.phase));
	const includeEddn = !phases.some(phase => phase.source_kind === "eddn" && chosen.includes(phase.phase));
	return new Set(phases.filter(phase => chosen.includes(phase.phase) || (includeEddn && phase === eddn))
		.flatMap(phase => [seriesId(phase, "p99_micros"), seriesId(phase, "max_micros")]));
}

function savedSeries() {
	try {
		const stored: unknown = JSON.parse(window.localStorage.getItem(seriesKey)
			?? window.localStorage.getItem(earlierSeriesKey) ?? "null");
		if (Array.isArray(stored) && stored.every(id => typeof id === "string")) return new Set<string>(stored);
	} catch {
		// Storage can be unavailable or contain an older format.
	}
}

function TimingTable({ phases }: { phases: TimingPhase[] }) {
	return <details>
		<summary>Show as a table</summary>
		<div className="table-frame" tabIndex={0} role="region" aria-label="Latency data table">
			<table>
				<thead><tr><th scope="col">Phase</th><th scope="col">Family</th><th scope="col">Window</th><th scope="col">Ended (UTC)</th>{tableFields.map(field =>
					<th key={field} scope="col">{seriesNames[field]}</th>)}</tr></thead>
				<tbody>{phases.flatMap(phase => [
					{ kind: "Latest", point: phase.latest },
					...[...phase.trend].reverse().map(point => ({ kind: "Trend", point })),
				].map(({ kind, point }) => <tr key={`${phase.id}-${kind}-${point?.window_end}`}>
					<th scope="row">{phase.label}</th><td>{phase.family}</td><td>{kind}</td><td>{time(point?.window_end)}</td>
					{tableFields.map(field => <td key={field}>{point?.[field] == null ? "Unavailable" : latency(Number(point[field]))}</td>)}
				</tr>))}</tbody>
			</table>
		</div>
	</details>;
}

function TimingLegend({ phases, selected, update, defaults }: {
	phases: TimingPhase[]; selected: Set<string>; update: (next: Set<string>) => void; defaults: Set<string>;
}) {
	function toggle(ids: string[]) {
		const next = new Set(selected);
		const all = ids.every(id => selected.has(id));
		for (const id of ids) {
			if (all) next.delete(id);
			else next.add(id);
		}
		update(next);
	}

	function groupButton(label: string, text: string, ids: string[]) {
		const count = ids.filter(id => selected.has(id)).length;
		return <button type="button" aria-label={label} disabled={!ids.length}
			aria-pressed={count > 0 && (count === ids.length || "mixed")} onClick={() => toggle(ids)}>{text}</button>;
	}

	return <section className="legend" aria-label="Latency series">
		<div className="legend-heading">
			<h3>What the chart shows</h3>
			<Button look="quiet" disabled={!phases.length} onClick={() => update(defaults)}>Reset to defaults</Button>
		</div>
		<div className="legend-frame" role="region" aria-label="Series toggles" tabIndex={0}>
			<table>
				<thead><tr><th scope="col">Phase</th>{latencyFields.map(field => <th key={field} scope="col">
					{groupButton(`All ${seriesNames[field]} series`, seriesNames[field], phases.map(phase => seriesId(phase, field)))}
				</th>)}</tr></thead>
				<tbody>{phases.map(phase => <tr key={phase.id}>
					<th scope="row">{groupButton(`All ${phase.label} series`, phase.label, latencyFields.map(field => seriesId(phase, field)))}</th>
					{latencyFields.map(field => {
						const id = seriesId(phase, field);
						return <td key={field}><button type="button" className={seriesClass(phase.tone, field)}
							aria-label={`${phase.label} ${seriesNames[field]}`} aria-pressed={selected.has(id)} onClick={() => toggle([id])}>
							<svg viewBox="0 0 24 8" aria-hidden="true"><path d="M 1 4 H 23" /></svg>
						</button></td>;
					})}
				</tr>)}</tbody>
			</table>
		</div>
	</section>;
}

export function TimingSection() {
	const timing = useFeed<TimingFeed>("write-timing", useContext(sessionContext));
	return <WriteTiming data={timing.data} status={timing.status} />;
}

/** Points other sections at the one write timing chart. */
export const TimingLink = () => <p className={reports.quiet}>How long each step of a write takes is under <Link to="/backend/$section" params={{ section: "timing" }}>Write speed</Link>.</p>;

export function WriteTiming({ data, status }: { data?: TimingFeed; status?: string }) {
	const phases = useMemo(() => timingPhases(data?.phases ?? []), [data?.phases]);
	const defaults = useMemo(() => defaultSeries(phases), [phases]);
	const [selection, setSelection] = useState(savedSeries);
	const [layout, setLayout] = useState(savedLayout);
	const families = useMemo(() => [...new Set(phases.map(phase => phase.family))].sort(byName), [phases]);
	function updateLayout(next: LatencyLayout) {
		setLayout(next);
		try {
			window.localStorage.setItem(layoutKey, next);
		} catch {
			// The current view keeps its layout when storage is blocked.
		}
	}
	const [logarithmic, setLogarithmic] = useState(true);
	// Capture defaults from the first populated feed. Polls only update the chart data.
	useEffect(() => {
		if (defaults.size) setSelection(previous => previous ?? defaults);
	}, [defaults]);
	const selected = selection ?? defaults;
	function update(next: Set<string>) {
		setSelection(next);
		try {
			window.localStorage.setItem(seriesKey, JSON.stringify([...next]));
		} catch {
			// The current view still keeps its selection when storage is blocked.
		}
	}
	const times = useMemo(() => windows(phases.flatMap(phase => phase.points)), [phases]);
	const visible = useMemo(() => {
		const latency: TimingSeries[] = [];
		const throughput: TimingSeries[] = [];
		for (const phase of phases) {
			const fields = latencyFields.filter(field => selected.has(seriesId(phase, field)));
			if (!fields.length) continue;
			const { label, points, tone } = phase;
			throughput.push({ id: phase.id, label, points, tone, field: "rows_per_second" });
			for (const field of fields) latency.push({
				id: seriesId(phase, field), label: `${label} ${seriesNames[field]}`, points, tone, field, family: phase.family,
			});
		}
		return { latency, throughput };
	}, [phases, selected]);

	return <Panel title="Time per write" note={<Updated data={data} />}>
		<div className={reports.stack}>
			<FeedNotice data={data} status={status} subject="The write timing report" />
			<div className={reports.filters} data-timing-options>
				<Field label="Layout"><select value={layout} onChange={event => updateLayout(event.target.value === "family" ? "family" : "combined")}>
					<option value="combined">Everything in one chart</option><option value="family">A chart for each group</option>
				</select></Field>
				<Field label="Scale"><select value={logarithmic ? "log" : "linear"} onChange={event => setLogarithmic(event.target.value === "log")}>
					<option value="log">Logarithmic</option><option value="linear">Linear</option>
				</select></Field>
			</div>
			<TimingChart title="Write latency" series={visible.latency} times={times} metric="latency" logarithmic={logarithmic}
				hasPhases={phases.length > 0} families={layout === "family" ? families : undefined} />
			<TimingLegend phases={phases} selected={selected} update={update} defaults={defaults} />
			<p className={reports.quiet}>p50, p90 and p99 are the times that 50%, 90% and 99% of the writes stayed under. They are the upper end of a range, so the true time can be down to half of it.</p>
			<TimingTable phases={phases} />
			<details>
				<summary>Rows per second</summary>
				<TimingChart title="Rows per second" series={visible.throughput} times={times} metric="throughput" hasPhases={phases.length > 0} />
			</details>
		</div>
	</Panel>;
}

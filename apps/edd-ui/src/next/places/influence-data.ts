// The stored changes of influence, as lines to draw and rows to read.
import { milliseconds } from "../ui/time";
import type { Option } from "../ui";
import type { Series } from "../ui/chart";
import type { Faction, History } from "./api";

export interface FactionRow extends Faction {
	/** Its place among the lines, from 1, by today's influence. Factions that left come last. */
	color: number;
	/** Percentage points since the start of the window, or since the moment that `start` names. */
	change?: number;
	/** Set if there is no value from the start of the window: it is new here, was first seen later, or came back later. */
	start?: "new" | "seen" | "back";
	/** When it left the system. */
	left?: number;
}
export interface Influence {
	rows: FactionRow[];
	series: Series[];
	/** The first moment with a stored value. Undefined if no change was ever stored. */
	since?: number;
	/** The last report about the factions. */
	until?: number;
	from: number;
}

/** What a chart says for the time after a faction left. */
export const away = "Not here";
const day = 86_400_000;
const round = (value: number) => Math.round(value * 100) / 100;

/** Time spans that have something to show. "all" is there as soon as it is not one of the others. */
export function spans(since: number | undefined, now: number): Option<Span>[] {
	if (since === undefined) return [];
	const stored = (now - since) / day;
	return [...([[30, "30 days"], [90, "90 days"], [365, "1 year"]] as const).filter(([days]) => days < stored).map(([id, label]) => ({ id, label })), { id: "all", label: "All" }];
}
export type Span = number | "all";

/**
 * Only changes are stored, and each value holds until the next one. The first change of a faction also stores
 * the value before it, at the time of the report that had it. That can be years earlier. So:
 * - A line starts at the first stored value of its faction. Nothing is drawn before that.
 * - From there to the next report that anybody knows of, the value is only assumed, which the chart draws with dots.
 * - A faction without any change has had the same influence since the first change stored for the system.
 * - Influence 0 means that the faction left. Its line ends there, and goes on if it comes back.
 * - After the last report the value is only assumed as well.
 */
export function influenceOf(factions: readonly Faction[], history: History | null | undefined, now: number, days?: number): Influence {
	const present = new Map(factions.map(({ name, influence_percent }) => [name, influence_percent]));
	const changes = new Map((history?.influence ?? []).map(({ faction, changes }) => [faction, changes.flatMap(({ at, influence_percent }, index) => {
		const time = milliseconds(at);
		// One that is there without any influence did not leave.
		const zero = index === changes.length - 1 && present.get(faction) === 0;
		return time === undefined ? [] : [[time, influence_percent === 0 && !zero ? away : influence_percent] as const];
	})]));
	const since = milliseconds(history?.influence_since);
	const from = Math.max(since ?? -Infinity, now - (days ?? 3650) * day);
	const reports = [...[...changes.values()].flat().map(([time]) => time), ...[milliseconds(history?.factions_at)].filter(time => time !== undefined)].filter(time => time <= now).sort((a, b) => a - b);
	const until = reports.at(-1);

	// Others with changes have left. One that left before the window has nothing to show in it.
	const gone = [...changes].filter(([name, values]) => !present.has(name) && values.at(-1)?.[1] === away && values.at(-1)![0] >= from).map(([name, values]) => ({ name, left: values.at(-1)![0] }));
	const ranked: (Faction & { left?: number })[] = [...factions.toSorted((a, b) => (b.influence_percent ?? -1) - (a.influence_percent ?? -1)), ...gone.sort((a, b) => b.left - a.left)];

	type Value = readonly [time: number, value: number | typeof away];
	const values = (faction: Faction): readonly Value[] => changes.get(faction.name)
		?? (since !== undefined && faction.influence_percent != null ? [[since, faction.influence_percent]] : []);
	const at = (list: readonly Value[], time: number) => list.findLast(([start]) => start <= time)?.[1] ?? null;
	const times = [...new Set([from, ...reports, now])].filter(time => time >= from && time <= now).sort((a, b) => a - b);

	const rows: FactionRow[] = [], series: Series[] = [];
	ranked.forEach((faction, index) => {
		const list = values(faction), color = index + 1;
		const before = at(list, from), end = list.at(-1)?.[1];
		// The value before a first change is stored with it, so one alone is that of a faction that arrived.
		const start = changes.has(faction.name) && list.length === 1 && list[0][0] >= from ? "new" : before === null && list.length ? "seen" : before === away ? "back" : undefined;
		const first = typeof before === "number" ? before : list.find(([time, value]) => time > from && value !== away)?.[1];
		rows.push({ ...faction, color, start, change: typeof first !== "number" || end === undefined ? undefined : round((end === away ? 0 : end) - first) });
		if (!list.length) return;
		const next = reports.find(time => time > list[0][0]);
		series.push({ id: faction.name, label: faction.name, color, points: times.map(time => [time, at(list, time)]), assumed: next === undefined ? undefined : [list[0][0], next] });
	});
	return { rows, series, since, until, from };
}

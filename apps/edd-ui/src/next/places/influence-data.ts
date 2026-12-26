// The stored changes of influence, as lines to draw and rows to read.
import { milliseconds } from "../ui/time";
import type { Choice } from "../ui";
import type { Series } from "../ui/chart";
import type { Faction, History } from "./api";

export interface FactionRow extends Faction {
	/** Its place among the lines, from 1, by today's influence. Factions that left come last. */
	color: number;
	/** Percentage points since the start of the window. */
	change?: number;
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

const day = 86_400_000;
const round = (value: number) => Math.round(value * 100) / 100;

/** Time spans that have something to show. "all" is there as soon as it is not one of the others. */
export function spans(since: number | undefined, now: number): Choice<Span>[] {
	if (since === undefined) return [];
	const stored = (now - since) / day;
	return [...([[30, "30 days"], [90, "90 days"], [365, "1 year"]] as const).filter(([days]) => days < stored).map(([id, label]) => ({ id, label })), { id: "all", label: "All" }];
}
export type Span = number | "all";

/**
 * Only changes are stored, and each value holds until the next one. So:
 * - A line starts at the first stored value of its faction. Nothing is drawn before that.
 * - A faction without any change has had the same influence since the first change stored for the system.
 * - Influence 0 means that the faction left, and its line ends there.
 * - After the last report the value is only assumed, which the chart draws with dots.
 */
export function influenceOf(factions: readonly Faction[], history: History | null | undefined, now: number, days?: number): Influence {
	const changes = new Map((history?.influence ?? []).map(({ faction, changes }) => [faction, changes.flatMap(({ at, influence_percent }) => {
		const time = milliseconds(at);
		return time === undefined ? [] : [[time, influence_percent] as const];
	})]));
	const since = milliseconds(history?.influence_since);
	const from = Math.max(since ?? -Infinity, now - (days ?? 3650) * day);
	const latest = Math.max(...[...changes.values()].flat().map(([time]) => time), milliseconds(history?.factions_at) ?? -Infinity);
	const until = Number.isFinite(latest) ? Math.min(latest, now) : undefined;

	const present = new Set(factions.map(({ name }) => name));
	// Others with changes have left. One that left before the window has nothing to show in it.
	const gone = [...changes].filter(([name, values]) => !present.has(name) && values.at(-1)?.[1] === 0 && values.at(-1)![0] >= from).map(([name, values]) => ({ name, left: values.at(-1)![0] }));
	const ranked: (Faction & { left?: number })[] = [...factions.toSorted((a, b) => (b.influence_percent ?? -1) - (a.influence_percent ?? -1)), ...gone.sort((a, b) => b.left - a.left)];

	const values = (faction: Faction & { left?: number }) => changes.get(faction.name)
		?? (since !== undefined && faction.influence_percent != null ? [[since, faction.influence_percent] as const] : []);
	const at = (list: readonly (readonly [number, number])[], time: number) => list.findLast(([start]) => start <= time)?.[1] ?? null;
	const times = [...new Set([from, ...ranked.flatMap(faction => values(faction).map(([time]) => time)), until ?? now, now])].filter(time => time >= from && time <= now).sort((a, b) => a - b);

	const rows: FactionRow[] = [], series: Series[] = [];
	ranked.forEach((faction, index) => {
		const list = values(faction), color = index + 1;
		const start = list.length ? at(list, from) ?? list[0][1] : null, end = list.at(-1)?.[1];
		rows.push({ ...faction, color, change: start === null || end === undefined ? undefined : round(end - start) });
		if (list.length) series.push({ id: faction.name, label: faction.name, color, points: times.map(time => [time, faction.left !== undefined && time > faction.left ? null : at(list, time)]) });
	});
	return { rows, series, since, until, from };
}

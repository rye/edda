import { useRef, useState, type KeyboardEvent } from "react";
import { coverageAt, coverageOf, day, dayName, dayNames, earlier, generationsOf, headline, lastCutoff, lastDays, parse, timeName, tolerance, windowOf, type Coverage, type Day } from "../coverage-days";
import type { SpanshCoverage, SpanshDump } from "../feeds";
import { Icon, type IconName } from "../ui/icon";
import { relativeTime } from "../ui/time";
import { Verdict } from "../ui/verdict";
import styles from "./days.module.css";
import { effectsOf, importNames, isActive, tiers } from "./dumps";

const icons: Record<Day["state"], IconName> = { covered: "check", partial: "warning", missing: "x" };
const words: Record<Day["state"], string> = { covered: "Covered", partial: "Partly missing", missing: "Missing" };
const sources: Record<Day["by"][number], string> = { full: "the full import", month: "a 30-day import", week: "a 7-day import", day: "a 1-day import" };
const month = (end: number) => dayName(end).split(" ")[0];

/** What fills the missing days: the shortest dump that has them all, or the longest one. */
function remedy(days: readonly Day[], dumps: readonly SpanshDump[], coverage?: Coverage) {
	const missing = days.filter(({ missing }) => missing.length);
	if (!dumps.length) return "The days with a cross are in none of the imports.";
	const effects = effectsOf(dumps, coverage);
	const best = (["day", "week", "month"] as const).flatMap(tier => dumps.find(dump => dump.tier === tier) ?? [])
		.map(dump => ({ dump, filled: effects[dump.tier]?.refused ? [] : missing.filter(({ end }) => effects[dump.tier]?.brings?.some(day => day.end === end)) })).sort((a, b) => b.filled.length - a.filled.length)[0];
	if (!best?.filled.length) return "None of the dumps below fills these days. Status has the steps to repair the coverage.";
	const name = importNames[best.dump.tier];
	const [those, them] = best.filled.length === missing.length ? [missing.length === 1 ? "this day" : "these days", missing.length === 1 ? "it" : "them"]
		: [dayNames(best.filled.map(({ end }) => end)), "them"];
	return best.dump.state === "queued" ? `The ${name} waits in the queue and fills ${those}.` : isActive(best.dump) ? `The ${name} is running and fills ${those}.`
		: best.dump.latest?.imported ? `The ${name} should have filled ${those}. Status has more about it.`
		: !best.dump.can_request && dumps.some(dump => dump.can_request) ? `The ${name} would fill ${those}, but it cannot be requested here yet.`
		: `The ${name} below fills ${them === "it" ? "it" : best.filled.length === missing.length ? "them" : those}.`;
}

function explain({ end, state, missing, by, accepted }: Day) {
	const date = dayName(end);
	if (state === "covered") {
		const names = by.map(kind => sources[kind]);
		return `${date} is covered${names.length ? ` by ${names.length < 3 ? names.join(" and ") : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`}` : ""}.`;
	}
	const spans = missing.map(([from, until]) => `${timeName(Math.max(from, end - day))} to ${timeName(until)}`).join(", and ");
	return `${date} is ${state === "missing" ? "missing" : "partly missing"}. No import has ${spans}.${accepted ? " It was recorded as accepted, and is missing all the same." : ""}`;
}

/** What comes after the last box. */
function tail(end: number, now: number, spansh: SpanshCoverage, nextCheck?: string | null) {
	const ended = lastCutoff(now);
	const short = generationsOf(spansh).find(one => one.complete && Math.abs((parse(one.nominal_cutoff) ?? 0) - ended) <= tolerance);
	const until = short && windowOf(short)?.end;
	if (ended > end && until !== undefined) return `${dayName(ended)} is over. Its dump is imported, but the newest report in it is from ${timeName(until)}. The rest of the day is not covered yet.`;
	const next = nextCheck ? Date.parse(nextCheck) : NaN;
	const check = Number.isFinite(next) && next > now ? ` The worker looks for it ${relativeTime(next, now)}.` : "";
	return ended > end ? `${dayName(ended)} is over, and its dump is not imported yet.${check}`
		: `${dayName(end + day)} is still going on. Its dump comes out some hours after 22:00 UTC.${check}`;
}

/** The headline, a box for each of the last 30 days, and a sentence for everything before them. */
export function DaysPanel({ spansh, now, dumps = [], nextCheck, unknown, asOf }: {
	spansh?: SpanshCoverage; now?: number; dumps?: readonly SpanshDump[]; nextCheck?: string | null;
	/** Why nothing is known, when nothing is. */
	unknown: string;
	/** Set if the coverage is from a daily snapshot and not from the worker. */
	asOf?: string;
}) {
	const days = spansh && now !== undefined ? lastDays(spansh, now) : [];
	const coverage = now === undefined ? undefined : coverageAt(spansh, now);
	const [chosen, setChosen] = useState<number>();
	const [stop, setStop] = useState(days.length - 1);
	const row = useRef<HTMLDivElement>(null);
	if (!days.length || !coverage) {
		return <Verdict tone="quiet" title="Coverage is unknown" note={unknown} />;
	}
	const missing = days.filter(({ state }) => state !== "covered");
	const before = earlier(coverage, days[0].end - day), older = !missing.length && before.lost.length > 0;
	const active = days.find(({ end }) => end === chosen);
	const focusable = Math.min(Math.max(stop, 0), days.length - 1);
	// Thirty stops would be tedious, so the row has one, and the arrow keys move in it.
	function move(event: KeyboardEvent, index: number) {
		const columns = window.getComputedStyle(row.current!).gridTemplateColumns.split(" ").length || 1;
		const to = { ArrowRight: index + 1, ArrowLeft: index - 1, ArrowDown: index + columns, ArrowUp: index - columns, Home: 0, End: days.length - 1 }[event.key];
		if (to === undefined || !days[to]) return;
		event.preventDefault();
		(row.current!.children[to] as HTMLElement).focus();
	}
	return <Verdict tone={missing.length ? "danger" : older ? "warn" : "ok"} title={headline(days, before.lost).replace(/([A-Z][a-z]{2}) (\d)/g, "$1\u00a0$2")}
		note={missing.length ? remedy(days, dumps, coverageOf(spansh)) : older ? "The dumps below do not reach back to them. A newer full import on the server fills them." : coverage.full === undefined ? "Each of these days has been imported." : "Nothing is missing."}>
		<div className={styles.time}>
			<p className={styles.before} data-state={before.lost.length ? "missing" : before.state}><Icon name={before.lost.length ? "x" : before.state === "covered" ? "check" : "info"} size="1.25rem" />{before.text}</p>
			<div ref={row} className={styles.days} role="group" aria-label="The last 30 days, one box for each">
				{days.map((one, index) => <button key={one.end} type="button" data-state={one.state} tabIndex={index === focusable ? 0 : -1}
					aria-label={`${dayName(one.end)}: ${words[one.state].toLowerCase()}`} aria-describedby={chosen === one.end ? "coverage-day" : undefined}
					onPointerEnter={() => setChosen(one.end)} onClick={() => setChosen(one.end)} onKeyDown={event => move(event, index)}
					onFocus={() => { setChosen(one.end); setStop(index); }}>
					<small>{index === 0 || month(one.end) !== month(days[index - 1].end) ? month(one.end) : ""}</small>
					<strong>{dayName(one.end).split(" ")[1]}</strong>
					<Icon name={icons[one.state]} size="1.15rem" />
				</button>)}
			</div>
			<p id="coverage-day" className={styles.explain}>{active ? explain(active) : "Choose a day to see what covers it."}</p>
			<p className={styles.after}><Icon name="clock" size="1.25rem" />{tail(days.at(-1)!.end, now!, spansh!, nextCheck)}</p>
		</div>
		<p className={styles.note}>A day runs from 22:00 to 22:00 UTC, like the dumps.{asOf && ` This is from the snapshot of ${asOf}, because there is no current report from the import worker.`}</p>
	</Verdict>;
}

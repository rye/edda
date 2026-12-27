// What the commander observed at the stops, and what of it is known to be new in the public records.
import { Fragment } from "react";
import { number } from "../../feeds";
import { Ago, Badge, Button, CopyButton, type Tone } from "../../ui";
import type { Vec3 } from "../camera";
import {
	baselineText, beforePlotText, catalogText, observedText, placeOf, reasonText, stopWord, thingText, type Observed, type PublicChange, type TripProgress, type TripStop,
} from "./progress";
import { plural } from "./words";
import styles from "./panel.module.css";

const sentence = (text: string) => text && text[0].toUpperCase() + text.slice(1);
const listOf = (changes: readonly PublicChange[], outcome: PublicChange["outcome"]) => changes.filter(change => change.outcome === outcome).map(thingText).join(", ");

/** The rows of one outcome, or of all that are open with their reasons. */
function Unresolved({ changes }: { changes: readonly PublicChange[] }) {
	const reasons = [...Map.groupBy(changes.filter(({ outcome }) => outcome === "unresolved"), ({ reason }) => reason)];
	return <ul className={styles.reasons}>{reasons.map(([reason, rows]) => <li key={reason}>{sentence(rows.map(thingText).join(", "))}<small>{reason ? reasonText[reason] : "The reason is unknown."}</small></li>)}</ul>;
}

/** Everything of one place, for a stop or for what was not planned. */
function Changes({ changes }: { changes: readonly PublicChange[] }) {
	return <dl className={styles.changes}>{([["confirmed", "Public additions matching your journal"], ["not_published", "Not in the public records yet"], ["already_public", "Public before the trip"]] as const).map(([outcome, title]) => {
		const list = listOf(changes, outcome);
		return list && <Fragment key={outcome}><dt>{title}</dt><dd>{sentence(list)}</dd></Fragment>;
	})}{changes.some(({ outcome }) => outcome === "unresolved") && <><dt>Cannot be attributed</dt><dd><Unresolved changes={changes} /></dd></>}</dl>;
}

const tones: Record<string, Tone> = { done: "ok", honked: "info", visited: "info", "not tracked": "warn" };
const pressed = ["surveyed", "honked", "visited"];

export function Stop({ stop, title, fly, skip, busy }: { stop: TripStop; title: string; fly: (to: Vec3) => void; skip?: (skipped: boolean) => void; busy: boolean }) {
	const { name, status, comparison: { start, latest, before_plot }, changes } = stop;
	const word = stopWord(stop), seen = observedText(stop);
	return <li data-kind={stop.kind} data-word={word}>
		<div className={styles.name}><button type="button" onClick={() => fly(placeOf(stop))}>{title}: {name}</button><CopyButton text={name} /></div>
		<div className={styles.badges}><Badge tone={tones[word]}>{sentence(word)}</Badge>
			{stop.is_skipped && !stop.is_done && pressed.includes(status) && <Badge tone="info">{status === "honked" ? "Honked" : "Visited"}</Badge>}
			{stop.is_passed && <Badge>You went past it</Badge>}</div>
		{seen && <small>{seen}.</small>}
		{status === "plotted" && <small>Plotted <Ago time={stop.plotted_at} />. That is no visit.</small>}
		{status === "untracked" && <small>The plan has no address for it, so your journal cannot be matched.</small>}
		{stop.note && !stop.is_done && !stop.is_left_out && <small>Planned for: {stop.note}.</small>}
		{(start || changes.length > 0) && <details className={styles.stopMore}><summary>Public records</summary>
			<p className="readout">At the start: {catalogText(start)}{start && <> (<Ago time={start.checked_at} />)</>}. {latest && latest.checked_at !== start?.checked_at && <>At the last check: {catalogText(latest)} (<Ago time={latest.checked_at} />). </>}
				{before_plot && <>Before you plotted a route there: {beforePlotText(before_plot.class)}.</>}</p>
			{changes.length > 0 && <Changes changes={changes} />}
		</details>}
		{skip && !stop.is_done && !stop.is_left_out && <Button look="quiet" aria-disabled={busy || undefined} onClick={() => skip(!stop.is_skipped)}>{stop.is_skipped ? "Do not skip" : "Skip"}</Button>}
	</li>;
}

const rows: readonly (readonly [keyof Observed, string, always?: boolean])[] = [
	["systems_visited", "Systems visited", true], ["arrivals", "Arrivals", true], ["systems_honked", "Honked", true], ["systems_surveyed", "All bodies found", true],
	["bodies_found", "Stars and planets found", true], ["planets_mapped", "Planets mapped", true], ["rings_mapped", "Rings mapped"], ["belt_clusters", "Belt clusters"], ["unclassified", "Of unknown kind"],
];

export function Records({ trip }: { trip: TripProgress }) {
	const { on_plan, elsewhere } = trip;
	const said = (key: "game_undiscovered" | "game_unmapped") => on_plan.observed[key] + elsewhere.observed[key];
	const confirmed = listOf(on_plan.changes, "confirmed"), other = listOf(elsewhere.changes, "confirmed");
	const open = (changes: readonly PublicChange[]) => changes.some(({ outcome }) => outcome === "unresolved");
	const waiting = listOf(on_plan.changes, "not_published"), known = listOf(on_plan.changes, "already_public");
	return <>
		<p className="readout">{baselineText(trip)}{trip.baseline.last_checked_at && <> Last check <Ago time={trip.baseline.last_checked_at} />.</>}</p>
		<h3>What you observed</h3>
		<table className={styles.observed}><thead><tr><th scope="col"><span className="visually-hidden">What</span></th><th scope="col">At the stops</th><th scope="col">Elsewhere</th></tr></thead>
			<tbody>{rows.filter(([key, , always]) => always || on_plan.observed[key] || elsewhere.observed[key]).map(([key, label]) =>
				<tr key={key}><th scope="row">{label}</th><td>{number(on_plan.observed[key])}</td><td>{number(elsewhere.observed[key])}</td></tr>)}</tbody></table>
		<p className="readout">From your own journal. None of this is published here.</p>
		<h3>Confirmed public additions</h3>
		<p>{confirmed || other ? <><strong>{sentence(confirmed) || "None at the stops"}</strong>{other && <>. Elsewhere: <strong>{other}</strong></>}.</> : "None so far."}</p>
		{(confirmed || other) && <p className="readout">The report times match your journal. The catalog doesn’t identify who sent them.</p>}
		{waiting && <p><small>Not in the public records yet: {waiting}.</small></p>}
		{known && <p><small>Public before the trip: {known}.</small></p>}
		{open(on_plan.changes) && <><h3>Cannot be attributed</h3><Unresolved changes={on_plan.changes} /></>}
		{elsewhere.changes.length > 0 && <details className={styles.more}><summary>Public records away from the stops</summary><Changes changes={elsewhere.changes} /></details>}
		<h3>What the game said</h3>
		<p>{said("game_undiscovered") || said("game_unmapped") ? [
			said("game_undiscovered") && `${plural(said("game_undiscovered"), "body", "bodies")} marked undiscovered at scan time`, said("game_unmapped") && `${plural(said("game_unmapped"), "planet")} marked unmapped before mapping`,
		].filter(Boolean).join(", ") : "No scans marked undiscovered or unmapped"}. <small>These flags don’t guarantee first discovery or mapping credit.</small></p>
	</>;
}

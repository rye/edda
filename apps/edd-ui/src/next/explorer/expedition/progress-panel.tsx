// The "Expedition" panel: how far the commander is with a trip, what they observed, and what of it
// is known to be new in the public records. docs/EXPEDITION-PROGRESS.md
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Fragment, useEffect, useId, useMemo, useRef, useState } from "react";
import { number, type Credentials } from "../../feeds";
import { Ago, Badge, Button, CopyButton, Icon, type Tone } from "../../ui";
import type { Vec3 } from "../camera";
import { overview, type Route } from "./draw";
import {
	baselineText, beforePlotText, catalogText, changeTrip, isMissing, journalText, keepAnswer, nextStop, observedText, placeOf, progressText, reasonText, routeOf, stopWord, thingText, titlesOf,
	useExpeditions, type Observed, type PublicChange, type TripChange, type TripProgress, type TripStop, type TripSummary,
} from "./progress";
import { plural } from "./words";
import styles from "./panel.module.css";

type Fly = (to: Vec3, distance?: number) => void;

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

function Stop({ stop, title, fly, skip }: { stop: TripStop; title: string; fly: Fly; skip?: (skipped: boolean) => void }) {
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
		{stop.note && !stop.is_done && <small>Planned for: {stop.note}.</small>}
		{(start || changes.length > 0) && <details className={styles.stopMore}><summary>Public records</summary>
			<p className="readout">At the start: {catalogText(start)}{start && <> (<Ago time={start.checked_at} />)</>}. {latest && latest.checked_at !== start?.checked_at && <>At the last check: {catalogText(latest)} (<Ago time={latest.checked_at} />). </>}
				{before_plot && <>Before you plotted a route there: {beforePlotText(before_plot.class)}.</>}</p>
			{changes.length > 0 && <Changes changes={changes} />}
		</details>}
		{skip && !stop.is_done && <Button look="quiet" onClick={() => skip(!stop.is_skipped)}>{stop.is_skipped ? "Do not skip" : "Skip"}</Button>}
	</li>;
}

const rows: readonly (readonly [keyof Observed, string, always?: boolean])[] = [
	["systems_visited", "Systems visited", true], ["arrivals", "Arrivals", true], ["systems_honked", "Honked", true], ["systems_surveyed", "All bodies found", true],
	["bodies_found", "Stars and planets found", true], ["planets_mapped", "Planets mapped", true], ["rings_mapped", "Rings mapped"], ["belt_clusters", "Belt clusters"], ["unclassified", "Of unknown kind"],
];

function Summary({ trip }: { trip: TripProgress }) {
	const { on_plan, elsewhere } = trip;
	const said = (key: "game_undiscovered" | "game_unmapped") => on_plan.observed[key] + elsewhere.observed[key];
	const confirmed = listOf(on_plan.changes, "confirmed"), other = listOf(elsewhere.changes, "confirmed");
	const open = (changes: readonly PublicChange[]) => changes.some(({ outcome }) => outcome === "unresolved");
	const waiting = listOf(on_plan.changes, "not_published"), known = listOf(on_plan.changes, "already_public");
	return <>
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

function Earlier({ trips, chosen, choose }: { trips: readonly TripSummary[]; chosen?: string; choose: (trip: TripSummary) => void }) {
	const others = trips.filter(({ id }) => id !== chosen);
	return others.length > 0 && <details className={styles.more}>
		<summary>{plural(others.length, "other expedition")}</summary>
		<ul className={styles.stops}>{others.map(trip => <li key={trip.id}>
			<div className={styles.name}><button type="button" onClick={() => choose(trip)}>{trip.first_stop ?? "Unnamed"} to {trip.last_stop ?? "unnamed"}</button></div>
			<small>{plural(trip.stops, "stop")} · started <Ago time={trip.started_at} />{trip.is_active ? " · active" : <> · finished <Ago time={trip.ended_at} /></>}</small>
		</li>)}</ul>
	</details>;
}

/** Give it the revision of the credentials as its key: all that it holds belongs to one commander. */
export function ExpeditionProgress({ credentials, asked, selected, show, fly, close }: {
	credentials: Credentials;
	/** Somebody opened it. Otherwise it is there because a trip is active, and stays folded. */
	asked: boolean;
	/** The address of the system that is selected on the map. */
	selected?: string;
	/** Draws a trip on the map, or none. */
	show: (route?: Route) => void;
	fly: Fly;
	close: () => void;
}) {
	const client = useQueryClient();
	const [viewed, setViewed] = useState<string>();
	const { feed, error, refetch } = useExpeditions(credentials, viewed);
	const trip = feed?.selected ?? undefined, id = trip?.id;
	const headingId = useId(), contentId = useId(), heading = useRef<HTMLHeadingElement>(null);
	const [open, setOpen] = useState(asked), [alone, setAlone] = useState(false), [deleting, setDeleting] = useState(false);
	useEffect(() => { if (asked) heading.current?.focus(); }, [asked]);
	useEffect(() => setAlone(false), [selected]);
	useEffect(() => setDeleting(false), [id]);

	const route = useMemo(() => trip?.stops.length ? routeOf(trip) : undefined, [trip]);
	useEffect(() => show(route), [route, show]);
	useEffect(() => () => show(), [show]);

	const change = useMutation({
		mutationFn: (change: TripChange) => changeTrip(change, credentials),
		onSuccess: async (answer, { action }) => {
			await keepAnswer(client, credentials.revision, answer);
			// A finished one stays on the screen. The active one is what is shown without a choice.
			setViewed(answer.selected && !answer.selected.is_active ? answer.selected.id : undefined);
			if (action === "delete") heading.current?.focus();
		},
		onError: () => client.invalidateQueries({ queryKey: ["expeditions", credentials.revision] }),
	});
	const busy = change.isPending, may = credentials.canMaintain !== false;
	const showTrip = () => {
		if (window.matchMedia?.("(width < 52rem)").matches) {
			setOpen(false);
			setAlone(true);
		}
		const { center, distance } = overview(route!);
		fly(center, distance);
	};
	const titles = useMemo(() => titlesOf(trip?.stops ?? []), [trip]);
	const next = trip?.is_active ? nextStop(trip.stops) : undefined;
	const gone = error && !isMissing(error) ? "The expedition could not be read." : undefined;
	const status = trip ? `${trip.is_active ? "" : "Finished · "}${progressText(trip)}`
		: isMissing(error) ? "This server keeps no expeditions." : gone ?? (!feed ? "Loading…" : "No expedition is active.");
	const missing = trip && journalText(trip);
	return <section className={`panel ${styles.expedition}`} data-alone={alone || undefined} aria-labelledby={headingId} aria-busy={busy}>
		<div className="system-panel-header"><h2 id={headingId} ref={heading} tabIndex={-1}>Expedition</h2>
			<button type="button" aria-expanded={open} aria-controls={contentId} aria-label={open ? "Fold the expedition" : "Unfold the expedition"} onClick={() => { setOpen(!open); setAlone(false); }}><Icon name={open ? "chevron-down" : "chevron-up"} /></button>
			<button type="button" onClick={close} aria-label="Hide the expedition">×</button></div>
		<p className={styles.status} role="status">{status}</p>
		<div id={contentId} hidden={!open}>
			{change.error && <p className={styles.warning} role="alert">{change.error.message}</p>}
			{gone && <><p className="readout">{trip ? "This is from before. It is read again by itself." : "Try again in a moment."}</p><Button onClick={() => void refetch()}>Try again</Button></>}
			{trip && <>
				<p className="readout">Started <Ago time={trip.started_at} />{trip.ended_at && <> · finished <Ago time={trip.ended_at} /></>}{trip.parts.length > 1 && ` · resumed ${trip.parts.length === 2 ? "once" : `${number(trip.parts.length - 1)} times`}`} · {plural(trip.jumps, "jump")}{trip.progress.passed > 0 && ` · went past ${plural(trip.progress.passed, "stop")}`}</p>
				{next && <div className={styles.next}><small>Next stop</small><div className={styles.name}><button type="button" onClick={() => fly(placeOf(next))}>{next.name}</button><CopyButton text={next.name} /></div></div>}
				{trip.is_active && trip.progress.remaining === 0 && <p>Every stop is done or skipped. Finish the expedition when you are ready.</p>}
				{missing && <p className={styles.warning}>{missing}</p>}
				<p className="readout">{baselineText(trip)}{trip.baseline.last_checked_at && <> Last check <Ago time={trip.baseline.last_checked_at} />.</>}</p>
				<div className="controls"><Button onClick={showTrip}>Show the trip</Button>
					{may && (trip.is_active ? <Button disabled={busy} onClick={() => change.mutate({ action: "finish", expedition: trip.id })}>Finish</Button>
						: <Button disabled={busy || feed!.expeditions.some(({ is_active }) => is_active)} onClick={() => change.mutate({ action: "resume", expedition: trip.id })}>Resume</Button>)}
					{may && !deleting && <Button look="quiet" disabled={busy} onClick={() => setDeleting(true)}>Delete…</Button>}</div>
				{deleting && <div className={styles.warning}><p>Delete this expedition with its comparison? Your journal stays, but what was missing from the public records at the start cannot be found out again.</p>
					<div className="controls"><Button disabled={busy} onClick={() => change.mutate({ action: "delete", expedition: trip.id })}>Delete for good</Button><Button look="quiet" onClick={() => setDeleting(false)}>Keep it</Button></div></div>}
				{!may && <p className="readout">Only an administrator can change an expedition.</p>}
				<Summary trip={trip} />
				<h3>Stops in order</h3>
				<ol className={styles.stops} aria-label="Stops of the expedition">{trip.stops.map((stop, i) => <Stop key={`${i} ${stop.address}`} stop={stop} title={titles[i]} fly={fly}
					skip={may && trip.is_active && !busy ? skipped => change.mutate({ action: "skip", expedition: trip.id, stop: i, skipped }) : undefined} />)}</ol>
				<p className="readout">On the map, a solid line leads to a stop that you reached, and a broken one to a stop that you did not.</p>
				<details className={styles.more}><summary>What this proves</summary><p className="readout">{feed!.caveat}</p></details>
			</>}
			{feed && !trip && <p>Plan one from the exploration potential: choose “Color by”, then “Exploration potential”, then “Plan expedition”, and start it there.</p>}
			{feed && <Earlier trips={feed.expeditions} chosen={id} choose={({ id, is_active }) => { setViewed(is_active ? undefined : id); heading.current?.focus(); }} />}
		</div>
	</section>;
}

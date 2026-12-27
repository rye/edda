// The "Expedition" panel: what to do next on a trip, where it went and what it brought, and what of it
// is known to be new in the public records. docs/EXPEDITION-PROGRESS.md
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useEffect, useId, useMemo, useRef, useState } from "react";
import { FeedHttpError, number, type Credentials } from "../../feeds";
import { Ago, Badge, Button, Icon } from "../../ui";
import type { Vec3 } from "../camera";
import { overview, type Route } from "./draw";
import {
	changeTrip, isMissing, journalText, keepAnswer, placeOf, pointOf, progressText, routeOf, stopsLeft, titlesOf, useExpeditions, useTrail, type TripChange, type TripProgress, type TripStop, type TripSummary,
} from "./progress";
import { aimTitle, tripTitle } from "./trail";
import { Totals, TrailLog, WayBack } from "./trail-log";
import { AddStop, Aims, ChangeAim, NextStop, PlanTour, reveal, type Selected } from "./trip-now";
import { Records, Stop } from "./trip-records";
import { plural } from "./words";
import styles from "./panel.module.css";

type Fly = (to: Vec3, distance?: number) => void;

function Earlier({ trips, chosen, choose }: { trips: readonly TripSummary[]; chosen?: string; choose: (trip: TripSummary) => void }) {
	const others = trips.filter(({ id }) => id !== chosen);
	return others.length > 0 && <details className={styles.more}>
		<summary>{plural(others.length, chosen ? "other expedition" : "earlier expedition")}</summary>
		<ul className={styles.stops}>{others.map(trip => <li key={trip.id}>
			<div className={styles.name}><button type="button" onClick={() => choose(trip)}>{tripTitle(trip)}</button></div>
			<small>{trip.aims.map(aimTitle).join(", then ")} · {plural(trip.stops, "stop")} · started <Ago time={trip.started_at} />{trip.is_active ? " · active" : <> · finished <Ago time={trip.ended_at} /></>}</small>
		</li>)}</ul>
	</details>;
}

/** The stops of each leg, the current leg first. */
function Stops({ trip, fly, skip, busy }: { trip: TripProgress; fly: Fly; skip?: (stop: TripStop, skipped: boolean) => void; busy: boolean }) {
	const titles = titlesOf(trip.stops), last = trip.legs.length - 1;
	const list = (leg: number, label: string) => <ol className={styles.stops} aria-label={label}>{trip.stops.map((stop, i) => stop.leg === leg && <Stop key={i} stop={stop} title={titles[i]} fly={fly} busy={busy}
		skip={skip && leg === last ? skipped => skip(stop, skipped) : undefined} />)}</ol>;
	return <>
		{trip.legs[last].stops.all > 0 && <><h3>Stops in order</h3>{list(last, "Stops of the expedition")}
			<p className="readout">On the map, a broken line leads through the stops that are left.</p></>}
		{trip.legs.map(({ aim, stops }, leg) => leg < last && stops.all > 0 && <details key={leg} className={styles.more}><summary>Stops of the {aimTitle(aim)} leg</summary>{list(leg, `Stops of leg ${leg + 1}`)}</details>)}
	</>;
}

/** The questions of the panel. One is open at a time. */
type Asking = "aim" | "stop" | "back" | "delete";

/** Give it the revision of the credentials as its key: all that it holds belongs to one commander. */
export function ExpeditionProgress({ credentials, asked, selected, show, fly, choose, planTour, close }: {
	credentials: Credentials;
	/** Somebody opened it. Otherwise it is there because a trip is active, and stays folded. */
	asked: boolean;
	/** The system that is selected on the map. */
	selected?: Selected;
	/** Draws a trip on the map, or none. */
	show: (route?: Route) => void;
	fly: Fly;
	/** Selects a system on the map. The journal may not say where it is. */
	choose: (address: string, at?: Vec3) => void;
	/** Opens the planner of a Grand Tour. */
	planTour: () => void;
	close: () => void;
}) {
	const client = useQueryClient();
	const [viewed, setViewed] = useState<string>(), [notice, setNotice] = useState<string>();
	const { feed, error, refetch } = useExpeditions(credentials, viewed);
	const trip = feed?.selected ?? undefined, id = trip?.id;
	const { trail, error: trailError, refetch: retryTrail } = useTrail(credentials, trip);
	const headingId = useId(), contentId = useId(), heading = useRef<HTMLHeadingElement>(null);
	const [open, setOpen] = useState(asked), [alone, setAlone] = useState(false), [asking, setAsking] = useState<Asking>();
	useEffect(() => { if (asked) heading.current?.focus(); }, [asked]);
	useEffect(() => setAlone(false), [selected?.address]);
	useEffect(() => setAsking(undefined), [id]);
	const isDeleted = viewed !== undefined && error instanceof FeedHttpError && error.code === "expedition_not_found";
	useEffect(() => {
		if (!isDeleted) return;
		setViewed(undefined);
		setNotice("That expedition is no longer there. It was deleted somewhere else.");
		// The list still has it.
		void client.invalidateQueries({ queryKey: ["expeditions", credentials.revision] });
	}, [isDeleted, client, credentials.revision]);

	const route = useMemo(() => trip && { ...routeOf(trip), trail: trail?.steps }, [trip, trail]);
	useEffect(() => show(route), [route, show]);
	useEffect(() => () => show(), [show]);

	const section = useRef<HTMLElement>(null), hadFocus = useRef(false);
	const change = useMutation({
		mutationFn: (change: TripChange) => changeTrip(change, credentials),
		onMutate: () => { hadFocus.current = !!section.current?.contains(document.activeElement); setNotice(undefined); },
		onSuccess: async (answer, { action }) => {
			await keepAnswer(client, credentials.revision, answer);
			// A finished one stays on the screen. The active one is what is shown without a choice.
			setViewed(answer.selected && !answer.selected.is_active ? answer.selected.id : undefined);
			setAsking(undefined);
			// What was pressed is gone.
			if (action !== "skip" && action !== "finish" && action !== "resume") heading.current?.focus();
		},
		onError: () => client.invalidateQueries({ queryKey: ["expeditions", credentials.revision] }),
	});
	// What was pressed can be gone or disabled by now. Whoever uses the keyboard goes on from the heading, and not from the top of the page.
	useEffect(() => {
		if (!change.isPending && hadFocus.current && !section.current?.contains(document.activeElement)) heading.current?.focus();
		if (!change.isPending) hadFocus.current = false;
	}, [change.isPending]);
	const busy = change.isPending, may = credentials.canMaintain !== false;
	const places = route ? [route.start, ...route.legs.map(({ to }) => to.position), ...route.marks.map(({ position }) => position), ...(route.trail ?? []).map(({ position_ly }) => pointOf(position_ly))].filter(place => place !== undefined) : [];
	const showTrip = () => {
		if (window.matchMedia?.("(width < 52rem)").matches) {
			setOpen(false);
			setAlone(true);
		}
		const { center, distance } = overview(places);
		fly(center, distance);
	};
	const skip = trip?.is_active && may ? (stop: TripStop, skipped: boolean) => {
		if (!busy) change.mutate({ action: "skip", expedition: trip.id, stop: trip.stops.indexOf(stop), name: stop.name, skipped });
	} : undefined;
	const ask = (question: Asking) => ({ "aria-expanded": asking === question, disabled: busy, onClick: () => setAsking(asking === question ? undefined : question) });
	const gone = error && !isMissing(error) ? "The expedition could not be read." : undefined;
	const status = trip ? `${trip.is_active ? "" : "Finished · "}${progressText(trip)}`
		: isMissing(error) ? "This server keeps no expeditions." : gone ?? (!feed ? "Loading…" : "No expedition is active.");
	const missing = trip && journalText(trip), current = trip?.legs.at(-1);
	return <section ref={section} className={`panel ${styles.expedition}`} data-alone={alone || undefined} aria-labelledby={headingId} aria-busy={busy}>
		<div className="system-panel-header"><h2 id={headingId} ref={heading} tabIndex={-1}>Expedition</h2>
			{current && <Badge tone="accent">{aimTitle(current.aim)}</Badge>}
			<button type="button" aria-expanded={open} aria-controls={contentId} aria-label={open ? "Fold the expedition" : "Unfold the expedition"} onClick={() => { setOpen(!open); setAlone(false); }}><Icon name={open ? "chevron-down" : "chevron-up"} /></button>
			<button type="button" onClick={close} aria-label="Hide the expedition">×</button></div>
		<p className={styles.status} role="status">{status}</p>
		{notice && <p className={styles.warning} role="alert">{notice}</p>}
		{change.error && <p className={styles.warning} role="alert">{change.error.message}</p>}
		{trip?.is_active && <NextStop trip={trip} fly={fly} busy={busy} skip={open && skip ? stop => skip(stop, true) : undefined} />}
		<div id={contentId} hidden={!open}>
			{gone && <><p className="readout">{trip ? "This is from before. It is read again by itself." : "Try again in a moment."}</p><Button onClick={() => void refetch()}>Try again</Button></>}
			{trip && <>
				{may && trip.is_active && <div className="controls"><Button icon="flag" {...ask("aim")}>Change aim</Button><Button icon="plus" {...ask("stop")}>Add a stop</Button></div>}
				{asking === "aim" && <ChangeAim trip={trip} disabled={busy} change={(aim, keep) => change.mutate({ action: "change_aim", expedition: trip.id, aim, keep })} plan={planTour} />}
				{asking === "stop" && <AddStop trip={trip} selected={selected} disabled={busy} add={(stop, next) => change.mutate({ action: "add_stops", expedition: trip.id, stops: [stop], next })} />}
				{missing && <p className={styles.warning}>{missing}</p>}
				<h3>{trip.is_active ? "So far" : "What it brought"}</h3>
				<Totals trip={trip} />
				<h3>Trail</h3>
				<div className="controls">{places.length > 0 && <Button onClick={showTrip}>Show the trip</Button>}
					{may && trip.is_active && trail && trail.steps.length > 1 && <Button {...ask("back")}>Back the way I came</Button>}</div>
				{asking === "back" && trail && <WayBack trail={trail} trip={trip} left={stopsLeft(trip).length} disabled={busy} cancel={() => setAsking(undefined)}
					go={stops => change.mutate({ action: "change_aim", expedition: trip.id, aim: current!.aim, stops })} />}
				<TrailLog key={trip.id} trail={trail} trip={trip} failed={!!trailError} retry={() => void retryTrail()} choose={choose} />
				<Stops trip={trip} fly={fly} skip={skip} busy={busy} />
				<details className={styles.more}><summary>Compared with the public records</summary><Records trip={trip} /><h3>What this proves</h3><p className="readout">{feed!.caveat}</p></details>
				<p className="readout">Started <Ago time={trip.started_at} />{trip.ended_at && <> · finished <Ago time={trip.ended_at} /></>}{trip.parts.length > 1 && ` · resumed ${trip.parts.length === 2 ? "once" : `${number(trip.parts.length - 1)} times`}`}{trip.progress.passed > 0 && ` · went past ${plural(trip.progress.passed, "stop")}`}</p>
				<div className="controls">
					{may && (trip.is_active ? <Button disabled={busy} onClick={() => change.mutate({ action: "finish", expedition: trip.id })}>Finish</Button>
						: <Button disabled={busy || feed!.expeditions.some(({ is_active }) => is_active)} onClick={() => change.mutate({ action: "resume", expedition: trip.id })}>Resume</Button>)}
					{!trip.is_active && <Button onClick={() => { setViewed(undefined); heading.current?.focus(); }}>{feed!.expeditions.some(({ is_active }) => is_active) ? "Show the active one" : "Start a new one"}</Button>}
					{may && asking !== "delete" && <Button look="quiet" disabled={busy} onClick={() => setAsking("delete")}>Delete…</Button>}</div>
				{asking === "delete" && <div className={styles.warning} ref={reveal}><p>Delete this expedition with its legs and its comparison? Your journal stays, but what was missing from the public records at the start cannot be found out again.</p>
					<div className="controls"><Button disabled={busy} onClick={() => change.mutate({ action: "delete", expedition: trip.id })}>Delete for good</Button><Button look="quiet" onClick={() => setAsking(undefined)}>Keep it</Button></div></div>}
			</>}
			{feed && !trip && (may ? <>
				<p>Start one now, from where you are. It keeps your trail and what you find. You can add stops and change the aim on the way.</p>
				<PlanTour note="Say how long you have, and get the stops that are worth it." disabled={busy} plan={planTour} />
				<p>Or start with an aim alone:</p>
				<Aims disabled={busy} choose={aim => change.mutate({ action: "start", aim })} />
				<p className="readout">For a list of stops with gaps in the public records, choose “Color by”, then “Exploration potential”, then “Plan expedition”, and start it there.</p>
			</> : <p>Nothing is under way.</p>)}
			{!may && <p className="readout">Only an administrator can start or change an expedition.</p>}
			{feed && <Earlier trips={feed.expeditions} chosen={id} choose={({ id, is_active }) => { setNotice(undefined); setViewed(is_active ? undefined : id); heading.current?.focus(); }} />}
		</div>
	</section>;
}

// The "Grand Tour" panel: asks for an aim and the time to play, shows the plan that the server makes, lets the player
// change it, and hands it to the trip. docs/GRAND-TOUR.md
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useEffect, useId, useMemo, useRef, useState, type FormEvent } from "react";
import { shipTitle } from "../../commander/words";
import { useRead } from "../../commander/reads";
import { number, type Credentials } from "../../feeds";
import { failures, runSearch, SearchFailure, type SearchRequest } from "../../search-api";
import { SystemSearch, systemPosition } from "../../system-directory";
import { Button, Chip, Field, Icon } from "../../ui";
import type { Vec3 } from "../camera";
import { commanderPlace, gapText, type CommanderLocation } from "../commander";
import { overview, type Route } from "./draw";
import { changeTrip, isMissing, keepAnswer, useExpeditions } from "./progress";
import {
	fullRange, isOptional, minutesLeft, minutesText, noEdits, readTour, rememberedTour, rememberTour, tourAims, tourLimits, tourRoute, tourStops, vecOf,
	type Edits, type GrandTour, type Spot, type TourAim, type TourForm, type TourNumber, type TourProblems, type TourStop,
} from "./tour";
import { TourResult, tourStatus, type Edit } from "./tour-result";
import { aims } from "./trail";
import type { Selected } from "./trip-now";
import styles from "./panel.module.css";
import own from "./tour.module.css";

const icons = new Map(aims.map(([aim, , , icon]) => [aim, icon]));
const times = [45, 60, 120, 180] as const;

function failureText(error: Error): string {
	if (!(error instanceof SearchFailure)) return "The plan failed. Try again.";
	const { reason, detail } = error;
	if (reason === "busy") return "Another tour is being planned right now. Try again in a few seconds.";
	if (reason === "timeout") return "The search took too long. Try again, or ask for less time or a shorter way.";
	if (reason === "invalid") return detail ? `The server refused this: ${detail}.` : "The server did not understand this. A system may be unknown to it.";
	if (reason === "missing") return "This server can't plan a Grand Tour yet. It needs an update first.";
	if (reason === "center") return "Your position is unknown. Choose a system on the map to start from.";
	return `${failures[reason].title} ${failures[reason].next}`;
}

/** Hands the plan to the trip: as a new one, or as the next leg of the one that goes on. */
function StartTour({ tour, minutes, credentials, started }: { tour: GrandTour; minutes?: number; credentials: Credentials; started: () => void }) {
	const client = useQueryClient(), { feed, error } = useExpeditions(credentials), active = feed?.selected;
	const here = useRef(true);
	useEffect(() => { here.current = true; return () => { here.current = false; }; }, []);
	const start = useMutation({
		mutationFn: () => {
			const what = { aim: tour.aim, stops: tourStops(tour), ...minutes !== undefined && { minutes } };
			return changeTrip(active ? { action: "change_aim", expedition: active.id, ...what } : { action: "start", ...what }, credentials);
		},
		// Another commander can be chosen by now, whose map this must not open.
		onSuccess: async answer => { await keepAnswer(client, credentials.revision, answer); if (here.current) started(); },
		onError: () => client.invalidateQueries({ queryKey: ["expeditions", credentials.revision] }),
	});
	if (isMissing(error)) return null;
	const why = credentials.canMaintain === false ? "Only an administrator can start an expedition." : undefined;
	return <div className={styles.start}>
		<Button look="primary" icon="flag" disabled={!!why || start.isPending} onClick={() => start.mutate()}>{start.isPending ? "Starting…" : active ? "Go on with this tour" : "Start this tour"}</Button>
		<p className="readout" role="status">{why ?? start.error?.message ?? (active ? "It becomes the next leg of your expedition. The stops that are left now are dropped, and all that you did stays." : "Your expedition then follows your journal, stop by stop. You can change the aim on the way.")}</p>
	</div>;
}

/** The end of the tour: the system that is selected on the map, or one by its name. */
function Destination({ to, selected, needed, problem, choose }: { to?: Spot; selected?: Selected; needed: boolean; problem?: string; choose: (to?: Spot) => void }) {
	const id = useId();
	return <div className={own.group} role="group" aria-labelledby={id}><strong id={id}>{needed ? "Where to" : "End in (if you want)"}</strong>
		{to ? <div className={own.chosen}><span>{to.name}</span><Button look="quiet" aria-label={`Not to ${to.name}`} onClick={() => choose()}>Change</Button></div> : <>
			<SystemSearch label="Name of the system" onSelect={row => {
				const { x, y, z } = systemPosition(undefined, row);
				if (x !== undefined && y !== undefined && z !== undefined) choose({ address: row.address, name: row.name, position: { x, y, z } });
			}} />
			{selected && <Button onClick={() => choose({ address: selected.address, name: selected.label, position: selected.position })}>To {selected.label}</Button>}</>}
		{problem && <small className={own.problem} role="alert">{problem}</small>}
	</div>;
}

/** Give it the revision of the credentials as its key: all that it holds belongs to one commander. */
export function TourPanel({ credentials, commander, selected, show, fly, started, close }: {
	credentials: Credentials;
	/** The last confirmed position. */
	commander?: CommanderLocation;
	selected?: Selected;
	/** Draws the tour on the map, or none. */
	show: (route?: Route) => void;
	fly: (to: Vec3, distance?: number) => void;
	/** A trip follows the tour, and its own panel takes over. */
	started: () => void;
	close: () => void;
}) {
	const headingId = useId(), contentId = useId(), aimName = useId(), heading = useRef<HTMLHeadingElement>(null);
	useEffect(() => heading.current?.focus(), []);
	const [form, setForm] = useState<TourForm>(rememberedTour);
	const [problems, setProblems] = useState<TourProblems>({}), [chosenFrom, setFrom] = useState<"commander" | "selected">(), [to, setTo] = useState<Spot>();
	const [open, setOpen] = useState(true), [alone, setAlone] = useState(false), [formOpen, setFormOpen] = useState(true), [edits, setEdits] = useState<Edits>(noEdits);
	useEffect(() => setAlone(false), [selected?.address]);

	const { feed } = useExpeditions(credentials), leg = feed?.selected?.legs.at(-1), left = minutesLeft(leg);
	// On the way, the plan is for the time that is left, unless somebody says something else.
	const [typedTime, setTypedTime] = useState(false), fits = left !== undefined && left >= tourLimits.minutes[0];
	const minutes = !typedTime && fits ? String(left) : form.minutes;

	const ships = useRead("ships", "", true, true).data, ship = ships?.page.rows.find(({ active }) => active), shipId = ship ? String(ship.ship_id) : "";
	// What somebody typed for this ship is better than what follows from its loadout.
	const fitted = fullRange(ship?.loadout), typed = form.range !== "" && (form.ship === shipId || !fitted), range = typed ? form.range : fitted ? String(fitted) : "";
	const from = chosenFrom === "selected" && selected ? "selected" : commander ? "commander" : selected ? "selected" : undefined;

	const controller = useRef<AbortController>(undefined);
	const plan = useMutation({
		mutationFn: async ({ request }: { request: SearchRequest; minutes?: number }) => {
			controller.current?.abort();
			const { signal } = controller.current = new AbortController();
			return await runSearch(request, signal, credentials) as GrandTour;
		},
		onSuccess: ({ stops }) => {
			setEdits(edits => ({ ...edits, pinned: stops.filter(({ pinned }) => pinned).map(({ address }) => address) }));
			setFormOpen(false);
		},
		onError: error => { if (error instanceof SearchFailure && error.reason === "unauthorized") credentials.onRefused?.(); },
	});
	useEffect(() => () => controller.current?.abort(), []);
	// The plan from before stays in view until another one is there.
	const [kept, setKept] = useState<{ tour: GrandTour; minutes?: number }>();
	useEffect(() => { if (plan.data) setKept({ tour: plan.data, minutes: plan.variables?.minutes }); }, [plan.data, plan.variables]);
	const tour = kept?.tour, busy = plan.isPending;

	const route = useMemo(() => tour?.stops.length ? tourRoute(tour) : undefined, [tour]);
	useEffect(() => show(route), [route, show]);
	useEffect(() => () => show(), [show]);

	const submit = (edits: Edits, order?: readonly string[]) => {
		const place = from === "selected" ? { address: selected!.address, name: selected!.label, position: selected!.position } : from;
		const read = readTour({ ...form, minutes }, range, place, to, edits, order);
		if ("problems" in read) {
			setProblems(read.problems);
			setFormOpen(true);
			return;
		}
		setProblems({});
		setEdits(edits);
		rememberTour({ ...form, range: typed ? form.range : "", ship: typed ? shipId : "" });
		const time = read.request.body!.minutes;
		plan.mutate({ request: read.request, minutes: typeof time === "number" ? time : undefined });
		heading.current?.focus();
	};
	const cancel = () => {
		controller.current?.abort();
		plan.reset();
	};
	const change = (part: Partial<TourForm>) => setForm(form => ({ ...form, ...part }));
	const setAim = (aim: TourAim) => {
		change({ aim });
		// What was pinned or dropped was so for another aim.
		setEdits(noEdits);
	};
	const setTime = (minutes: string) => { setTypedTime(true); change({ minutes }); };
	const numeric = (field: TourNumber, label: string, hint: string, value = form[field], set = (text: string) => change({ [field]: text })) => <Field label={label} hint={hint} problem={problems[field]}>
		<input type="number" inputMode={tourLimits[field][2] ? "decimal" : "numeric"} min={tourLimits[field][0]} max={tourLimits[field][1]} step={tourLimits[field][2] ? "any" : 1} required={!isOptional(field, form.aim)}
			value={value} onChange={event => set(event.target.value)} />
	</Field>;
	const check = (field: "sell" | "remnants" | "neutron" | "dwarf", label: string) => <label className={styles.check}><input type="checkbox" checked={form[field]} onChange={event => change({ [field]: event.target.checked })} /> {label}</label>;

	const pinned = useMemo(() => new Set(edits.pinned), [edits.pinned]);
	const visits = tour?.stops.filter(({ role }) => role === "visit").map(({ address }) => address) ?? [];
	/** In the order of the plan. */
	const pins = (has: (address: string) => boolean) => visits.filter(has);
	const edit: Edit = {
		pin: ({ address }) => setEdits(edits => ({ ...edits, pinned: pinned.has(address) ? edits.pinned.filter(own => own !== address) : pins(own => own === address || pinned.has(own)) })),
		drop: (stop: TourStop) => submit({ pinned: pins(own => own !== stop.address && pinned.has(own)), dropped: [...edits.dropped, { address: stop.address, name: stop.name ?? `System ${stop.address}` }] }),
		move: ({ address }, by) => {
			const order = [...visits], at = order.indexOf(address);
			[order[at], order[at + by]] = [order[at + by], order[at]];
			submit({ ...edits, pinned: order.filter(own => own === address || pinned.has(own)) }, order);
		},
	};
	const showTour = () => {
		// The panel would cover half of the map of a phone.
		if (window.matchMedia?.("(width < 52rem)").matches) {
			setOpen(false);
			setAlone(true);
		}
		const { center, distance } = overview([vecOf(tour!.start.position_ly), ...route!.legs.map(({ to }) => to.position)]);
		fly(center, distance);
	};
	const scenic = form.aim === "scenic_route", wholeTime = Number(minutes);
	const status = busy ? "Looking for the best tour. This can take 20 seconds." : plan.error ? failureText(plan.error) : tour ? tourStatus(tour) : "Say what you want and how long you have.";
	return <section className={`panel ${styles.expedition} ${own.panel}`} data-alone={alone || undefined} aria-labelledby={headingId} aria-busy={busy}>
		<div className="system-panel-header"><h2 id={headingId} ref={heading} tabIndex={-1}>Grand Tour</h2>
			<button type="button" aria-expanded={open} aria-controls={contentId} aria-label={open ? "Fold the tour" : "Unfold the tour"} onClick={() => { setOpen(!open); setAlone(false); }}><Icon name={open ? "chevron-down" : "chevron-up"} /></button>
			<button type="button" onClick={close} aria-label="Close the tour">×</button></div>
		<p className={styles.status} role="status">{status}</p>
		{busy && <Button onClick={cancel}>Cancel</Button>}
		<div id={contentId} hidden={!open}>
			<details className={styles.more} open={formOpen} onToggle={event => setFormOpen(event.currentTarget.open)}>
				<summary>What you want</summary>
				<form noValidate onSubmit={(event: FormEvent) => { event.preventDefault(); submit(edits); }}>
					<fieldset className={own.aims}><legend>Aim</legend>{tourAims.map(([aim, title, note]) => <label key={aim}>
						<input type="radio" name={aimName} value={aim} checked={aim === form.aim} onChange={() => setAim(aim)} aria-label={title} /><Icon name={icons.get(aim)!} /><span><strong>{title}</strong><small>{note}</small></span></label>)}</fieldset>
					{numeric("minutes", "Time to play, minutes", !typedTime && fits ? `What is left of the ${minutesText(leg!.minutes!)} that you planned.` : scenic ? "Leave it empty if it doesn't matter." : wholeTime >= 60 && wholeTime <= 1440 ? `${minutesText(wholeTime)} in all, with the way back to sell.` : "In all, with the way back to sell.", minutes, setTime)}
					<div className={own.times}>{times.map(time => <Chip key={time} pressed={minutes === String(time)} onClick={() => setTime(String(time))}>{minutesText(time)}</Chip>)}</div>
					<Field label="Start" problem={problems.from} hint={from === "commander" ? `Your last confirmed position: ${commanderPlace(commander!)}.${commander!.gap ? gapText : ""}` : from ? selected!.label : "Choose a system on the map."}>
						<select value={from ?? ""} onChange={event => setFrom(event.target.value as "commander" | "selected")}>
							{!from && <option value="">No place yet</option>}
							{commander && <option value="commander">My position</option>}
							{selected && <option value="selected">Selected system</option>}
						</select>
					</Field>
					<Destination to={to} selected={selected} needed={scenic} problem={scenic ? problems.to : undefined} choose={setTo} />
					{scenic && numeric("extra", "Most extra jumps", "How far the stops may lead you off the straight way.")}
					{numeric("range", "Jump range, ly", typed || !fitted ? "With a full tank and your cargo." : `Worked out for ${shipTitle(ship!)} with a full tank and no cargo. It jumps ${number(Number(ship!.loadout!.max_jump_range_ly), 1)} ly at most.`,
						range, text => change({ range: text, ship: shipId }))}
					<details className={own.more}><summary>More choices</summary><div>
						{form.aim === "first_light" && <Field label="What to look for" hint="Nobody can promise a first. These are places that the public records lack.">
							<select value={form.look} onChange={event => change({ look: event.target.value as TourForm["look"] })}>
								<option value="firsts">Unscanned systems and untouched ground</option><option value="new_bodies">Unscanned systems only</option><option value="footfalls">Untouched ground only</option>
							</select></Field>}
						{form.aim === "first_light" && !to && check("sell", "End where I can sell my data")}
						<Field label="Landing pad" hint="The smallest pad that your ship fits on, for the place to sell."><select value={form.pad} onChange={event => change({ pad: event.target.value as TourForm["pad"] })}>
							<option value="">Any</option><option value="medium">Medium or large</option><option value="large">Large</option></select></Field>
						{numeric("arrival", "Farthest from the star, ls", "Nothing that takes a longer flight in supercruise.")}
						{numeric("scoop", "A fuel star every so many jumps", "Your tank is full at the start. Leave it empty if fuel doesn't matter.")}
						{check("remnants", "Stops at neutron stars and white dwarfs are fine")}
						{check("neutron", "Use neutron stars to jump farther. It damages the drive.")}
						{check("dwarf", "Use white dwarfs to jump farther. It is dangerous.")}
					</div></details>
					{edits.dropped.length > 0 && <div className={own.group}><strong>Dropped stops</strong><ul className={own.dropped}>{edits.dropped.map(({ address, name }) => <li key={address}>{name}
						<Button look="quiet" aria-label={`Allow ${name} again`} onClick={() => setEdits({ ...edits, dropped: edits.dropped.filter(own => own.address !== address) })}>Allow again</Button></li>)}</ul></div>}
					<Button type="submit" look="primary" disabled={busy}>{tour ? "Plan again" : "Plan my tour"}</Button>
				</form>
			</details>
			{tour && <>
				{tour.stops.length > 0 && !busy && <StartTour tour={tour} minutes={kept!.minutes} credentials={credentials} started={started} />}
				<TourResult tour={tour} pinned={pinned} edit={edit} busy={busy} fly={fly} show={showTour} />
			</>}
		</div>
	</section>;
}

// What to do now on a trip: the next stop, a new aim, one more stop.
import { useState } from "react";
import { number } from "../../feeds";
import { Badge, Button, CopyButton, Icon } from "../../ui";
import type { Vec3 } from "../camera";
import { placeOf, stopsLeft, type Aim, type NewStop, type TripProgress, type TripStop } from "./progress";
import { minutesLeft, minutesText } from "./tour";
import { aims, awayText, todoText } from "./trail";
import { plural } from "./words";
import styles from "./panel.module.css";

export function NextStop({ trip, skip, busy, fly }: { trip: TripProgress; skip?: (stop: TripStop) => void; busy: boolean; fly: (to: Vec3) => void }) {
	const [next, after] = stopsLeft(trip), { remaining, stops } = trip.progress;
	// A waypoint is done on arrival, and what there is to do begins there.
	const here = trip.stops.find(({ kind, address, note, leg, is_done }) => kind === "waypoint" && is_done && note && leg === trip.legs.length - 1 && address === trip.place?.address);
	const now = here && <div className={styles.next}><small>You are here</small><p><strong>{here.name}</strong></p><p>{todoText(here)}</p></div>;
	if (!next) return <>{now}<p>{remaining ? "The stops that are left have no address, so your journal cannot be matched with them." : stops ? "Every stop is done or skipped. Add one, change the aim, or finish." : "Fly where you like. Every system that you visit goes on the trail."}</p></>;
	const away = awayText(trip, next);
	return <>{now}<div className={styles.next}>
		<small>Next stop{away && ` · ${away}`}</small>
		<div className={`${styles.name} ${styles.big}`}><button type="button" onClick={() => fly(placeOf(next))}>{next.name}</button><CopyButton text={next.name} /></div>
		<p>{todoText(next)}</p>
		<div className={styles.after}>{after ? <span>Then {after.name}{remaining > 2 && `, and ${number(remaining - 2)} more`}</span> : <span>The last stop</span>}
			{skip && <Button look="quiet" aria-label={`Skip ${next.name}`} aria-disabled={busy || undefined} onClick={() => skip(next)}>Skip</Button>}</div>
	</div></>;
}

/** What opens below the visible part of a small panel comes into view. */
export const reveal = (opened: HTMLElement | null) => opened?.scrollIntoView?.({ block: "nearest" });

/** The aims to choose from. Choosing one does it, without another question. */
export function Aims({ current, disabled, choose }: { current?: Aim; disabled: boolean; choose: (aim: Aim) => void }) {
	return <ul className={styles.aims}>{aims.map(([aim, title, note, icon]) => <li key={aim}>
		<button type="button" disabled={disabled} onClick={() => choose(aim)}><Icon name={icon} /><span><strong>{title}</strong>{aim === current && <Badge tone="accent">Now</Badge>}<small>{note}</small></span></button>
	</li>)}</ul>;
}

/** Opens the planner. */
export const PlanTour = ({ note, disabled, plan }: { note: string; disabled: boolean; plan: () => void }) => <ul className={styles.aims}><li>
	<button type="button" disabled={disabled} onClick={plan}><Icon name="route" /><span><strong>Plan a Grand Tour</strong><small>{note}</small></span></button></li></ul>;

export function ChangeAim({ trip, disabled, change, plan }: { trip: TripProgress; disabled: boolean; change: (aim: Aim, keep: boolean) => void; plan: () => void }) {
	const [keep, setKeep] = useState(false), left = stopsLeft(trip).length, minutes = minutesLeft(trip.legs.at(-1));
	return <div className={styles.asked} ref={reveal}>
		<p>What next? All that you did stays, and a new leg begins where you are.{left > 0 && !keep && ` The ${left === 1 ? "stop that is" : `${number(left)} stops that are`} left will be left out.`}</p>
		{left > 0 && <label className={styles.check}><input type="checkbox" checked={keep} onChange={event => setKeep(event.target.checked)} /> Keep the {plural(left, "stop")} for the new aim</label>}
		<Aims current={trip.legs.at(-1)!.aim} disabled={disabled} choose={aim => change(aim, keep)} />
		<PlanTour note={minutes ? `A new plan from here, for the ${minutesText(minutes)} that are left.` : "A new plan from here, for the time that you have."} disabled={disabled} plan={plan} />
	</div>;
}

/** A system that is selected on the map. */
export interface Selected { address: string; label: string; position: Vec3 }

export function AddStop({ trip, selected, disabled, add }: { trip: TripProgress; selected?: Selected; disabled: boolean; add: (stop: NewStop, next: boolean) => void }) {
	const aim = trip.legs.at(-1)!.aim;
	const [chosen, setChosen] = useState<boolean>(), survey = chosen ?? (aim === "survey" || aim === "first_light");
	if (!selected) return <div className={styles.asked} ref={reveal}><p>Select a system on the map or with the search, then add it here.</p></div>;
	const { address, label, position: { x, y, z } } = selected;
	const send = (next: boolean) => add({ kind: survey ? "lead" : "waypoint", address, name: label, position_ly: [x, y, z] }, next);
	return <div className={styles.asked} ref={reveal}>
		<p>Add <strong>{label}</strong>, which is selected on the map.</p>
		<label className={styles.check}><input type="checkbox" checked={survey} onChange={event => setChosen(event.target.checked)} /> Done only when all bodies are found</label>
		<div className="controls"><Button disabled={disabled} onClick={() => send(true)}>Go there next</Button><Button disabled={disabled} onClick={() => send(false)}>Add as last stop</Button></div>
	</div>;
}

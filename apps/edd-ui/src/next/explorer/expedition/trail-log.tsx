// What a trip brought: its legs with their totals, what is not sold yet, and every system on the trail.
import { useState } from "react";
import { number } from "../../feeds";
import { Ago, Button, CopyButton, Icon } from "../../ui";
import type { Vec3 } from "../camera";
import { mostStops, pointOf, type Found, type NewStop, type TrailFeed, type TrailStep, type TripLeg, type TripProgress } from "./progress";
import { aimTitle, creditsText, foundText, goodCredits, isGood, legText, playedText, stepText, wayBack } from "./trail";
import { reveal } from "./trip-now";
import { ly, plural } from "./words";
import styles from "./panel.module.css";

const rateText = ({ credits_per_hour }: Found) => credits_per_hour === null ? undefined : `${creditsText(credits_per_hour)} an hour`;
const unvaluedText = ({ unvalued }: Pick<Found, "unvalued">) => unvalued > 0 && `${plural(unvalued, "find")} of unknown value`;

function Leg({ leg, current }: { leg: TripLeg; current: boolean }) {
	const { systems, light_years, played_seconds, stops, possible_bonus } = leg;
	return <li>
		<strong>{legText(leg)}</strong>
		<small>{[`${plural(systems, "system")}, ${ly(light_years)}`, ...foundText(leg)].join(" · ")}</small>
		<small>{[`${playedText(played_seconds)} played`, rateText(leg), possible_bonus && `up to ${creditsText(possible_bonus)} more if nobody logged the samples before`, unvaluedText(leg)].filter(Boolean).join(" · ")}</small>
		{stops.all > 0 && <small>{number(stops.done)} of {plural(stops.all, "stop")} done{stops.left_out > 0 && `, ${number(stops.left_out)} left out when the aim changed`}</small>}
		{!current && <small>Ended <Ago time={leg.ended_at} /></small>}
	</li>;
}

/** The numbers of the whole trip, then its legs in order. */
export function Totals({ trip }: { trip: TripProgress }) {
	const { total, legs, unsold, is_active } = trip;
	const held = unsold.systems > 0 || unsold.samples > 0;
	return <>
		<dl className={`${styles.facts} ${styles.totals}`}>
			<div><dt>Found</dt><dd>{total.credits !== null ? creditsText(total.credits) : total.unvalued > 0 ? "Unknown" : "Nothing yet"}</dd></div>
			<div><dt>An hour</dt><dd>{total.credits_per_hour === null ? "–" : creditsText(total.credits_per_hour)}</dd></div>
			<div><dt>Jumps</dt><dd>{number(total.jumps)}</dd></div>
			<div><dt>Played</dt><dd>{playedText(total.played_seconds)}</dd></div>
		</dl>
		{total.credits !== null && <p className="readout">Estimates from your scans, maps and samples. A sale usually brings more.{total.unvalued > 0 && ` ${plural(total.unvalued, "find")} of unknown value not counted.`}</p>}
		{(total.sold.sales > 0 || total.sold.may_lack_sales) && <p>Sold on the way: {total.sold.credits === null ? "for an unknown amount" : `${total.sold.may_lack_sales ? "at least " : ""}${creditsText(total.sold.credits)}`}.{total.sold.may_lack_sales && " Your older sales are no longer listed."}</p>}
		{is_active && held && <p className={styles.risk}><Icon name="warning" /><span>Not sold yet: {unsold.credits === null ? "data of unknown value" : `about ${creditsText(unsold.credits)}`} in {[unsold.systems > 0 && plural(unsold.systems, "system"), unsold.samples > 0 && plural(unsold.samples, "sample")].filter(Boolean).join(" and ")}.
			<small>You lose it if your ship is destroyed, and samples if you die.{Number(unsold.uncertain_credits) > 0 && ` ${creditsText(unsold.uncertain_credits!)} of it may already be sold or lost.`}</small></span></p>}
		<ol className={styles.legs} aria-label="Legs of the expedition">{legs.map((leg, i) => <Leg key={i} leg={leg} current={is_active && i === legs.length - 1} />)}</ol>
	</>;
}

const shownFirst = 25;

function Step({ step, choose }: { step: TrailStep; choose: (address: string, at?: Vec3) => void }) {
	const { address, by, arrived_at, credits, samples } = step, name = step.name ?? `System ${address}`, found = stepText(step);
	return <li data-good={isGood(step) || undefined}>
		<div className={styles.name}><button type="button" onClick={() => choose(address, pointOf(step.position_ly))}>{name}</button>
			{credits !== undefined && <span className={styles.worth}>{creditsText(credits)}</span>}{step.name && <CopyButton text={step.name} />}</div>
		<small>{by === "began" ? "You began here" : <Ago time={arrived_at} unknown="At an unknown time" />}{by === "other" && " · not by your own jump"}{found.length > 0 && ` · ${found.join(" · ")}`}</small>
		{samples && <small>{samples.map(({ name, credits, was_logged }) => `${name}${credits === null ? "" : `, ${creditsText(credits)}`}${was_logged === false ? ", not logged before" : ""}`).join("; ")}</small>}
	</li>;
}

/** The newest first, because that is what somebody who flies looks for. */
export function TrailLog({ trail, trip, failed, retry, choose }: { trail?: TrailFeed; trip: TripProgress; failed: boolean; retry: () => void; choose: (address: string, at?: Vec3) => void }) {
	const [shown, setShown] = useState(shownFirst);
	if (!trail) return failed ? <div className="controls"><p>The trail could not be read.</p><Button onClick={retry}>Try again</Button></div> : <p className="readout">Loading…</p>;
	const steps = trail.steps.toReversed(), visible = steps.slice(0, shown);
	if (!steps.length) return <p>No system yet. The trail begins with your next jump.</p>;
	return <>
		{failed && <p className="readout">The trail is from before. The newest part could not be read.</p>}
		<ol className={styles.trail} aria-label="Trail, the newest first">{visible.map((step, i) => [
			trip.legs.length > 1 && step.leg !== visible[i - 1]?.leg && <li key={`leg ${step.leg}`} className={styles.legName}>{aimTitle(trip.legs[step.leg]?.aim)}</li>,
			<Step key={steps.length - i} step={step} choose={choose} />,
		])}</ol>
		{steps.length > shown && <Button look="quiet" onClick={() => setShown(shown + 100)}>Show more ({number(steps.length - shown)} left)</Button>}
		{trail.omitted > 0 && steps.length <= shown && <p className="readout">{plural(trail.omitted, "older system")} not shown.</p>}
		<p className="readout">On the map, the bright line is where you went, brighter where it is recent. It is broken where your journal has no jump. Gold dots had {creditsText(goodCredits)} or more, samples, or ground without footprints.</p>
	</>;
}

/** Makes the trail in reverse the stops that are left. */
export function WayBack({ trail, trip, left, disabled, go, cancel }: { trail: TrailFeed; trip: TripProgress; left: number; disabled: boolean; go: (stops: NewStop[]) => void; cancel: () => void }) {
	const all = wayBack(trail.steps, trip.place?.address, Infinity), stops = all.slice(0, mostStops);
	return <div className={styles.asked} ref={reveal}>
		{stops.length ? <p>{plural(stops.length, "stop")}, from <strong>{stops[0].name}</strong> back to <strong>{stops.at(-1)!.name}</strong>.{all.length > stops.length && ` The trail is longer. Press this again there for the rest.`}{left > 0 && ` They replace the ${plural(left, "stop")} that you have left.`}</p>
			: <p>There is no other system on the trail yet.</p>}
		<div className="controls">{stops.length > 0 && <Button disabled={disabled} onClick={() => go(stops)}>Go back this way</Button>}<Button look="quiet" onClick={cancel}>Cancel</Button></div>
	</div>;
}

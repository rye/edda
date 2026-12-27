// What a planned Grand Tour shows: what it could bring, how long it takes, and each stop with its jumps.
import { number } from "../../feeds";
import { arrival } from "../../places/names";
import { Ago, Badge, Button, CopyButton, Icon, type IconName } from "../../ui";
import type { Vec3 } from "../camera";
import { creditsText, playedText } from "./trail";
import {
	isGuess, jumpsText, jumpText, minutesText, padWarning, paceRows, placeName, spanText, taskReason, taskTitle, tourList, vecOf, worthText, type GrandTour, type Pad, type Task, type TourStop,
} from "./tour";
import { plural } from "./words";
import styles from "./panel.module.css";
import own from "./tour.module.css";

const taskIcons: Record<Task["what"], IconName> = { map: "globe", land: "plane-landing", find: "telescope", see: "eye" };

function Todo({ task, system }: { task: Task; system: string | null }) {
	const far = task.what !== "find" && !!task.arrival_ls && arrival(task.arrival_ls);
	return <li><Icon name={taskIcons[task.what]} />
		<span>{taskTitle(task, system)}<small>{taskReason(task)}{far && ` · ${far} from the star`}</small>{task.reported_at && <small>Last report <Ago time={task.reported_at} /></small>}</span>
		<span>{playedText(task.seconds.likely)}</span></li>;
}

function Jumps({ stop, fly }: { stop: TourStop; fly: (to: Vec3) => void }) {
	const { route, travel } = stop, title = `${jumpsText(stop)}${stop.jumps ? `, about ${playedText(travel.likely)}` : ""}`;
	if (!route?.length) return <small>{title}</small>;
	return <details className={own.jumps}><summary>{title}</summary><ol aria-label={`Jumps to ${placeName(stop)}`}>{route.map((jump, i) => <li key={i} data-fuel={jump.scoopable || undefined}>
		{jump.scoopable ? <Icon name="fuel" /> : <i />}
		<span><span className={styles.name}><button type="button" onClick={() => fly(vecOf(jump.position_ly))}>{placeName(jump)}</button><CopyButton text={placeName(jump)} /></span><small>{jumpText(jump)}</small></span>
	</li>)}</ol></details>;
}

export interface Edit { pin: (stop: TourStop) => void; drop: (stop: TourStop) => void; move: (stop: TourStop, by: 1 | -1) => void }

function Stop({ stop, at, last, pinned, edit, busy, pad, fly }: { stop: TourStop; at: number; last: number; pinned: boolean; edit: Edit; busy: boolean; pad?: Pad; fly: (to: Vec3) => void }) {
	const { role, sell_at, tasks, stay } = stop, name = placeName(stop), market = sell_at?.name ?? "a station", tight = role === "sell" && padWarning(sell_at?.largest_pad, pad);
	const change = (label: string, off: boolean, act: () => void) => <Button look="quiet" aria-label={`${label} ${name}`} aria-disabled={busy || off || undefined} onClick={() => { if (!busy && !off) act(); }}>{label}</Button>;
	return <li data-stop={role === "visit" ? stop.address : undefined}>
		<div className={styles.name}><button type="button" onClick={() => fly(vecOf(stop.position_ly))}>{at + 1}. {name}</button><CopyButton text={name} /></div>
		<Jumps stop={stop} fly={fly} />
		{role === "destination" && <p>Your destination.</p>}
		{role === "sell" && <ul className={own.tasks}><li><Icon name="coins" />
			<span>Sell your data at {market}<small>{[arrival(sell_at?.arrival_ls) && `${arrival(sell_at?.arrival_ls)} from the star`, sell_at?.largest_pad && `${sell_at.largest_pad} pads`].filter(Boolean).join(" · ")}</small><small>Last report <Ago time={sell_at?.updated_at} unknown="without a date" /></small></span>
			<span>{playedText(stay.likely)}</span></li></ul>}
		{tight && <p className={styles.warning}>{tight}</p>}
		{tasks.length > 0 && <ul className={own.tasks} aria-label={`What to do in ${name}`}>{tasks.map((task, i) => <Todo key={i} task={task} system={stop.name} />)}</ul>}
		{role === "visit" && <div className={own.edits}>
			<Button look="quiet" aria-pressed={pinned} aria-label={`Pin ${name}`} onClick={() => edit.pin(stop)}>{pinned ? "Pinned" : "Pin"}</Button>
			{change("Drop", false, () => edit.drop(stop))}{change("Earlier", at === 0, () => edit.move(stop, -1))}{change("Later", at === last, () => edit.move(stop, 1))}
		</div>}
	</li>;
}

function Pace({ tour }: { tour: GrandTour }) {
	return <details className={styles.more}><summary>How the time is worked out</summary>
		<table className={own.pace}><tbody>{paceRows(tour).map(({ name, title, value, source, isOwn }) => <tr key={name}>
			<th scope="row">{title}<small>{source}</small></th><td><strong>{value}</strong>{!isOwn && <Badge>Guess</Badge>}</td></tr>)}</tbody></table>
		<p className="readout">Your pace is the middle of what your journal shows, once it has ten of a kind. The range has the faster and the slower half of them. Stops for fuel, fights and breaks are not in it.</p>
	</details>;
}

/** What is wrong with the plan, or still open, the most important first. */
function notes(tour: GrandTour): string[] {
	const { is_best_so_far, is_plotted, is_over, is_full, is_history_known, end, stops, direct_jumps, budget_seconds, reserve_seconds, time } = tour, visits = stops.filter(({ role }) => role === "visit").length;
	return [
		is_over && (stops.some(({ pinned }) => pinned) ? "The stops that you pinned take more than you asked for." : "The way there alone takes more time than you have."),
		end === "nowhere_to_sell" && "No place to sell your data was found that fits into the time. This is the best plan without one, so keep your data safe until you find one.",
		end === "destination" && direct_jumps === null && visits > 0 && "The straight way could not be plotted in time. So nobody knows how many jumps the stops add, and it can be more than you allowed.",
		!is_plotted && "The search for some routes stopped early. Their jumps are estimates, and the game may need more.",
		is_full && `This is as many stops as one tour can have, and about ${playedText(budget_seconds! - reserve_seconds - time.likely)} are left. Plan the next tour where this one ends.`,
		!is_history_known && "Your journal can't be read right now. So the plan may lead to places that you know already, and its times are guesses.",
		is_best_so_far && "This is the best plan so far, because the time was up before every route was worked out. Plan again, or ask for less.",
	].filter(text => typeof text === "string");
}

/** Whether there can be more than was found. */
const isCutShort = ({ is_best_so_far, is_search_cut_short }: GrandTour) => is_best_so_far || is_search_cut_short;

/** What the plan is, in a line. */
export function tourStatus(tour: GrandTour): string {
	const { stops, jumps, direct_jumps, time, is_out_of_range, is_plotted, choices } = tour, visits = stops.filter(({ role }) => role === "visit").length;
	if (is_out_of_range) return "No route was found with this jump range.";
	if (!stops.length && isCutShort(tour)) return "The search stopped before it found a tour.";
	if (!visits && tour.end !== "destination") return choices ? "Nothing fits into that." : "Nothing new to do was found near there.";
	return [visits ? plural(visits, "stop") : "No stop is worth it", plural(jumps, "jump"), direct_jumps !== null && direct_jumps < jumps && `${is_plotted ? "" : "about "}${number(jumps - direct_jumps)} more than straight there`, `about ${playedText(time.likely)}`].filter(Boolean).join(" · ");
}

export function TourResult({ tour, pinned, edit, busy, pad, fly, show }: { tour: GrandTour; pinned: ReadonlySet<string>; edit: Edit; busy: boolean; /** The pad that the ship needs, if somebody knows. */ pad?: Pad; fly: (to: Vec3) => void; show: () => void }) {
	const { stops, budget_seconds, time, jumps, worth, is_out_of_range } = tour, brings = worthText(tour), isChance = !["credits", "sights"].includes(tour.look_for);
	if (!stops.length) return <p>{is_out_of_range ? `Nobody has reported a chain of systems that is close enough. Try a longer range or boosts, ${pinned.size ? "unpin a stop, " : ""}or go another way. Systems that nobody has reported can still be there.`
		: isCutShort(tour) ? "There was more to look at than one search can. Plan again, or ask for less."
		: budget_seconds !== null && tour.choices > 0 ? `${plural(tour.choices, "system")} nearby would have something to do, and none fits into ${minutesText(budget_seconds / 60)}. Give it more time, or allow more.`
		: "The public records have nothing here that you haven't done. Start somewhere else, or give it more time to get farther."}</p>;
	return <div className={busy ? own.old : undefined}>
		<dl className={styles.facts}>
			<div><dt>Time</dt><dd>{playedText(time.likely)} <small>{spanText(time)}</small></dd></div>
			<div><dt>Jumps</dt><dd>{number(jumps)}</dd></div>
			{worth.credits > 0 && <div><dt>Worth</dt><dd>{creditsText(worth.credits)} <small>an estimate</small></dd></div>}
		</dl>
		<p className="readout">{isGuess(tour) ? "Some of the time is a guess, because your journal has too little of it." : "The time is from your own pace."}{tour.reserve_seconds > 0 && ` Of the ${minutesText(budget_seconds! / 60)} that you have, ${playedText(tour.reserve_seconds)} are kept free for what goes wrong.`}</p>
		{brings.length > 0 && <p className={own.brings}><strong>{isChance ? "What you may find" : tour.look_for === "sights" ? "What you will see" : "What it brings"}</strong>{brings.join(", ")}.{isChance && <small>These are chances. That nobody reported a place doesn't mean that nobody was there.</small>}</p>}
		{notes(tour).map(note => <p key={note} className={styles.warning}>{note}</p>)}
		<div className={styles.heading}><h3>Stops in order</h3><Button look="quiet" onClick={show}>Show on the map</Button><CopyButton text={tourList(tour)} label="Copy all stops" /></div>
		<ol className={styles.stops} aria-label="Stops of the tour">{stops.map((stop, i) => <Stop key={`${stop.role} ${stop.address}`} stop={stop} at={i} last={stops.filter(({ role }) => role === "visit").length - 1}
			pinned={pinned.has(stop.address)} edit={edit} busy={busy} pad={pad} fly={fly} />)}</ol>
		<Pace tour={tour} />
	</div>;
}

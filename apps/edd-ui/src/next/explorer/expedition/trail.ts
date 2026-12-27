// What a trip is for, what its trail says, and the way back along it. DOM-free.
import { number } from "../../feeds";
import type { IconName } from "../../ui";
import type { Vec3 } from "../camera";
import { pointOf, type Aim, type Found, type NewStop, type TrailStep, type TripProgress, type TripStop, type TripSummary } from "./progress";
import { ly, plural } from "./words";

export const aims: readonly (readonly [Aim, title: string, note: string, IconName])[] = [
	["payday", "Payday", "Out and back for credits: scan and map what pays.", "coins"],
	["first_light", "First Light", "Be the first: unscanned systems and untouched ground.", "sun"],
	["scenic_route", "Scenic Route", "On the way somewhere, with stops worth the detour.", "route"],
	["survey", "Survey", "Fill gaps in the public records, stop by stop.", "clipboard-list"],
	["free", "Free flight", "No goal. Wander, and keep the trail.", "compass"],
];
const titles = new Map(aims.map(([aim, title]) => [aim, title]));
export const aimTitle = (aim: Aim) => titles.get(aim) ?? "Expedition";

const compact = new Intl.NumberFormat("en", { notation: "compact", maximumFractionDigits: 1 });
/** "13M Cr". Everything that has a value here is an estimate, so nobody needs the last digit. */
export const creditsText = (value: number) => `${compact.format(value)} Cr`;

/** "1 h 5 min" */
export function playedText(seconds: number) {
	const minutes = Math.floor(seconds / 60), hours = Math.floor(minutes / 60);
	return minutes < 1 ? "under a minute" : [hours && `${number(hours)} h`, minutes % 60 && `${minutes % 60} min`].filter(Boolean).join(" ");
}

/** What was found in one place, or on a whole leg. */
export function foundText({ body_count, bodies, undiscovered, mapped, unmapped, footfalls, untrodden, samples }: Partial<Omit<Found, "samples">> & { body_count?: number; samples?: number }): string[] {
	const said = (count: number | undefined, words: string) => count ? ` (${number(count)} ${words})` : "";
	return [
		bodies ? `${body_count === undefined ? plural(bodies, "body", "bodies") : `${number(bodies)} of ${plural(body_count, "body", "bodies")}`} scanned${said(undiscovered, "undiscovered")}` : body_count !== undefined && `honked, ${plural(body_count, "body", "bodies")}`,
		mapped && `${plural(mapped, "planet")} mapped${said(unmapped, "not mapped before")}`,
		footfalls && `walked on ${plural(footfalls, "body", "bodies")}${said(untrodden, "without footprints before")}`,
		samples && plural(samples, "sample"),
	].filter(text => typeof text === "string");
}
export const stepText = (step: TrailStep) => foundText({ ...step, samples: step.samples?.length });

/** Worth a mark on the map: it paid, it has life, or nobody had walked there. */
export const goodCredits = 1_000_000;
export const isGood = ({ credits, samples, untrodden }: TrailStep) => (credits ?? 0) >= goodCredits || !!samples?.length || !!untrodden;

/** "Payday, 14 jumps, about 12M Cr" */
export const legText = ({ aim, jumps, credits }: Pick<Found, "jumps" | "credits"> & { aim: Aim }) =>
	[aimTitle(aim), plural(jumps, "jump"), credits !== null && `about ${creditsText(credits)}`].filter(Boolean).join(", ");

export const tripTitle = ({ first_stop, last_stop, aims }: TripSummary) => first_stop && last_stop
	? first_stop === last_stop ? first_stop : `${first_stop} to ${last_stop}` : aims.map(aimTitle).join(", then ");

/**
 * The systems from where the commander is back to the start. What they flew out and back again is left out, so on the
 * way back it goes on toward the start, and never out again. Each system comes once.
 */
export function wayBack(steps: readonly TrailStep[], here: string | undefined, most: number): NewStop[] {
	const way: TrailStep[] = [], places = new Map<string, number>();
	for (const step of steps) {
		const before = places.get(step.address);
		if (before === undefined) places.set(step.address, way.push(step) - 1);
		else for (const { address } of way.splice(before + 1)) places.delete(address);
	}
	const stops: NewStop[] = [];
	for (const { address, name, position_ly } of way.reverse()) {
		if (stops.length === most) break;
		if (address === here || !position_ly) continue;
		stops.push({ kind: "waypoint", address, name: name ?? `System ${address}`, position_ly: [position_ly[0], position_ly[1], position_ly[2]] });
	}
	return stops;
}

/** What is still to be done at a stop. */
export function todoText(stop: TripStop): string {
	const { kind, note, status, observed } = stop;
	if (kind === "fuel") return "Fill up your tank here.";
	if (kind === "return") return "The end of the trip.";
	if (kind === "waypoint") return note ? `${note}.` : "Just fly there.";
	if (status === "planned" || status === "plotted") return `Honk, then find every body.${note ? ` Planned for: ${note}.` : ""}`;
	if (status === "visited") return "You were here. Honk, then find every body.";
	const left = observed?.bodies_not_found;
	return left ? `Honked. ${plural(left, "body", "bodies")} left to find.` : "Honked. Some bodies are left to find.";
}

/** How far a stop is from where the commander was last. */
export function awayText({ place }: Pick<TripProgress, "place">, { address, position_ly }: TripStop): string | undefined {
	if (!place) return;
	if (place.address === address) return "You are here";
	const from = pointOf(place.position_ly), to = pointOf(position_ly) as Vec3;
	return from && `${ly(Math.hypot(to.x - from.x, to.y - from.y, to.z - from.z))} away`;
}

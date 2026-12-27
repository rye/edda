// What the panel says about a trip. Jumps are always the fewest that the distance allows. DOM-free.
import { number } from "../../feeds";
import { classWords } from "../../places/names";
import { fuelAt, noFinds, type Finds, type Lead, type Place } from "./leads";
import type { Leg, Rules, Skipped, SkipReason } from "./planner";

export const plural = (count: number, one: string, many = `${one}s`) => `${number(count)} ${count === 1 ? one : many}`;
export const ly = (value: number) => `${number(value, 1)} ly`;
export const pointsText = (points: number) => `${number(points, 2)} ${points === 1 ? "point" : "points"}`;
export const nameOf = ({ name, address }: Place) => name ?? (address ? `System ${address}` : "an unnamed system");
/** One jump is a matter of distance. More need systems on the way, which nobody looked for. */
export const jumpsText = (jumps: number) => jumps > 1 ? `at least ${number(jumps)} jumps` : plural(jumps, "jump");

export function findsText({ bodies, noTotal, details, unmapped, footfalls }: Finds): string[] {
	return [
		bodies && `${plural(bodies, "body", "bodies")} missing from the records`,
		noTotal && "no record of how many bodies there are",
		details && `${plural(details, "known body", "known bodies")} without a class or a full scan`,
		unmapped && `${plural(unmapped, "planet")} reported as unmapped`,
		footfalls && `${plural(footfalls, "landable body", "landable bodies")} without a reported footfall`,
	].filter(text => typeof text === "string");
}

/** All that the stops of a trip could add. */
export function yieldOf(leads: readonly Lead[]) {
	const sum = { ...noFinds, noTotal: 0 };
	for (const { finds } of leads) {
		sum.bodies += finds.bodies;
		sum.noTotal += Number(finds.noTotal);
		sum.details += finds.details;
		sum.unmapped += finds.unmapped;
		sum.footfalls += finds.footfalls;
	}
	return sum;
}

export function fuelText(place: Place): string {
	const fuel = fuelAt(place);
	if (fuel === "unknown") return "Star class unknown, not counted as fuel";
	return `${classWords({ kind: "star", class: place.star! })}, ${fuel === "yes" ? "gives fuel" : "no fuel"}`;
}

export const legText = ({ jumps, distanceLy }: Leg) => jumps ? `${jumpsText(jumps)[0].toUpperCase()}${jumpsText(jumps).slice(1)} · ${ly(distanceLy)} in a straight line` : "You start here";

/** The systems of a trip in their order, for a list outside of the dashboard. */
export const listText = (legs: readonly Leg[]) => legs.map(({ to }) => nameOf(to)).join("\n");

const reasons: Record<SkipReason, (skipped: Skipped, rules: Rules) => string> = {
	far: ({ jumps }, { back, mostJumps }) => `Too far: at least ${plural(jumps, "jump")}${back ? " there and back" : ""}, and ${number(mostJumps)} are allowed`,
	fuel: (_, { refuel }) => refuel === "none" ? "One tank does not last that far" : "No known fuel in time on the way there",
	return: () => "It can be reached, but there is no known way back to the start",
	poor: ({ jumps }) => `Not worth at least ${plural(jumps, "more jump")}`,
	jumps: ({ jumps }) => `Needs at least ${plural(jumps, "more jump")} than the better stops leave`,
	stops: () => "Better stops use up the number of stops",
	order: () => "With the other stops, known fuel would run out",
	unchecked: () => "Not tried before the calculation stopped",
};
export const skipText = (skipped: Skipped, rules: Rules) => reasons[skipped.reason](skipped, rules);
export const skipTitles: Record<SkipReason, string> = {
	far: "too far", fuel: "no known fuel in time", return: "no known way back", poor: "not worth the detour", jumps: "out of jumps", stops: "out of stops", order: "no fuel with the other stops", unchecked: "not tried",
};

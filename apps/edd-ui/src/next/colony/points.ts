/** Construction points: what each step costs and gives, and which is the first that can't be paid. */
import { canBeFirst, isPort, type Building, type Points } from "./buildings";

/**
 * What a port costs that isn't the first in the system. The first two of tier 2 or 3 cost the
 * plain price. Each further one costs more, whichever of the two tiers came before.
 */
export function portCost(tier: 2 | 3, before: number): Points {
	const further = Math.max(0, before - 1);
	return tier === 2 ? { two: 3 + Math.trunc(2.25 * further), three: 0 } : { two: 0, three: 6 * (1 + further) };
}

export interface Entry {
	id: string;
	/** Whether this port claimed the system. Points don't pay for it. */
	first: boolean;
	/** Whether the system has its first port without this step and those after it. */
	claimed: boolean;
	cost: Points;
	gives: Points;
	/** What is left after the cost and, once it is finished, with what it gives. */
	left: Points;
	/** What is missing to start it, if there isn't enough. */
	missing?: Points;
}
export interface Ledger { entries: Entry[]; /** After the last step. */ left: Points; /** The first step that can't be paid. */ stuck?: Entry }

const nothing: Points = { two: 0, three: 0 };
const larger = (building: Building) => isPort(building) && building.tier > 1;

export interface Counted { id: string; building: Building; /** Whether it is there already, or under construction. */ stands?: boolean }
/** What is known to be in the system without being a step. Undefined for a construction site whose building nobody named. */
export type Outside = readonly (Building | undefined)[];
/**
 * The port that claimed the system. What stands came before what is planned. Which of several was
 * first is unknown, so it is the first in the list that can be. Undefined if it isn't a step.
 */
export function firstPort<Step extends Counted>(steps: readonly Step[], outside: Outside = []): Step | undefined {
	const standing = steps.filter(({ building, stands }) => stands && isPort(building));
	return standing.find(({ building }) => canBeFirst(building)) ?? standing[0] ?? (outside.length ? undefined : steps.find(({ building }) => isPort(building)));
}

/**
 * Goes through the steps in order. A step costs its points when it starts and gives others when it
 * is finished, so each one here waits for those before it. `start` is what the player has from
 * things that aren't listed. What stands was paid for, so it never lacks anything.
 */
export function ledger(steps: readonly Counted[], start: Points = nothing, outside: Outside = []): Ledger {
	const primary = firstPort(steps, outside);
	// If the first port isn't a step, it is one of those outside. A large one only if all are, which keeps the price on the careful side.
	const elsewhere = outside.filter(building => building && larger(building)).length;
	let left = start, ports = elsewhere - Number(!primary && elsewhere > 0 && elsewhere === outside.length), stuck: Entry | undefined;
	let claimed = outside.length > 0 || Boolean(primary?.stands);
	const entries = steps.map((step): Entry => {
		const { building, id } = step, first = step === primary;
		const cost = first ? nothing : larger(building) ? portCost(building.tier as 2 | 3, ports++) : building.cost;
		const short = { two: Math.max(0, cost.two - left.two), three: Math.max(0, cost.three - left.three) };
		// A step that can't be paid takes what is there, so that later ones are judged as if it had been paid.
		left = { two: Math.max(0, left.two - cost.two) + building.gives.two, three: Math.max(0, left.three - cost.three) + building.gives.three };
		const entry: Entry = { id, first, claimed, cost, gives: building.gives, left, ...(!step.stands && (short.two > 0 || short.three > 0) && { missing: short }) };
		claimed ||= isPort(building);
		if (entry.missing) stuck ??= entry;
		return entry;
	});
	return { entries, left, stuck };
}

const kinds = [["two", 2], ["three", 3]] as const;
/** "2 tier 2 points and 1 tier 3 point", or undefined for none. */
export function pointsText(points: Points) {
	return kinds.flatMap(([key, tier]) => points[key] ? [`${points[key]} tier ${tier} point${points[key] === 1 ? "" : "s"}`] : []).join(" and ") || undefined;
}

/** Construction points: what each step costs and gives, and which is the first that can't be paid. */
import { isPort, type Building, type Points } from "./buildings";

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
	cost: Points;
	gives: Points;
	/** What is left after the cost and, once it is finished, with what it gives. */
	left: Points;
	/** What is missing to start it, if there isn't enough. */
	missing?: Points;
}
export interface Ledger { entries: Entry[]; /** After the last step. */ left: Points; /** The first step that can't be paid. */ stuck?: Entry }

const nothing: Points = { two: 0, three: 0 };
const larger = ({ building }: { building: Building }) => isPort(building) && building.tier > 1;

/**
 * Goes through the steps in order. A step costs its points when it starts and gives others when it
 * is finished, so each one here waits for those before it. `start` is what the player has from
 * things that aren't listed.
 */
export function ledger(steps: readonly { id: string; building: Building }[], start: Points = nothing): Ledger {
	let left = start, ports = 0, stuck: Entry | undefined;
	const primary = steps.find(({ building }) => isPort(building))?.id;
	const entries = steps.map((step): Entry => {
		const { building, id } = step, first = id === primary;
		const cost = first ? nothing : larger(step) ? portCost(building.tier as 2 | 3, ports++) : building.cost;
		const short = { two: Math.max(0, cost.two - left.two), three: Math.max(0, cost.three - left.three) };
		// A step that can't be paid takes what is there, so that later ones are judged as if it had been paid.
		left = { two: Math.max(0, left.two - cost.two) + building.gives.two, three: Math.max(0, left.three - cost.three) + building.gives.three };
		const entry: Entry = { id, first, cost, gives: building.gives, left, ...((short.two > 0 || short.three > 0) && { missing: short }) };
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

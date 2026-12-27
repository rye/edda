// Orders known survey targets into a trip. Bounded, deterministic and DOM-free.
// docs/EXPEDITION-PLANNER.md says what the numbers mean and what they leave out.
import { distance, fuelAt, pointsOf, type Lead, type Place } from "./leads";

/**
 * Where a ship can take fuel. `known`: only at stops whose star is known to give it.
 * `assumed`: also somewhere on the way of a leg with several jumps, which nobody checked.
 */
export type Refuel = "known" | "assumed" | "none";
export interface Rules {
	/** Longest jump, in light-years. */
	rangeLy: number;
	/** Jumps on one full tank. Each counts as one of the longest. */
	tankJumps: number;
	refuel: Refuel;
	/** The trip must end where it began. */
	back: boolean;
	mostJumps: number;
	mostStops: number;
}

/** Each jump has to earn this many points, or a detour is not worth it. */
export const jumpPrice = 1;
/** Partial trips that go on to the next stop. */
const width = 48;
/** Legs that may be tried in all. It takes well under a second. */
export const usualBudget = 12_000_000;
const rounds = 12;

export interface Leg {
	to: Place;
	kind: "lead" | "fuel" | "return";
	/** Set for a stop with something to survey. */
	lead?: Lead;
	/** In a straight line. */
	distanceLy: number;
	/** At least so many jumps. One of 0 starts right there. */
	jumps: number;
	/** The leg is longer than one jump, so it needs systems on the way that were not looked for. */
	unverified: boolean;
	/** Jumps since the last fuel on arrival, at least. */
	sinceFuel: number;
	/** Within the limits only if there is fuel somewhere on the way. */
	assumesFuel: boolean;
	/** Jumps that the trip would save without this stop, at least. */
	detour: number;
}
export interface Itinerary {
	legs: Leg[];
	leads: Lead[];
	jumps: number;
	distanceLy: number;
	points: number;
	/** From the last stop to the start, for a trip that ends elsewhere. */
	home?: { distanceLy: number; jumps: number };
}
export type SkipReason =
	/** Even alone, it takes more jumps than allowed. */
	| "far"
	/** Even alone, there is not enough known fuel on the way there. */
	| "fuel"
	/** It can be reached, but not left for the start again. */
	| "return"
	/** The detour costs more jumps than it earns points. */
	| "poor"
	/** Better stops use up the jumps. */
	| "jumps"
	| "stops"
	/** With the other stops, it would run out of known fuel. */
	| "order"
	/** The search ended before it was tried. */
	| "unchecked";
export interface Skipped {
	lead: Lead;
	reason: SkipReason;
	/** Jumps that it would add, or that it takes alone for `far`. At least. */
	jumps: number;
}
export interface Expedition {
	/** Undefined if no stop can be reached within the rules. */
	itinerary?: Itinerary;
	/** A return was asked for, and only a trip without one was found. */
	missingReturn: boolean;
	skipped: Skipped[];
	/** The search used up its budget, so there may be a better trip. */
	stopped: boolean;
}

/** Fewest jumps between two places. It is only that: the way can need more. */
export const leastJumps = (ly: number, rangeLy: number) => ly < 0.01 ? 0 : Math.max(1, Math.ceil(ly / rangeLy - 1e-9));

const byAddress = (a: string, b: string) => a.length - b.length || (a < b ? -1 : a > b ? 1 : 0);

interface Hop { jumps: number; ly: number; since: number; assumes: boolean }
interface State {
	at: Place;
	/** Jumps since the last fuel, with none at a star that gives it. */
	since: number;
	jumps: number;
	ly: number;
	points: number;
	/** Of the leads, as positions in their list. */
	order: readonly number[];
	legs: readonly Leg[];
}

export function planExpedition(start: Place, leads: readonly Lead[], stations: readonly Place[], rules: Rules, budget = usualBudget): Expedition {
	const { rangeLy, tankJumps, refuel, mostJumps, mostStops } = rules;
	// The answer must not depend on the order in which a search found them.
	const targets = [...leads].sort((a, b) => byAddress(a.address, b.address));
	const points = targets.map(({ finds }) => pointsOf(finds));
	const own = new Set(targets.map(({ address }) => address));
	const pumps = refuel === "none" ? [] : stations.filter(place => fuelAt(place) === "yes" && !own.has(place.address!))
		.sort((a, b) => byAddress(a.address!, b.address!));
	const fills = (place: Place) => refuel !== "none" && fuelAt(place) === "yes";
	let work = 0;
	const spent = () => work >= budget;

	const hop = (from: Place, to: Place, since: number): Hop | undefined => {
		work++;
		const ly = distance(from.position, to.position), jumps = leastJumps(ly, rangeLy);
		if (since + jumps <= tankJumps) return { jumps, ly, since: since + jumps, assumes: false };
		// With fuel at the last system before the end, one jump is left to pay for.
		if (refuel === "assumed" && jumps > 1) return { jumps, ly, since: 1, assumes: true };
	};
	/** From each fuel stop, the way to a place with the fewest jumps, over others if it has to be. */
	const chains = new Map<Place, { jumps: Float64Array; ly: Float64Array; next: Int32Array }>();
	const chainsTo = (to: Place) => {
		const known = chains.get(to);
		if (known) return known;
		const jumps = new Float64Array(pumps.length).fill(Infinity), ly = new Float64Array(pumps.length).fill(Infinity);
		const next = new Int32Array(pumps.length).fill(-1), done = new Uint8Array(pumps.length);
		pumps.forEach((pump, i) => {
			const last = hop(pump, to, 0);
			if (last && !last.assumes && last.jumps) [jumps[i], ly[i]] = [last.jumps, last.ly];
		});
		for (;;) {
			let near = -1;
			for (let i = 0; i < pumps.length; i++) if (!done[i] && jumps[i] < Infinity && (near < 0 || jumps[i] < jumps[near] || jumps[i] === jumps[near] && ly[i] < ly[near])) near = i;
			if (near < 0) break;
			done[near] = 1;
			for (let i = 0; i < pumps.length; i++) {
				if (done[i]) continue;
				const step = hop(pumps[i], pumps[near], 0);
				if (!step || step.assumes) continue;
				const total = jumps[near] + step.jumps, far = ly[near] + step.ly;
				if (total < jumps[i] || total === jumps[i] && far < ly[i]) [jumps[i], ly[i], next[i]] = [total, far, near];
			}
		}
		const found = { jumps, ly, next };
		chains.set(to, found);
		return found;
	};
	/** The shortest way over known fuel stops. The same few questions come up again and again. */
	const detours = new Map<string, readonly (readonly [to: Place, hop: Hop])[] | undefined>();
	const names = new Map<Place, number>();
	const numberOf = (place: Place) => names.get(place) ?? (names.set(place, names.size), names.size - 1);
	const viaFuel = (from: Place, to: Place, since: number) => {
		const key = `${numberOf(from)} ${numberOf(to)} ${since}`;
		if (detours.has(key)) return detours.get(key);
		const { jumps, ly, next } = chainsTo(to);
		let best = -1, start: Hop | undefined, total = Infinity, far = Infinity;
		pumps.forEach((pump, i) => {
			const first = jumps[i] < Infinity ? hop(from, pump, since) : undefined;
			if (!first || first.assumes || !first.jumps) return;
			const sum = first.jumps + jumps[i], length = first.ly + ly[i];
			if (sum < total || sum === total && length < far) [best, start, total, far] = [i, first, sum, length];
		});
		const way: (readonly [Place, Hop])[] = [];
		if (start) {
			way.push([pumps[best], start]);
			for (let at = best; at >= 0; at = next[at]) {
				const after = next[at] < 0 ? to : pumps[next[at]];
				way.push([after, hop(pumps[at], after, 0)!]);
			}
		}
		const found = way.length ? way : undefined;
		detours.set(key, found);
		return found;
	};

	const legOf = (kind: Leg["kind"], to: Place, { jumps, ly, since, assumes }: Hop, lead?: Lead): Leg =>
		({ to, kind, lead, distanceLy: ly, jumps, unverified: jumps > 1, sinceFuel: since, assumesFuel: assumes, detour: 0 });
	/** The ways to go on: straight there, and over known fuel stops if there is no other way or the tank would be low after it. */
	const ways = (state: State, to: Place, kind: "lead" | "return", most: number): State[] => {
		const lead = kind === "lead" ? to as Lead : undefined;
		const after = (legs: readonly (readonly [Leg["kind"], Place, Hop])[]): State => {
			const last = legs.at(-1)![2];
			return {
				at: to, since: fills(to) ? 0 : last.since, points: state.points, order: state.order,
				jumps: legs.reduce((sum, [, , { jumps }]) => sum + jumps, state.jumps), ly: legs.reduce((sum, [, , { ly }]) => sum + ly, state.ly),
				legs: [...state.legs, ...legs.map(([kind, to, hop]) => legOf(kind, to, hop, kind === "lead" ? lead : undefined))],
			};
		};
		const found: State[] = [];
		const straight = hop(state.at, to, state.since);
		if (straight && state.jumps + straight.jumps <= most) found.push(after([[kind, to, straight]]));
		if (pumps.length && (!straight || kind === "lead" && !fills(to) && 2 * straight.since > tankJumps)) {
			const via = viaFuel(state.at, to, state.since);
			if (via && via.reduce((sum, [, { jumps }]) => sum + jumps, state.jumps) <= most) found.push(after(via.map(([place, hop], i) => [i < via.length - 1 ? "fuel" : kind, place, hop] as const)));
		}
		return found;
	};
	const visit = (state: State, index: number, back: boolean): State[] => {
		const target = targets[index];
		// Whatever comes after, the way home takes at least this much.
		const home = back ? leastJumps(distance(target.position, start.position), rangeLy) : 0;
		return ways(state, target, "lead", mostJumps - home).map(next => ({ ...next, points: next.points + points[index], order: [...state.order, index] }));
	};
	const net = ({ points, jumps }: State) => points - jumpPrice * jumps;
	/** Best first. Equal trips are told apart by jumps, light-years, stops and at last by the addresses in their order. */
	const compare = (a: State, b: State) => net(b) - net(a) || a.jumps - b.jumps || (Math.abs(a.ly - b.ly) > 1e-6 ? a.ly - b.ly : 0) || a.order.length - b.order.length
		|| a.order.reduce((order, index, i) => order || index - b.order[i], 0) || a.legs.length - b.legs.length;
	const finish = (state: State, back: boolean) => back ? ways(state, start, "return", mostJumps).sort(compare)[0] : state;

	const first: State = { at: start, since: 0, jumps: 0, ly: 0, points: 0, order: [], legs: [] };
	/** The best trip with exactly these stops in this order. */
	const follow = (order: readonly number[], back: boolean) => {
		let states = [first];
		for (const index of order) states = states.flatMap(state => visit(state, index, back)).sort(compare).slice(0, 4);
		return states.map(state => finish(state, back)).filter(state => state !== undefined).sort(compare)[0];
	};

	const search = (back: boolean): State | undefined => {
		let best: State | undefined;
		const consider = (state?: State) => { if (state && (!best || compare(state, best) < 0)) best = state; };
		let layer = [first];
		for (let stops = 0; stops < mostStops && layer.length && !spent(); stops++) {
			/** Trips with the same stops that end at the same one with as much fuel are the same to what follows. */
			const next = new Map<string, State>();
			for (const state of layer) for (let index = 0; index < targets.length && !spent(); index++) {
				if (state.order.includes(index)) continue;
				for (const found of visit(state, index, back)) {
					const key = `${[...found.order].sort((a, b) => a - b).join()} ${index} ${found.since}`, other = next.get(key);
					if (!other || compare(found, other) < 0) next.set(key, found);
				}
			}
			layer = [...next.values()].sort(compare).slice(0, width);
			for (const state of layer) consider(finish(state, back));
		}
		// Put in what the search passed over, as long as that helps.
		for (let round = 0; best && best.order.length < mostStops && round < rounds && !spent(); round++) {
			const from: State = best;
			for (let index = 0; index < targets.length; index++) {
				if (from.order.includes(index)) continue;
				for (let place = 0; place <= from.order.length && !spent(); place++) consider(follow(from.order.toSpliced(place, 0, index), back));
			}
			if (best === from) break;
		}
		return best;
	};

	let back = rules.back, best = search(back);
	const missingReturn = back && !best;
	if (missingReturn) best = search(back = false);
	const stopped = spent();

	const between = (from: Place, to: Place) => leastJumps(distance(from.position, to.position), rangeLy);
	const itinerary = best && finished(best);
	function finished({ legs, order, jumps, ly, points }: State): Itinerary {
		const places = [start, ...legs.map(({ to }) => to)], last = places.at(-1)!;
		const homeLy = distance(last.position, start.position);
		return {
			leads: order.map(index => targets[index]), jumps, distanceLy: ly, points,
			legs: legs.map((leg, i) => ({ ...leg, detour: Math.max(0, leg.jumps + (places[i + 2] ? legs[i + 1].jumps - between(places[i], places[i + 2]) : 0)) })),
			...!back && { home: { distanceLy: homeLy, jumps: leastJumps(homeLy, rangeLy) } },
		};
	}

	const skipped = targets.flatMap((lead, index): Skipped[] => {
		if (best?.order.includes(index)) return [];
		const there = between(start, lead), alone = there * (rules.back ? 2 : 1);
		if (alone > mostJumps) return [{ lead, reason: "far", jumps: alone }];
		// Without a best trip nothing can be reached. If the budget ended the search, that says nothing about this one.
		const solo = follow([index], rules.back);
		if (!solo) return [{ lead, reason: rules.back && follow([index], false) ? "return" : "fuel", jumps: alone }];
		if (!best) return [{ lead, reason: "unchecked", jumps: alone }];
		const stops = [start, ...best.order.map(i => targets[i]), ...back ? [start] : []];
		const jumps = Math.min(...stops.map((stop, i) => between(stop, lead) + (stops[i + 1] ? between(lead, stops[i + 1]) - between(stop, stops[i + 1]) : back ? Infinity : 0)));
		const added = Math.max(0, jumps);
		const reason = points[index] <= added * jumpPrice ? "poor" : best.order.length >= mostStops ? "stops"
			: best.jumps + added > mostJumps ? "jumps" : stopped ? "unchecked" : "order";
		return [{ lead, reason, jumps: added }];
	}).sort((a, b) => pointsOf(b.lead.finds) - pointsOf(a.lead.finds) || a.jumps - b.jumps || byAddress(a.lead.address, b.lead.address));
	return { itinerary, missingReturn: missingReturn && !!itinerary, skipped, stopped };
}

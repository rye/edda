/**
 * A system as the orrery and the map show it: the record of
 * `/v1/galaxy/system/{address}` in the order of its orbits, with short names, and
 * with the stations and moons of each body.
 */
import { hasSize, isRing, pictureOf, type Look, type RingLook } from "./looks";
import { withHosts, type Guess } from "./hosts";
import { lightsOf, type Lights } from "./lights";
import { ageAt, buildOrrery, KNOWN_DAYS, type OrbitBody, type Orrery } from "./orbits";

export type Ring = {
	/** Belts of a star have ordinals from 101, but only if a letter in their name says which one it is. */
	ordinal: number;
	name?: string | null;
	class?: string | null;
	inner_radius_km?: number | null;
	outer_radius_km?: number | null;
	/** Millions of tons. */
	mass_mt?: number | null;
};
export type Signal = { name: string; count?: number | null; ring?: number | null };
export type SystemBody = OrbitBody & {
	name?: string | null;
	class?: string | null;
	subclass?: number | null;
	luminosity?: string | null;
	radius_km?: number | null;
	arrival_ls?: number | null;
	gravity_g?: number | null;
	temperature_k?: number | null;
	atmosphere?: string | null;
	pressure_atm?: number | null;
	gas_helium_pct?: number | null;
	rotation_days?: number | null;
	volcanism?: string | null;
	terraforming?: string | null;
	landable?: boolean | null;
	scanned_at?: string | null;
	rings?: readonly Ring[] | null;
	signals?: readonly Signal[] | null;
};
export type SystemStation = {
	id: string;
	name?: string | null;
	type?: string | null;
	arrival_ls?: number | null;
	body_id?: number | null;
	latitude_deg?: number | null;
	longitude_deg?: number | null;
	services?: string[] | null;
	/** When somebody was that far from the arrival star. */
	docked_at?: string | null;
	/** Set if its body is worked out and not reported. */
	guess?: Guess;
};
export type OrreryRecord = {
	address: string;
	name: string;
	body_count?: number | null;
	bodies?: readonly SystemBody[] | null;
	stations?: readonly SystemStation[] | null;
	/** How many stations there are, if the list has only the first ones. */
	known_stations?: number | null;
	/** Of all bodies and stations together. */
	population?: number | null;
};

export type Entry = {
	readonly index: number;
	readonly body: SystemBody;
	/** Without the name of the system, such as `3 a`. The full name if it has its own. */
	readonly name: string;
	readonly fullName: string;
	readonly kind: "star" | "planet" | "barycenter" | "unknown";
	/** Around a planet, however far down. */
	readonly moon: boolean;
	/** What orbits it directly, nearest first. */
	readonly children: readonly number[];
	readonly stations: readonly SystemStation[];
	/** Rings, without the belts of a star. */
	readonly rings: readonly Ring[];
	readonly belts: readonly Ring[];
	/** What it looks like, and each of its rings. */
	readonly look: Look;
	readonly ringLooks: readonly RingLook[];
	/** On its night side. */
	readonly lights?: Lights;
	/** For the barycenter of two stars: both of them, the heavier one first. Each can be the barycenter of another pair. */
	readonly pair?: readonly [number, number];
};

export type SystemModel = {
	readonly name: string;
	readonly address: string;
	readonly orrery: Orrery<SystemBody>;
	/** One for every node of `orrery`, at the same place. */
	readonly entries: readonly Entry[];
	/** Places of the stars, planets and moons in the order of a tour: outward, with the moons after their planet. */
	readonly order: readonly number[];
	/** The same, with each pair of stars before the two. */
	readonly tour: readonly number[];
	/** The star where ships arrive, which is that on the galaxy map, or the first body if nobody reported which one it is. -1 without any. */
	readonly main: number;
	/** Those without a body, because nobody reported it and it can't be worked out. */
	readonly freeStations: readonly SystemStation[];
	/** Whether any orbit is known well enough to draw. */
	readonly drawable: boolean;
	/** How many stars, planets and moons have no orbit to draw. */
	readonly withoutOrbit: number;
	/** How many have an orbit, but an unknown place on it. */
	readonly withoutPlace: number;
};

const kindOf = (body: SystemBody): Entry["kind"] =>
	body.kind === "star" || body.kind === "planet" || body.kind === "barycenter" ? body.kind : "unknown";

/** The name of a body without that of its system. The main star of a system often has the same name. */
export function shortName(name: string, system: string) {
	if (name.length > system.length + 1 && name.toLowerCase().startsWith(`${system.toLowerCase()} `)) return name.slice(system.length + 1);
	return name;
}

/** Such as `A + B`, and `AB + C` for a pair with a third star. */
function pairName(entries: readonly Entry[], pair: readonly [number, number]) {
	const inner = (index: number): string => {
		const { pair, name } = entries[index]!;
		if (!pair) return name;
		const names = pair.map(inner);
		return names.every(part => /^[A-Z]+$/.test(part)) ? names.join("") : names.join(" + ");
	};
	return pair.map(inner).join(" + ");
}

export function readSystem(record: OrreryRecord): SystemModel {
	const orrery = buildOrrery(record.bodies ?? []);
	const { nodes, indexOf } = orrery;
	const children: number[][] = nodes.map(() => []);
	for (const [index, node] of nodes.entries()) if (node.parent >= 0) children[node.parent]!.push(index);
	const reach = (index: number) => {
		const { semiMajorAxis, body } = nodes[index]!;
		return Number.isFinite(semiMajorAxis) ? semiMajorAxis : (body.arrival_ls ?? Infinity) / lightSecondsPerAu;
	};
	for (const list of children) list.sort((a, b) => reach(a) - reach(b) || nodes[a]!.body.body_id - nodes[b]!.body.body_id);
	const stations = new Map<number, SystemStation[]>();
	const freeStations: SystemStation[] = [];
	for (const station of withHosts(record.stations ?? [], orrery)) {
		const at = station.body_id == null ? undefined : indexOf.get(station.body_id);
		if (at === undefined) freeStations.push(station);
		else stations.set(at, [...stations.get(at) ?? [], station]);
	}
	const entries: { -readonly [Key in keyof Entry]: Entry[Key] }[] = [];
	for (const [index, node] of nodes.entries()) {
		const { body } = node;
		const kind = kindOf(body);
		const parent = entries[node.parent];
		const fullName = body.name ?? (kind === "barycenter" ? "Barycenter" : `Body ${body.body_id}`);
		const rings = (body.rings ?? []).filter(isRing);
		entries.push({
			index, body, kind, fullName, name: shortName(fullName, record.name),
			// A pair of planets has a barycenter in between, and is not a moon for that.
			moon: !!parent && (parent.kind === "planet" || parent.kind === "unknown" || parent.moon),
			children: children[index]!, stations: stations.get(index) ?? [],
			lights: lightsOf(body, stations.get(index) ?? [], record.population),
			rings, belts: (body.rings ?? []).filter(ring => hasSize(ring) && !isRing(ring)),
			// Only what somebody sees is worked out.
			get look() { return pictureOf(body, record.address).look; },
			get ringLooks() { return pictureOf(body, record.address).rings!; },
		});
	}
	// What orbits something comes after it, so the innermost pairs are first here.
	const starry = nodes.map(() => false);
	for (let index = nodes.length - 1; index >= 0; index--) {
		const entry = entries[index]!;
		starry[index] = entry.kind === "star" || entry.kind === "barycenter" && entry.children.some(child => starry[child]);
		if (entry.kind !== "barycenter") continue;
		const stars = entry.children.filter(child => starry[child]), paired = stars.filter(child => nodes[child]!.partner >= 0);
		const [one, other, more] = paired.length === 2 ? paired : stars;
		if (one === undefined || other === undefined || more !== undefined) continue;
		entry.pair = [one, other];
		if (!entry.body.name) {
			entry.name = pairName(entries, entry.pair);
			entry.fullName = /^[A-Z]+ \+ [A-Z]+$/.test(entry.name) ? `${record.name} ${entry.name}` : entry.name;
		}
	}
	const order: number[] = [], tour: number[] = [];
	const visit = (index: number) => {
		if (entries[index]!.kind !== "barycenter") order.push(index);
		if (entries[index]!.kind !== "barycenter" || entries[index]!.pair) tour.push(index);
		children[index]!.forEach(visit);
	};
	// What is in the middle first, and then whatever nobody can place.
	nodes.forEach((node, index) => { if (node.parent < 0) visit(index); });
	const main = entries.find(({ body, kind }) => kind === "star" && body.main_star)?.index ?? order[0] ?? -1;
	const visible = order.filter(index => index !== orrery.root);
	return {
		name: record.name, address: record.address, orrery, entries, order, tour, freeStations, main,
		drawable: nodes.some(node => node.orbit !== "unknown" && (node.parent < 0 || nodes[node.parent]!.place !== "unknown")),
		withoutOrbit: visible.filter(index => nodes[index]!.orbit === "unknown").length,
		withoutPlace: visible.filter(index => nodes[index]!.orbit !== "unknown" && nodes[index]!.place === "unknown").length,
	};
}

/** The planet at the top of a system of moons, or the body itself. */
export function hostOf(model: SystemModel, index: number): number {
	let at = index;
	while (model.entries[at]!.moon) at = model.orrery.nodes[at]!.parent;
	return at;
}

/**
 * How many days a time is from the scans that the places of the bodies come from, if
 * that is so long that all of them are only approximate.
 */
export function oldPlaces({ orrery: { nodes } }: SystemModel, time: number): number | undefined {
	let most = 0;
	for (const node of nodes) if (node.place !== "unknown") most = Math.max(most, ageAt(node, time));
	return most > KNOWN_DAYS ? most : undefined;
}

export const kmPerAu = 149_597_870.7;
export const lightSecondsPerAu = 499.004_784;

/** Whether a body is what a pair consists of or orbits one of the two, however far down. */
export function inPair({ entries, orrery: { nodes } }: SystemModel, pair: number, index: number): boolean {
	for (let at = index; at >= 0; at = nodes[at]!.parent) if (entries[pair]!.pair?.includes(at)) return true;
	return false;
}

/** Whether an orbit belongs to a body or pair that somebody chose. Those of both stars are what a pair is. */
export const orbitOf = ({ entries, orrery: { nodes } }: SystemModel, orbit: number, chosen: number) =>
	chosen >= 0 && (orbit === chosen || nodes[orbit]!.parent === chosen && !!entries[chosen]!.pair?.includes(orbit));

/** Whether a star is among what orbits here, however far down. */
export const hasStar = (model: SystemModel, index: number): boolean => {
	const entry = model.entries[index]!;
	return entry.kind === "star" || entry.kind === "barycenter" && entry.children.some(child => hasStar(model, child));
};

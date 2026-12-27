// What the search for a colony says about a system, and how to say it in words.
import { arrival, count, powerName } from "./places/names";
import { words } from "./words";

export const aspects = ["supplies", "room", "special", "location"] as const;
export type Aspect = typeof aspects[number];
export const aspectNames: Readonly<Record<Aspect, string>> = { supplies: "Own supplies", room: "Room to grow", special: "Special worlds", location: "Location" };

/** One thing that a score has points for. */
export interface Reason {
	/** Each has to be a name of Fact in edd-galaxy-search/src/colony/points.rs; a test compares them. */
	fact: string;
	points: number;
	count?: number;
	distance_ly?: number;
}

/** An inhabited system near the candidate. The facts besides its place can be missing. */
export interface Nearby {
	address: string;
	distance_ly: number;
	name?: string | null;
	population?: number | null;
	economy?: string | null;
	second_economy?: string | null;
	controlling_faction?: string | null;
	factions_at?: string | null;
	power?: string | null;
	power_state?: string | null;
	power_at?: string | null;
}

/** The nearest station with a contact for colonization, and the system that it is in. */
export interface ClaimStation {
	id: string;
	name: string | null;
	faction: string | null;
	allegiance: string | null;
	arrival_ls: number | null;
	docked_at: string | null;
	largest_pad: "small" | "medium" | "large" | null;
	distance_ly: number;
	system: Omit<Nearby, "distance_ly">;
}

/** Something that can be out of date. Each `kind` has to be one of `signs` below. */
export interface Warning {
	kind: string;
	/** The name of a station or construction site. */
	name: string | null;
	seen_at: string | null;
}

/** A system that can be claimed, as `/v1/dashboard/search/galaxy/colonies` gives it. A planner starts from one of these. */
export interface Colony {
	address: string;
	distance_ly: number;
	/** To the home or supply system, or else to the start of the search. */
	home_distance_ly: number;
	/** The mean of the scores by the weights that were asked for. */
	total: number;
	/** Each from 0 to 100. */
	scores: Readonly<Record<Aspect, { score: number; reasons: readonly Reason[] }>>;
	inhabited_within_15_ly: number;
	nearest_inhabited: Nearby | null;
	supply_hub: Nearby | null;
	power_support: Nearby | null;
	claim_station?: ClaimStation | null;
	/** The search ran out of time, so some of the facts below are missing. */
	details_missing?: boolean;
	name?: string | null;
	position_ly?: readonly [x: number, y: number, z: number];
	star_class?: string | null;
	body_count?: number | null;
	updated_at?: string | null;
	scan?: { state: "complete" | "partial" | "unknown_total" | "none"; reported_total: number | null; known: number; scanned: number };
	/** What can mean that it is claimed already, or that somebody lives there. */
	warnings?: readonly Warning[];
	bodies?: { stars: number; planets: number; landable: number; kinds: readonly { class: string; count: number; landable: number }[] };
	/** The landable rocky world that is nearest to the star. */
	refinery_world?: { body_id: number; name: string | null; arrival_ls: number | null } | null;
	rings?: readonly { body_id: number; ordinal: number; name: string | null; class: string | null; reserve: string | null; hotspots: readonly { name: string; count: number | null }[] }[];
	/** The economies that its bodies give to ports, and how many bodies each. */
	port_economies?: readonly { economy: string; bodies: number }[];
}

export const tenth = (value: number) => value.toLocaleString("en-US", { maximumFractionDigits: 1 });
export const ly = (distance: number) => `${tenth(distance)} ly`;

const counted: Readonly<Record<string, readonly [one: string, many: string]>> = {
	landable_rocky: ["landable rocky world", "landable rocky worlds"],
	near_landable_rocky: ["rocky world within 2,000 ls", "rocky worlds within 2,000 ls"],
	landable_rocky_ice: ["landable rocky ice world", "landable rocky ice worlds"],
	landable_metal: ["landable world rich in metal", "landable worlds rich in metal"],
	ore_rings: ["ring or belt with ore", "rings and belts with ore"],
	landable: ["landable world", "landable worlds"],
	near_landable: ["landable world within 5,000 ls", "landable worlds within 5,000 ls"],
	planets: ["planet or moon", "planets and moons"],
	earth_like: ["Earth-like world", "Earth-like worlds"],
	water_worlds: ["water world", "water worlds"],
	ammonia_worlds: ["ammonia world", "ammonia worlds"],
	terraformable: ["terraformable world", "terraformable worlds"],
	life: ["world with life", "worlds with life"],
	pristine_rings: ["world with pristine rings", "worlds with pristine rings"],
	hotspots: ["mining hotspot", "mining hotspots"],
	black_holes: ["black hole", "black holes"],
	neutron_stars: ["neutron star", "neutron stars"],
	neighbors: ["inhabited system within 15 ly", "inhabited systems within 15 ly"],
};
const placed: Readonly<Record<string, (colony: Colony, distance: number, hasHome: boolean) => string>> = {
	// Without a home system the start of the search takes its place.
	home: (_, distance, hasHome) => `${ly(distance)} from ${hasHome ? "home" : "the start"}`,
	supply_hub: ({ supply_hub: hub }, distance) => `${ly(distance)} from supplies in ${hub?.name ?? "a large system"}`,
	power_support: ({ power_support: support }) => support?.power ? `In reach of ${powerName(support.power)}` : "In reach of a power",
};
/** Every fact that has words. */
export const knownFacts: readonly string[] = [...Object.keys(counted), ...Object.keys(placed)];

/** `hasHome` says whether the search has a home or supply system. */
export function reasonText(colony: Colony, { fact, count: amount = 1, distance_ly = 0 }: Reason, hasHome = false) {
	if (Object.hasOwn(counted, fact)) return count(amount, ...counted[fact] as [string, string]);
	return Object.hasOwn(placed, fact) ? placed[fact](colony, distance_ly, hasHome) : words(fact);
}

/** The reasons that count most, first. */
export const best = (reasons: readonly Reason[], most = 2) => [...reasons].sort((a, b) => b.points - a.points).slice(0, most);

/** How well a system is known, which says how much its scores can be relied on. */
export function scanText({ scan }: Colony) {
	if (!scan) return undefined;
	const { state, reported_total: total, scanned } = scan;
	switch (state) {
		case "complete": return { tone: "ok", label: "Fully scanned", text: `All ${count(total ?? scanned, "body", "bodies")} are known. Life, hotspots and ring reserves can still be missing.` } as const;
		case "partial": return { tone: "warn", label: `${scanned} of ${total} bodies scanned`, text: "The others can only add to its scores." } as const;
		case "unknown_total": return { tone: "warn", label: `${count(scanned, "body", "bodies")} scanned`, text: "Nobody reported how many there are. Others can only add to its scores." } as const;
		default: return { tone: "quiet", label: "Not scanned", text: "Nobody reported its bodies, so the low scores say nothing about them." } as const;
	}
}

const signs: Readonly<Record<string, (name: string) => string>> = {
	unknown_station: name => `${name} was reported here, and nobody said what it is. If it is a port, the system is taken.`,
	construction_site: name => `${name} was here. Later reports still say that nobody lives here, so that claim has probably ended.`,
	colonization_beacon: () => "A colonization beacon was reported here. It belongs to a claim, which may have ended since.",
	unknown_population: () => "Nobody reported whether people live here.",
};
export const warningText = ({ kind, name }: Warning) => (Object.hasOwn(signs, kind) ? signs[kind] : () => `${words(kind)}.`)(name ?? "An unnamed station");
/** Every warning that has words. */
export const knownWarnings: readonly string[] = Object.keys(signs);

/** How the total follows from the scores, with the weights of the search. */
export function totalText({ total, scores }: Colony, weights: Readonly<Record<string, unknown>>) {
	const each = aspects.map(aspect => [scores[aspect].score, Number(weights[aspect] ?? 5)] as const);
	return `(${each.map(([score, weight]) => `${tenth(score)} × ${weight}`).join(" + ")}) ÷ ${each.reduce((sum, [, weight]) => sum + weight, 0)} = ${tenth(total)}`;
}

/** What to look at in the game first. Eddington cannot see any of it. */
export function checks({ refinery_world: rocky, claim_station: claim, details_missing: isShort }: Colony) {
	return [
		"Nobody has claimed it yet, and it needs no permit. The colonization contact at the station and the galaxy map show that.",
		"There is an orbital site for the first port, such as a Dodec or another T2 or T3 port with outfitting.",
		...rocky ? [`${rocky.name ?? "The rocky world"}${rocky.arrival_ls == null ? "" : `, ${arrival(rocky.arrival_ls)} from the star,`} has a site for a Civilian surface port and room for a Refinery Hub.`] : [],
		...claim ? [`${claim.name ?? "The station"} still has its colonization contact.`] : isShort ? [] : ["A station within 15 ly has a colonization contact. None is known."],
	];
}

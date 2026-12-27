/**
 * What matters about a body for building there. Facts that nobody reported stay null: they are
 * never taken for "no", and the forecast says that it doesn't know them.
 */
import type { Body, SystemRecord } from "../places/api";
import { genera } from "../places/body-tree";
import type { Economy } from "./buildings";

export const reserves = ["pristine", "major", "common", "low", "depleted"] as const;
export type Reserve = typeof reserves[number];
/** What the player can say about a body when the catalog doesn't know, or is wrong. */
export interface Correction { orbit?: number; surface?: number; biological?: boolean; geological?: boolean; locked?: boolean }

const kinds = [
	"remnant", "star", "earth_like", "water_world", "ammonia_world", "gas_giant", "metal", "rocky_ice", "rocky", "icy", "unknown",
] as const;
/** The classes of bodies that the rules tell apart. "Metal" is a high metal content or metal-rich world. */
export type BodyKind = typeof kinds[number];
/** Those that a system counts for tourism wherever they are. */
export type Remnant = "black_hole" | "neutron_star" | "white_dwarf";

export interface Ground {
	id: number;
	name: string;
	parent: number | null;
	kind: BodyKind;
	class: string | null;
	arrival: number | null;
	gravity: number | null;
	/** Null if nobody reported it. So with everything below. */
	landable: boolean | null;
	/** Rings, or the belts of a star. */
	rings: boolean | null;
	terraformable: boolean | null;
	volcanic: boolean | null;
	/** Life and geological sites only count where ships can land. */
	biological: boolean | null;
	geological: boolean | null;
	/** Whether it and every planet it circles always show the same side to what they circle, up to the star. */
	locked: boolean | null;
	/** How many buildings fit in orbit and on the ground. Only the game shows this. */
	sites: { orbit: number | null; surface: number | null };
}
export interface Setting { grounds: ReadonlyMap<number, Ground>; reserve: Reserve | null; remnants: ReadonlySet<Remnant> }

const remnantOf = (name?: string | null): Remnant | undefined => name === "neutron_star" ? "neutron_star" : name === "black_hole" || name === "supermassive_black_hole" ? "black_hole" : /^D[A-Z]*$/.test(name ?? "") || name === "white_dwarf" ? "white_dwarf" : undefined;

function kindOf(body: Body): BodyKind {
	const name = body.class ?? "";
	if (body.kind === "star") return remnantOf(name) ? "remnant" : name ? "star" : "unknown";
	if (name.includes("giant")) return "gas_giant";
	if (name === "high_metal_content" || name === "metal_rich") return "metal";
	return (["earth_like", "water_world", "ammonia_world", "rocky_ice", "rocky", "icy"] as const).find(kind => kind === name) ?? "unknown";
}

const neverLandable: readonly BodyKind[] = ["gas_giant", "earth_like", "water_world", "ammonia_world"];

/** Whether a body has a signal. They are reported all at once, so without any nobody knows. */
const signal = (body: Body, name: string) => {
	const found = body.signals?.filter(one => !one.ring);
	if (found?.some(one => one.name === name)) return true;
	return found?.length ? false : null;
};
const said = (value: string | null | undefined, yes: (value: string) => boolean) => value === null || value === undefined ? null : yes(value);

/** A moon counts as locked only if the planets it circles are, too. Stars and barycenters end or pass on the chain. */
function lockedToStar(body: Body, bodies: ReadonlyMap<number, Body>): boolean | null {
	let known = true;
	for (let at: Body | undefined = body, steps = 0; at && steps < 20; steps++) {
		if (at.kind === "star") break;
		if (at.kind !== "barycenter") {
			if (at.tidally_locked === false) return false;
			known &&= at.tidally_locked === true;
		}
		at = typeof at.parent_id === "number" ? bodies.get(at.parent_id) : undefined;
	}
	return known || null;
}

/** Reads the facts of a system, with what the player corrected on top. */
export function settingOf(record: Pick<SystemRecord, "name" | "bodies"> & { reserve?: string | null }, corrections: ReadonlyMap<number, Correction> = new Map(), reserve: Reserve | null = null): Setting {
	const bodies = new Map((record.bodies ?? []).map(body => [body.body_id, body]));
	const grounds = new Map<number, Ground>();
	const remnants = new Set<Remnant>();
	for (const body of bodies.values()) {
		if (body.kind === "barycenter") continue;
		const own = corrections.get(body.body_id) ?? {};
		const star = body.kind === "star", remnant = star ? remnantOf(body.class) : undefined;
		if (remnant) remnants.add(remnant);
		const kind = kindOf(body), landable = star || neverLandable.includes(kind) ? false : body.landable ?? null;
		grounds.set(body.body_id, {
			id: body.body_id, name: body.name ?? `Body ${body.body_id}`, parent: typeof body.parent_id === "number" ? body.parent_id : null,
			kind, class: body.class ?? null, arrival: number(body.arrival_ls), gravity: number(body.gravity_g),
			landable,
			// A scan lists rings if there are any.
			rings: body.rings?.length ? true : body.scanned_at ? false : null,
			terraformable: star ? false : said(body.terraforming, text => text === "terraformable" || text === "terraforming"),
			volcanic: star ? false : said(body.volcanism, text => text !== "none"),
			biological: landable === false ? false : own.biological ?? (genera(body).length > 0 || signal(body, "biological")),
			geological: landable === false ? false : own.geological ?? signal(body, "geological"),
			locked: own.locked ?? (star ? false : lockedToStar(body, bodies)),
			sites: { orbit: own.orbit ?? null, surface: own.surface ?? null },
		});
	}
	const reported = [record.reserve, ...[...bodies.values()].map(body => body.reserve)].find(one => reserves.includes(one as Reserve));
	return { grounds, remnants, reserve: reserve ?? (reported as Reserve | undefined) ?? null };
}
const number = (value: unknown) => typeof value === "number" && Number.isFinite(value) ? value : null;

const classEconomies: Record<BodyKind, readonly Economy[]> = {
	remnant: ["high_tech", "tourism"], star: ["military"], earth_like: ["agriculture", "high_tech", "military", "tourism"],
	water_world: ["agriculture", "tourism"], ammonia_world: ["high_tech", "tourism"], gas_giant: ["high_tech", "industrial"],
	metal: ["extraction"], rocky_ice: ["industrial", "refinery"], rocky: ["refinery"], icy: ["industrial"], unknown: [],
};
export const kindWords: Record<BodyKind, string> = {
	remnant: "it is a black hole, neutron star or white dwarf", star: "it is a star", earth_like: "it is an earth-like world", water_world: "it is a water world",
	ammonia_world: "it is an ammonia world", gas_giant: "it is a gas giant", metal: "it is rich in metal", rocky_ice: "it is rock and ice", rocky: "it is a rocky world", icy: "it is an icy world", unknown: "",
};

/** The economies that a body gives a port of its own, each once, with the reason. */
export function bodyEconomies(ground: Ground): { economy: Economy; why: string }[] {
	const found = classEconomies[ground.kind].map(economy => ({ economy, why: kindWords[ground.kind] }));
	const add = (list: readonly Economy[], why: string) => {
		for (const economy of list) if (!found.some(one => one.economy === economy)) found.push({ economy, why });
	};
	if (ground.rings) add(["extraction"], ground.kind === "star" || ground.kind === "remnant" ? "it has a belt" : "it has rings");
	if (ground.biological) add(["agriculture", "terraforming"], "there is life on it");
	if (ground.geological) add(["extraction", "industrial"], "it has geological sites");
	return found;
}

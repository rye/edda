/** What is in a system already: which building each thing is as far as its type and economy tell, and how it becomes a step. */
import { validId, type Site, type Station } from "../places/api";
import type { WithHost } from "../orrery/hosts";
import { isBuilding, isCarrier, siteType, stationName } from "../places/names";
import { buildingOf, canBeFirst, isPort, type Building } from "./buildings";
import type { Tenant } from "./check";
import { clean, limits, newStep, type Plan, type Step } from "./plan";
import type { Outside } from "./points";

const byType: Record<string, string> = { coriolis: "coriolis", orbis: "orbis", ocellus: "ocellus", dodec: "dodec", asteroid_base: "asteroid_base", planetary_port: "planetary_port" };
const byEconomy: Record<string, Record<string, string>> = {
	outpost: { industrial: "industrial_outpost", high_tech: "scientific_outpost", military: "military_outpost", contraband: "pirate_outpost" },
	planetary_outpost: { industrial: "industrial_surface_outpost", high_tech: "scientific_surface_outpost" },
	settlement: { agriculture: "farm_medium", extraction: "mine_medium", industrial: "factory_medium", military: "base_medium", high_tech: "bio_medium", tourism: "resort_medium" },
};
const otherwise: Record<string, string> = { outpost: "civilian_outpost", planetary_outpost: "civilian_surface_outpost", settlement: "farm_small" };

/** The likely building, and whether that is sure. Undefined for what nobody builds in a colony, such as a carrier. */
export function buildingFor({ type, economy, services }: Pick<Station, "type" | "economy" | "services">): { id: string; sure: boolean } | undefined {
	if (!type || isCarrier(type) || type === "mega_ship" || isBuilding({ type, services })) return;
	const kind = type === "surface_settlement" || type === "dockable_planet_station" ? "settlement" : type;
	if (byType[kind]) return { id: byType[kind], sure: true };
	const id = byEconomy[kind]?.[economy ?? ""] ?? otherwise[kind];
	return id ? { id, sure: false } : undefined;
}

export const siteName = (site: Site) => stationName({ name: site.identity?.station_name });
/** Whether a site belongs to a system, by its address, or by its name in reports without one. */
export const isIn = (site: Site, { address, name }: Plan["system"]) => site.identity?.system_address ? validId(String(site.identity.system_address)) === address : site.identity?.system_name === name;

export interface Standing {
	/** Its station ID. A finished station can have another one than its construction site, so there can be two. */
	ids: string[];
	name: string;
	body: number | null;
	/** The body that fits its distance, if nobody reported one. */
	worked?: number;
	state: "building" | "built";
	/** Whether the commander's own journal reports it as a construction site. */
	own: boolean;
	/** Where it is, if the name of its construction site says so. */
	place?: Building["place"];
	/** Undefined for a construction site, because no report says what is built there. */
	guess?: { id: string; sure: boolean };
}
const unnamed = stationName({});
const places: Record<string, Building["place"]> = { space_construction_depot: "orbit", planetary_construction_depot: "surface" };

/** What reports know in a system. A site and the station that it became are one thing if they have the same ID or name. */
export function standingIn(system: Plan["system"], stations: readonly WithHost<Station>[], sites: readonly Site[]): Standing[] {
	const found: Standing[] = [];
	const add = (next: Standing) => {
		const same = found.find(({ ids, name }) => ids.includes(next.ids[0]!) || name !== unnamed && name.toLowerCase() === next.name.toLowerCase());
		if (!same) return void found.push(next);
		// The first ID is the one that a step follows: that of the own site, as long as it isn't a finished station.
		if (!same.ids.includes(next.ids[0]!)) same.ids[next.own && !same.guess ? "unshift" : "push"](next.ids[0]!);
		same.body ??= next.body;
		same.worked ??= next.worked;
		same.place ??= next.place;
		same.own ||= next.own;
		// A station with services of its own is finished, whatever an older report about its site says.
		if (!same.guess && next.state === "built") same.state = "built";
	};
	const of = (station: WithHost<Station>) => {
		const { id, guess, body_id: body } = station;
		return { ids: [id], name: stationName(station), body: typeof body === "number" && !guess ? body : null, ...guess === "at" && { worked: body! }, own: false };
	};
	for (const station of stations) { const guess = buildingFor(station); if (guess) add({ ...of(station), state: "built", guess }); }
	for (const station of stations) if (!isCarrier(station.type) && isBuilding(station)) add({ ...of(station), state: "building", place: places[station.type!] ?? places[siteType(station.name)] });
	for (const site of sites) if (isIn(site, system) && !site.construction_failed)
		add({ ids: [site.market_id], name: siteName(site), body: null, state: site.construction_complete ? "built" : "building", own: true, place: places[siteType(site.identity?.station_name)] });
	return found;
}

export const missingFrom = ({ steps }: Pick<Plan, "steps">, known: readonly Standing[]) => known.filter(({ ids }) => !steps.some(({ market }) => market !== null && ids.includes(market)));
/** Ports, and sites that can be one because nobody named their building. Both mean that the system is claimed. */
export const portLike = (known: readonly Standing[]) => known.filter(({ guess }) => !guess || isPort(buildingOf(guess.id)!));
export const outsideOf = (known: readonly Standing[]): Outside => known.map(({ guess }) => guess && buildingOf(guess.id));

/** Those that take up a site of a known body. */
export const tenantsOf = (known: readonly Standing[]) => known.flatMap(({ guess, place, body }): Tenant[] => {
	const at = guess ? buildingOf(guess.id)!.place : place;
	return at && body !== null ? [{ building: { place: at }, body }] : [];
});

export const standingStep = ({ ids, name, body, state }: Standing, building: string): Step => newStep(building, body, { name: name === unnamed ? "" : clean(name, limits.name), market: ids[0], state });
/** An order in which these can have been built: finished before unfinished, and small ports in orbit first, because which one claimed the system is unknown. */
export function inLikelyOrder(steps: readonly Step[]): Step[] {
	const rank = ({ building: id, state }: Step) => { const building = buildingOf(id)!; return (state === "built" ? 0 : 100) + (canBeFirst(building) ? 0 : isPort(building) ? 10 : 20) + building.tier; };
	return [...steps].sort((a, b) => rank(a) - rank(b));
}

/** Whether a port is in space or on the ground, for every page. The two are different to visit. */

export type Where = "space" | "ground";
/** What decides it. A row of any list has enough of these. */
export type Placed = { type?: string | null; name?: string | null; body_id?: unknown; latitude_deg?: number | null };

const inSpace = new Set(["coriolis", "orbis", "ocellus", "dodec", "asteroid_base", "outpost", "mega_ship", "fleet_carrier", "squadron_carrier", "space_construction_depot"]);
const onGround = new Set(["planetary_port", "planetary_outpost", "settlement", "surface_settlement", "dockable_planet_station", "planetary_construction_depot"]);
/** The game gives these ships in space the type of an outpost on the ground. */
export const isLostShip = ({ type, name }: Placed) => type === "planetary_outpost" && /colonisation ?ship|stronghold carrier/i.test(name ?? "");

/**
 * Undefined if nobody knows. `ON_GROUND` in edd-galaxy-search/src/station.rs decides the same way for the filter of a search.
 *
 * Only ships that came down to a place report its coordinates, and only reports from the ground name the body of a place
 * without a type.
 */
export function whereIs(station: Placed): Where | undefined {
	const { type, body_id, latitude_deg } = station;
	if (isLostShip(station)) return "space";
	if (latitude_deg != null || onGround.has(type ?? "")) return "ground";
	if (inSpace.has(type ?? "")) return "space";
	return !type && body_id != null ? "ground" : undefined;
}
export const isOnGround = (station: Placed) => whereIs(station) === "ground";

/** Whether it can be elsewhere by now. */
export const canMove = (station: Placed) => /carrier$|^mega_ship$/.test(station.type ?? "") || isLostShip(station);

/** How it is at its body. `guess` says that the body is worked out. */
export const placeWord = (station: Placed & { guess?: "at" | "near" }) => station.guess === "near" ? "near" : isOnGround(station) ? "on" : "at";

/** The words for each kind of place. A list with both has ports. */
export const placeWords = {
	space: { label: "In space", one: "station", many: "stations" },
	ground: { label: "On the surface", one: "port or settlement", many: "ports and settlements" },
	both: { label: "Ports", one: "port", many: "ports" },
} as const;
const amount = (count: number, { one, many }: { one: string; many: string }) => `${count.toLocaleString("en")} ${count === 1 ? one : many}`;

/** Such as `2 stations and 3 on the surface`. Those of which nobody knows are ports. */
export function portCount(stations: readonly Placed[]) {
	const space = stations.filter(station => whereIs(station) === "space").length, ground = stations.filter(isOnGround).length;
	if (space + ground < stations.length) return amount(stations.length, placeWords.both);
	return [...space ? [amount(space, placeWords.space)] : [], ...ground ? [space ? `${ground.toLocaleString("en")} on the surface` : amount(ground, placeWords.ground)] : []].join(" and ");
}

/** 12.3457, -45.6789 */
export const coordinates = ({ latitude_deg, longitude_deg }: { latitude_deg?: number | null; longitude_deg?: number | null }) =>
	latitude_deg == null || longitude_deg == null ? undefined : [latitude_deg, longitude_deg].map(value => value.toLocaleString("en", { maximumFractionDigits: 4 })).join(", ");

/** How the page knows the body of a station that nobody reported. */
export const guessText = (guess: "at" | "near") => `${guess === "near" ? "At this planet or one of its moons. " : ""}Worked out from its distance to the star`;

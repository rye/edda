// A made-up region with competing trips, in the form that the API gives its systems. Nobody has been to any of these.
// Distances are for a jump range of 20 ly, from a start at the origin:
//
//   north  three targets with little to find, one jump after the other
//   east   three with much to find, two, one and two jumps apart. The second has no known star class
//   far    much to find, but 25 jumps away
type At = [number, number, number];
interface Options { star?: string | null; bodies?: number; noTotal?: boolean; undated?: boolean; unmapped?: number; footfalls?: number; name?: string | null; routeOnly?: boolean }

export const origin = { address: "90000000001", name: "Synthuea Start", position: { x: 0, y: 0, z: 0 } };
const seen = "2026-11-02T12:00:00Z", claimed = "2026-10-05T12:00:00Z";

/** A row of `/v1/dashboard/search/galaxy/systems`. */
export const systemRow = (address: string, position: At, { star = "M", bodies = 0, noTotal, undated, unmapped = 0, footfalls = 0, name = `Synthuea ${address.slice(-3)}`, routeOnly = false }: Options = {}) => ({
	address, name, position_ly: position, star_class: star, body_count: noTotal || undated ? null : 20, updated_at: undated ? null : seen,
	catalog: {
		state: undated ? "undated" : noTotal ? "no_total" : bodies ? "missing_bodies" : "complete", gap: bodies || null,
		lacking_detail: 0, unmapped, footfalls, route_only: routeOnly, oldest_claim_at: unmapped || footfalls ? claimed : null,
	},
});
export type Row = ReturnType<typeof systemRow>;

export const north = [
	systemRow("90000000101", [0, 0, 18], { bodies: 2, name: "Synthuea North 1" }),
	systemRow("90000000102", [0, 0, 36], { bodies: 3, name: "Synthuea North 2" }),
	systemRow("90000000103", [0, 0, 54], { bodies: 2, name: "Synthuea North 3" }),
];
export const east = [
	systemRow("90000000201", [36, 0, 0], { bodies: 9, star: "K", name: "Synthuea East 1", unmapped: 2 }),
	systemRow("90000000202", [54, 0, 0], { bodies: 12, star: null, name: "Synthuea East 2" }),
	systemRow("90000000203", [90, 0, 0], { bodies: 14, star: "L", name: "Synthuea East 3", footfalls: 4 }),
];
export const far = systemRow("90000000301", [500, 0, 0], { bodies: 40, name: "Synthuea Far" });
/** Nothing to survey, but fuel, beside the way back from the east. */
export const fuelStop = systemRow("90000000401", [72, 0, 0], { star: "G", name: "Synthuea Lantern" });

/** The answers to the four reads of a region. Like the API, each has only the rows that match its filter. */
export function systemsAnswer(body: Record<string, unknown>, rows: readonly Row[] = [...north, ...east, fuelStop]) {
	const { center, radius_ly, limit, filter } = body as { center: At; radius_ly: number; limit: number; filter: { catalog?: string[]; survey?: string; star_classes?: string[] } };
	const away = ({ position_ly }: Row) => Math.hypot(...position_ly.map((at, axis) => at - center[axis]));
	const found = rows.filter(row => away(row) <= radius_ly && (filter.catalog ? filter.catalog.includes(row.catalog.state)
		: filter.survey ? row.catalog.unmapped + row.catalog.footfalls > 0 : filter.star_classes?.includes(row.star_class ?? "")))
		.sort((a, b) => away(a) - away(b));
	return {
		rows: found.slice(0, limit).map(({ catalog, ...row }) => filter.catalog ? { ...row, catalog }
			: filter.survey ? { ...row, survey: { unmapped: catalog.unmapped, footfalls: catalog.footfalls, oldest_claim: catalog.oldest_claim_at } } : row),
		search_complete: found.length <= limit, searched_radius_ly: radius_ly,
	};
}

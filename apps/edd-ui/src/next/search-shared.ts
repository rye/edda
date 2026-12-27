// What several search modes have in common.
import type { SearchRequest } from "./search-api";
import type { Position, Row } from "./search-columns";
import type { Field, Values } from "./search-fields";

// Switching modes keeps the values of the fields that both declare.
export const radius: Field = { key: "radius_ly", label: "Radius (ly)", main: true, kind: "number", min: 0, max: 100_000, initial: "100" };
export const limit: Field = { key: "limit", label: "Results to show", kind: "choice", initial: "20", options: [["20", "20"], ["50", "50"], ["100", "100"]] };

export const allegiances = ["Alliance", "Empire", "Federation", "Independent", "Pilots Federation"] as const;

/** The rows of an answer. */
export const rowsOf = <Raw,>(payload: unknown, row: (raw: Raw) => Row) => {
	const results = (payload as { rows?: unknown } | null)?.rows;
	return Array.isArray(results) ? results.map(row) : [];
};

export const nearRequest = (search: string, { radius_ly, limit }: Values, center: Position | undefined, filter: object): SearchRequest => ({
	path: `/v1/dashboard/search/galaxy/${search}`,
	body: { radius_ly, limit: Number(limit), ...(center && { center }), filter },
});

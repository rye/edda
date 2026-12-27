// Reads the known systems that an expedition can use: what to survey, and where there is fuel. DOM-free.
import { SearchFailure, type FailureReason, type SearchRequest } from "../../search-api";
import type { Vec3 } from "../camera";
import type { Cube } from "../potential";
import { contains, distance, fuelStars, mergeLeads, nearestIn, parseLead, parsePlace, pointsOf, reach, type Lead, type Place } from "./leads";

export const systemsPath = "/v1/dashboard/search/galaxy/systems";
export const readPath = "/v1/dashboard/search/galaxy/read-systems";
/** The most that one search answers with, as in edd-galaxy-search/src/near.rs. */
const most = 100;

const kinds = [
	["gaps", "systems with missing bodies or no body total", { catalog: ["missing_bodies", "no_total"] }],
	["undated", "systems without a dated visit", { catalog: ["undated"] }],
	["surface", "planets to map or walk on", { survey: "overview" }],
	["fuel", "stars that give fuel", { star_classes: fuelStars }],
] as const;
export type Kind = typeof kinds[number][0];

/** How far one of the searches came. */
export interface Coverage {
	kind: Kind;
	/** What it looks for, in words. */
	label: string;
	/** Everything within so many light-years of the center was read. */
	readLy: number;
	complete: boolean;
	failed?: FailureReason;
}
export interface Region {
	leads: Lead[];
	stations: Place[];
	coverage: Coverage[];
	/** Where the searches began. */
	center: Vec3;
}

/** The searches go outward from the point of the area that is nearest to the start, because the nearest results are all that comes back. */
export function regionRequests(area: Cube, start: Vec3): { center: Vec3; radiusLy: number; requests: SearchRequest[] } {
	const center = nearestIn(area, start), radiusLy = Math.ceil(reach(area, center).most);
	return { center, radiusLy, requests: kinds.map(([, , filter]) => ({ path: systemsPath, body: { center: [center.x, center.y, center.z], radius_ly: radiusLy, limit: most, filter } })) };
}

const refusals: readonly FailureReason[] = ["unauthorized", "refused"];
/** Waits before a busy API is asked again. */
const pause = (ms: number, signal: AbortSignal) => new Promise<void>((resolve, reject) => {
	const timer = setTimeout(resolve, ms);
	signal.addEventListener("abort", () => { clearTimeout(timer); reject(signal.reason); }, { once: true });
});

/**
 * One search after the other, because the API has only two places for the searches of all dashboards.
 * What fails is named in `coverage` and leaves the rest as it is. Without any answer about what to survey, this fails.
 */
export async function readRegion(area: Cube, start: Vec3, run: (request: SearchRequest) => Promise<unknown>, signal: AbortSignal, waitMs = 1500): Promise<Region> {
	const { center, radiusLy, requests } = regionRequests(area, start);
	const leads: Lead[] = [], stations: Place[] = [], coverage: Coverage[] = [];
	let failure: unknown;
	for (const [i, request] of requests.entries()) {
		const [kind, label] = kinds[i];
		try {
			const answer = await run(request).catch(async error => {
				if (!(error instanceof SearchFailure) || error.reason !== "busy") throw error;
				await pause(waitMs, signal);
				return run(request);
			}) as { rows?: unknown; search_complete?: unknown; searched_radius_ly?: unknown } | null;
			const rows = Array.isArray(answer?.rows) ? answer.rows : [], places = rows.flatMap(row => parsePlace(row) ?? []);
			const cut = rows.length >= most, reached = typeof answer?.searched_radius_ly === "number" ? answer.searched_radius_ly : 0;
			const farthest = Math.max(0, ...places.map(({ position }) => distance(position, center)));
			coverage.push({ kind, label, complete: answer?.search_complete === true && !cut, readLy: Math.min(radiusLy, cut ? farthest : reached) });
			if (kind === "fuel") stations.push(...places.filter(({ position }) => contains(area, position)));
			else leads.push(...rows.flatMap(row => parseLead(row) ?? []).filter(lead => contains(area, lead.position) && pointsOf(lead.finds) > 0));
		} catch (error) {
			if (signal.aborted || !(error instanceof SearchFailure) || refusals.includes(error.reason)) throw error;
			coverage.push({ kind, label, complete: false, readLy: 0, failed: error.reason });
			if (kind !== "fuel") failure ??= error;
		}
	}
	if (failure && coverage.every(({ kind, failed }) => kind === "fuel" || failed)) throw failure;
	return { leads: mergeLeads(leads), stations, coverage, center };
}

/** Asks whether somebody has reported these candidates by now. Only the address counts, because a name can belong to another system. */
export const checkRequest = (addresses: readonly string[]): SearchRequest => ({ path: readPath, body: { systems: addresses.slice(0, most) } });
export function confirmedLeads(payload: unknown, addresses: readonly string[]): Lead[] {
	const rows = (payload as { systems?: unknown } | null)?.systems, asked = new Set(addresses);
	return Array.isArray(rows) ? rows.flatMap(row => parseLead(row) ?? []).filter(({ address }) => asked.has(address)) : [];
}

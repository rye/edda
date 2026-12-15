// Nearest exploration targets ("Interaction model", Nearest targets): the
// request to the dashboard's exploration search and its answer, grouped by
// system. The search itself runs in the API (docs/GALAXY-QUERY.md).
import type { SearchRequest } from "../search-api";
import type { Vec3 } from "./camera";
import { maxCoordinate, validAddress } from "./url-state";

export const targetsPath = "/v1/dashboard/search/exploration";
export type TargetKind = "first_footfall" | "biology" | "value";

/** What can be searched for, with what a match means. */
export const targetKinds: readonly (readonly [kind: TargetKind, label: string, note: string])[] = [
	["first_footfall", "No footfall reported",
		"Landable bodies whose latest public scan reported no footfall. Someone may have landed since, so check each scan's age."],
	["biology", "Biological signals", "Bodies with at least one biological signal. Genera are listed once a surface scan has reported them."],
	["value", "Valuable to map", "Bodies with a high estimated mapping value, assuming others have already discovered and mapped them."],
];
/** Search radii offered, in light years. The search stops at its work budget, however wide. */
export const targetRadii = [100, 500, 2_000, 20_000] as const;
export const defaultTargetRadius = 500;
/** Bodies asked for. Several often share a system. */
export const targetLimit = 50;

/** Without a center the API measures from the commander's last confirmed position. */
export function targetRequest(kind: TargetKind, radiusLy: number, center?: Vec3): SearchRequest {
	return { path: targetsPath, body: { kind, radius_ly: radiusLy, limit: targetLimit, ...(center && { center: [center.x, center.y, center.z] }) } };
}

export interface TargetBody {
	id: string;
	name?: string;
	subType?: string;
	arrivalLs?: number;
	/** Source time of the scan the match relies on. */
	observedAt?: string;
	/** What makes the body a match, in words. */
	fact: string;
}
export interface TargetSystem {
	/** Decimal string: addresses exceed 2^53. */
	address: string;
	name?: string;
	position: Vec3;
	distanceLy?: number;
	bodies: TargetBody[];
}
export interface TargetAnswer {
	systems: TargetSystem[];
	bodies: number;
	/** False when the search stopped at its work budget: nothing is known beyond `searchedRadiusLy`. */
	complete: boolean;
	searchedRadiusLy?: number;
	/** Set when the API measured from the commander's last confirmed position. */
	commander?: { system?: string; observedAt?: string; gap: boolean };
	limitations: string[];
}

type Raw = Readonly<Record<string, unknown>>;
const record = (value: unknown): Raw | undefined => typeof value === "object" && value !== null && !Array.isArray(value) ? value as Raw : undefined;
const text = (value: unknown) => typeof value === "string" && value.trim() ? value.trim() : undefined;
const finite = (value: unknown) => typeof value === "number" && Number.isFinite(value) ? value : undefined;
const count = (value: number, unit: string) => `${value.toLocaleString("en-US")} ${unit}${value === 1 ? "" : "s"}`;

function fact(kind: TargetKind, row: Raw) {
	if (kind === "first_footfall") return "No footfall reported";
	if (kind === "value") {
		const value = finite(row.est_value_mapped);
		const terraform = text(row.terraform_state);
		return [value === undefined ? "Value unknown" : `About ${Math.round(value).toLocaleString("en-US")} cr mapped`, terraform].filter(Boolean).join(" · ");
	}
	const signals = finite(row.biological_count);
	const names = Array.isArray(row.genus_names) ? row.genus_names.filter(name => typeof name === "string" && name) : [];
	return [
		signals === undefined ? "Biological signals" : count(signals, "biological signal"),
		names.length ? names.join(", ") : "genera not reported",
	].join(" · ");
}

/** A body's name without its system's name, which the row above it already shows. */
export function shortBodyName(body: string | undefined, system: string | undefined) {
	if (!body || !system || !body.toLowerCase().startsWith(system.toLowerCase() + " ")) return body;
	return body.slice(system.length + 1);
}

/** Reads an exploration answer. Rows without a usable address or position cannot be shown and are dropped. */
export function parseTargets(payload: unknown, kind: TargetKind): TargetAnswer {
	const answer = record(payload) ?? {};
	const systems = new Map<string, TargetSystem>();
	let bodies = 0;
	for (const item of Array.isArray(answer.results) ? answer.results : []) {
		const row = record(item);
		const address = row && typeof row.system_address === "string" && validAddress(row.system_address) ? row.system_address : undefined;
		const coords = row && Array.isArray(row.coords) && row.coords.length === 3 ? row.coords.map(finite) : [];
		const [x, y, z] = coords;
		if (!row || !address || x === undefined || y === undefined || z === undefined) continue;
		if ([x, y, z].some(value => Math.abs(value) > maxCoordinate)) continue;
		let system = systems.get(address);
		if (!system) {
			system = { address, name: text(row.system_name), position: { x, y, z }, distanceLy: finite(row.distance_ly), bodies: [] };
			systems.set(address, system);
		}
		bodies++;
		system.bodies.push({
			id: typeof row.body_id === "string" ? row.body_id : String(system.bodies.length),
			name: shortBodyName(text(row.body_name), system.name), subType: text(row.sub_type),
			arrivalLs: finite(row.distance_to_arrival_ls), observedAt: text(row.observed_at), fact: fact(kind, row),
		});
	}
	const context = record(answer.center_context);
	const location = record(context?.location);
	return {
		systems: [...systems.values()], bodies,
		complete: answer.search_complete !== false,
		searchedRadiusLy: finite(answer.searched_radius_ly),
		commander: context?.kind === "last_confirmed_commander" ? {
			system: text(location?.system_name), observedAt: text(record(location?.observation)?.observed_at), gap: context.transport_gap === true,
		} : undefined,
		limitations: Array.isArray(answer.limitations) ? answer.limitations.filter(item => typeof item === "string") : [],
	};
}

// Nearest exploration targets ("Interaction model", Nearest targets): the
// request to the dashboard's search for bodies and its answer, grouped by
// system. The search itself runs in the API (docs/GALAXY-SEARCH.md).
import { biology, bodiesPath, kindFilters, reportedAt, type BodyKind, type FoundBody } from "../bodies";
import type { SearchRequest } from "../search-api";
import { words } from "../search-modes";
import type { Vec3 } from "./camera";
import { maxCoordinate, validAddress } from "./url-state";

/** What can be searched for, with what a match means. */
export const targetKinds: readonly (readonly [kind: BodyKind, label: string, note: string])[] = [
	["first_footfall", "No footfall reported",
		"Landable bodies whose latest public scan reported no footfall. Someone may have landed since, so check each scan's age."],
	["biology", "Biological signals", "Bodies with at least one biological signal. Genera are listed once a surface scan has reported them."],
	["value", "Valuable to map", "Bodies with a high estimated mapping value, assuming others have already discovered and mapped them."],
];
/** Search radii offered, in light years. The search stops when its time is up, however wide. */
export const targetRadii = [100, 500, 2_000, 20_000] as const;
export const defaultTargetRadius = 500;
/** Bodies asked for. Several often share a system. */
export const targetLimit = 50;

/** Without a center the API measures from the commander's last confirmed position. */
export function targetRequest(kind: BodyKind, radiusLy: number, center?: Vec3): SearchRequest {
	return { path: bodiesPath, body: { radius_ly: radiusLy, limit: targetLimit, filter: kindFilters[kind], ...(center && { center: [center.x, center.y, center.z] }) } };
}

export interface TargetBody {
	id: string;
	name?: string;
	subType?: string;
	arrivalLs?: number;
	/** Source time of the report the match relies on. */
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
	/** False when the time was up: nothing is known beyond `searchedRadiusLy`. */
	complete: boolean;
	searchedRadiusLy?: number;
	/** Set when the API measured from the commander's last confirmed position. */
	commander?: { system?: string; observedAt?: string; gap: boolean };
}

type Raw = Readonly<Record<string, unknown>>;
const record = (value: unknown): Raw | undefined => typeof value === "object" && value !== null && !Array.isArray(value) ? value as Raw : undefined;
const text = (value: unknown) => typeof value === "string" && value.trim() ? value.trim() : undefined;
const finite = (value: unknown) => typeof value === "number" && Number.isFinite(value) ? value : undefined;
const count = (value: number, unit: string) => `${value.toLocaleString("en-US")} ${unit}${value === 1 ? "" : "s"}`;

function fact(kind: BodyKind, body: Partial<FoundBody>) {
	if (kind === "first_footfall") return "No footfall reported";
	if (kind === "value") {
		const value = finite(body.value_cr);
		const terraforming = text(body.terraforming);
		return [
			value === undefined ? "Value unknown" : `About ${Math.round(value).toLocaleString("en-US")} cr mapped`,
			terraforming !== undefined && terraforming !== "none" && words(terraforming),
		].filter(Boolean).join(" · ");
	}
	const { count: signals, genera } = biology(body.signals);
	return [
		signals === undefined ? "Biological signals" : count(signals, "biological signal"),
		genera.length ? genera.map(words).join(", ") : "genera not reported",
	].join(" · ");
}

/** A body's name without its system's name, which the row above it already shows. */
export function shortBodyName(body: string | undefined, system: string | undefined) {
	if (!body || !system || !body.toLowerCase().startsWith(system.toLowerCase() + " ")) return body;
	return body.slice(system.length + 1);
}

/** Reads an answer. Rows without a usable address or position cannot be shown and are dropped. */
export function parseTargets(payload: unknown, kind: BodyKind): TargetAnswer {
	const answer = record(payload) ?? {};
	const systems = new Map<string, TargetSystem>();
	let bodies = 0;
	for (const item of Array.isArray(answer.rows) ? answer.rows : []) {
		const row = record(item);
		const at = record(row?.system);
		const address = typeof at?.address === "string" && validAddress(at.address) ? at.address : undefined;
		const [x, y, z] = Array.isArray(at?.position_ly) && at.position_ly.length === 3 ? at.position_ly.map(finite) : [];
		if (!row || !at || !address || x === undefined || y === undefined || z === undefined) continue;
		if ([x, y, z].some(value => Math.abs(value) > maxCoordinate)) continue;
		let system = systems.get(address);
		if (!system) {
			system = { address, name: text(at.name), position: { x, y, z }, distanceLy: finite(row.distance_ly), bodies: [] };
			systems.set(address, system);
		}
		bodies++;
		const body = row as Partial<FoundBody>;
		const type = text(body.class);
		system.bodies.push({
			id: String(finite(row.body_id) ?? system.bodies.length + 1),
			name: shortBodyName(text(row.name), system.name), subType: type && words(type),
			arrivalLs: finite(row.arrival_ls), observedAt: text(reportedAt(kind, body)), fact: fact(kind, body),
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
	};
}

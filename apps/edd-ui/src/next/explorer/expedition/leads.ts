// What a visit to a known system could add to the public records, and which stars give fuel.
// Everything here has a position that somebody reported. DOM-free.
import type { Vec3 } from "../camera";
import type { Cube } from "../potential";
import { maxCoordinate, validAddress } from "../url-state";

/** A system with a reported position. */
export interface Place {
	/** Decimal string: addresses exceed 2^53. Only a start can lack one. */
	address?: string;
	name?: string;
	position: Vec3;
	/** Class of the star at which ships arrive, or undefined if nobody reported it. */
	star?: string;
}

/** What the public records lack about a system. Nothing in here is a promise: others may have found it without a report. */
export interface Finds {
	/** Bodies that are in the reported total and in no other record. */
	bodies: number;
	/** Nobody reported how many bodies there are, so how many are missing is unknown. */
	noTotal: boolean;
	/** Known bodies without a class or a complete scan. */
	details: number;
	/** Planets that a scan reported as unmapped. */
	unmapped: number;
	/** Landable bodies without a footfall in a recent scan. */
	footfalls: number;
}

export interface Lead extends Place {
	address: string;
	finds: Finds;
	/** When somebody there last reported anything. Undefined if no report has a date. */
	seenAt?: string;
	/** Only plotted routes name the system. */
	routeOnly?: boolean;
	/** The oldest report behind `unmapped` and `footfalls`. */
	claimsAt?: string;
}

/**
 * What one find counts for in the choice of a tour. These are preferences and not
 * probabilities: a missing body counts once, a missing total as much as four, because
 * a honk settles it and the bodies behind it are unknown, and what only needs a closer
 * look at a known body counts less.
 */
export const weights = { bodies: 1, noTotal: 4, details: 0.5, unmapped: 0.25, footfalls: 0.25 } as const;
export const pointsOf = ({ bodies, noTotal, details, unmapped, footfalls }: Finds) =>
	bodies * weights.bodies + Number(noTotal) * weights.noTotal + details * weights.details + unmapped * weights.unmapped + footfalls * weights.footfalls;

export const noFinds: Finds = { bodies: 0, noTotal: false, details: 0, unmapped: 0, footfalls: 0 };

/** The arrival stars that fill a tank: O, B, A, F, G, K and M with their giants. T Tauri, Herbig, dwarf and dead stars do not. */
export const fuelStars = ["O", "B", "A", "F", "G", "K", "M", "B_supergiant", "A_supergiant", "F_supergiant", "G_supergiant", "K_giant", "M_giant", "M_supergiant"] as const;
const fuels = new Set<string>(fuelStars);
export type Fuel = "yes" | "no" | "unknown";
/** An unknown class is never taken for one that gives fuel. */
export const fuelAt = ({ star }: Place): Fuel => star === undefined ? "unknown" : fuels.has(star) ? "yes" : "no";

type Raw = Readonly<Record<string, unknown>>;
const record = (value: unknown): Raw => typeof value === "object" && value !== null && !Array.isArray(value) ? value as Raw : {};
const text = (value: unknown) => typeof value === "string" && value.trim() ? value.trim() : undefined;
const count = (value: unknown) => typeof value === "number" && Number.isSafeInteger(value) && value > 0 ? value : 0;

/** Reads the address, position and star of a row of a search for systems. Without a real position there is no place. */
export function parsePlace(value: unknown): Place & { address: string } | undefined {
	const row = record(value), at = row.position_ly;
	if (typeof row.address !== "string" || !validAddress(row.address) || !Array.isArray(at) || at.length !== 3) return;
	if (!at.every(value => typeof value === "number" && Math.abs(value) <= maxCoordinate)) return;
	const [x, y, z] = at as number[];
	return { address: row.address, name: text(row.name), position: { x, y, z }, star: text(row.star_class) };
}

/** Reads what is missing in a system, from `catalog`, `survey` or, without both, the facts of the system alone. */
export function parseLead(value: unknown): Lead | undefined {
	const place = parsePlace(value);
	if (!place) return;
	const row = record(value), catalog = record(row.catalog), survey = record(row.survey), state = text(catalog.state);
	const seenAt = text(row.updated_at);
	return {
		...place, seenAt, routeOnly: catalog.route_only === true || undefined, claimsAt: text(catalog.oldest_claim_at) ?? text(survey.oldest_claim),
		finds: {
			bodies: state === "missing_bodies" ? count(catalog.gap) : 0,
			noTotal: state ? state === "undated" || state === "no_total" : row.body_count == null || !seenAt,
			details: count(catalog.lacking_detail),
			unmapped: count(catalog.unmapped) || count(survey.unmapped),
			footfalls: count(catalog.footfalls) || count(survey.footfalls),
		},
	};
}

/** Two reads can find one system. They describe the same records, so the larger number of each kind is right and never the sum. */
export function mergeLeads(leads: readonly Lead[]): Lead[] {
	const all = new Map<string, Lead>();
	for (const lead of leads) {
		const other = all.get(lead.address);
		all.set(lead.address, !other ? lead : {
			...other, name: other.name ?? lead.name, star: other.star ?? lead.star, seenAt: other.seenAt ?? lead.seenAt,
			routeOnly: other.routeOnly ?? lead.routeOnly, claimsAt: other.claimsAt ?? lead.claimsAt,
			finds: {
				bodies: Math.max(other.finds.bodies, lead.finds.bodies), noTotal: other.finds.noTotal || lead.finds.noTotal,
				details: Math.max(other.finds.details, lead.finds.details), unmapped: Math.max(other.finds.unmapped, lead.finds.unmapped),
				footfalls: Math.max(other.finds.footfalls, lead.finds.footfalls),
			},
		});
	}
	return [...all.values()];
}

export const distance = (a: Vec3, b: Vec3) => Math.hypot(a.x - b.x, a.y - b.y, a.z - b.z);

const axes = ["x", "y", "z"] as const;
export const contains = ({ low, high }: Cube, at: Vec3) => axes.every((axis, i) => at[axis] >= low[i] && at[axis] < high[i]);
/** The nearest and the farthest that a system somewhere in a cube can be. Its middle says nothing about where it is. */
export function reach({ low, high }: Cube, from: Vec3) {
	const near = axes.map((axis, i) => Math.max(low[i] - from[axis], from[axis] - high[i], 0));
	const far = axes.map((axis, i) => Math.max(Math.abs(low[i] - from[axis]), Math.abs(high[i] - from[axis])));
	return { least: Math.hypot(...near), most: Math.hypot(...far) };
}
/** The point of a cube that is the nearest to another one. */
export const nearestIn = ({ low, high }: Cube, to: Vec3): Vec3 =>
	Object.fromEntries(axes.map((axis, i) => [axis, Math.max(low[i], Math.min(high[i], to[axis]))])) as unknown as Vec3;

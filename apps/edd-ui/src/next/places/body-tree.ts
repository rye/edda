// The bodies of a system by what they orbit.
import { isRing } from "../orrery/looks";
import type { Body, Ring } from "./api";

export interface Orbiting { body: Body; children: Orbiting[]; /** How many bodies it goes around, with barycenters. */ depth: number }

const collator = new Intl.Collator("en", { numeric: true });
export const isBody = (body: Body) => body.kind !== "barycenter";

/**
 * Bodies below the one they orbit. One whose parent nobody reported is at the top, and so is
 * the first of several that orbit each other, which only wrong data can say.
 */
export function bodyTree(bodies: readonly Body[]): Orbiting[] {
	const known = new Map(bodies.map(body => [body.body_id, body]));
	const parentOf = (body: Body) => body.parent_id != null && body.parent_id !== body.body_id ? known.get(body.parent_id) : undefined;
	const circular = (body: Body) => {
		const seen = new Set<number>([body.body_id]);
		for (let parent = parentOf(body); parent; parent = parentOf(parent)) {
			if (parent.body_id === body.body_id) return body.body_id === Math.min(...seen);
			if (seen.has(parent.body_id)) return false;
			seen.add(parent.body_id);
		}
		return false;
	};
	const children = new Map<number | undefined, Body[]>();
	for (const body of known.values()) {
		const parent = circular(body) ? undefined : parentOf(body)?.body_id;
		children.set(parent, [...children.get(parent) ?? [], body]);
	}
	const nearest = (node: Orbiting): number => node.body.arrival_ls ?? Math.min(Infinity, ...node.children.map(nearest));
	const branch = (parent: number | undefined, depth: number): Orbiting[] => (children.get(parent) ?? [])
		.map(body => ({ body, depth, children: branch(body.body_id, depth + 1) }))
		// Belts of missing distances stay in the order of their names.
		.sort((a, b) => Number(a.body.kind !== "star") - Number(b.body.kind !== "star") || collator.compare(a.body.name ?? "", b.body.name ?? "") || nearest(a) - nearest(b) || a.body.body_id - b.body.body_id);
	return branch(undefined, 0);
}

export const signalCount = (body: Body, name: string) => body.signals?.filter(signal => signal.name === name && !signal.ring).reduce((sum, signal) => sum + (signal.count ?? 0), 0) ?? 0;
const surface = new Set(["biological", "geological", "human", "guardian", "thargoid", "other", "planet_anomaly", "mining_location"]);
/** The genera that a surface scan found. Counts are of the kinds of signal, so these have none. */
export const genera = (body: Body) => (body.signals ?? []).filter(signal => !signal.ring && !surface.has(signal.name)).map(({ name }) => name);
export const surfaceSignals = (body: Body) => (body.signals ?? []).filter(signal => !signal.ring && surface.has(signal.name));
/** Those of a body by the rule of the orrery, which draws none without a size. Here they are only listed. */
const apart = (rings: boolean) => (body: Body) => (body.rings ?? []).filter(ring => isRing({ ...ring, inner_radius_km: 1, outer_radius_km: 2 }) === rings);
export const realRings = apart(true), belts = apart(false);
/** "A Ring" of "Velloran Reach B 4 A Ring". Without a name, the ordinal says which one it is: rings count from 1, and belts from 101. */
export const ringName = ({ name, ordinal }: Pick<Ring, "name" | "ordinal">, body?: string | null) =>
	name ? name.startsWith(`${body} `) ? name.slice(body!.length + 1) : name : `${String.fromCharCode(65 + (ordinal - 1) % 100)} ${ordinal > 100 ? "Belt" : "Ring"}`;

/** The rings of a body with hotspots of a mineral, and when somebody reported them. Nobody counted them if `count` is null. */
export const hotspots = (body: Pick<Body, "name" | "rings" | "signals">, mineral: string) => (body.signals ?? []).flatMap(({ name, ring: ordinal, count = null }) => {
	if (name !== mineral || ordinal == null) return [];
	const ring = body.rings?.find(ring => ring.ordinal === ordinal);
	return [{ ring: ringName({ name: ring?.name, ordinal }, body.name), type: ring?.class ?? undefined, count, at: ring?.signals_at ?? undefined }];
});

export const lifeWorlds = new Set(["earth_like", "water_world", "ammonia_world"]);
export const filters = {
	landable: { label: "Landable", test: (body: Body) => body.landable === true },
	life: { label: "Signs of life", test: (body: Body) => signalCount(body, "biological") > 0 || genera(body).length > 0 || /life$|^earth_like$/.test(body.class ?? "") },
	rings: { label: "With rings", test: (body: Body) => realRings(body).length > 0 },
	valuable: { label: "Worth mapping", test: (body: Body) => lifeWorlds.has(body.class ?? "") || body.terraforming === "terraformable" },
} as const;
export type BodyFilter = keyof typeof filters;

/** "B 4 a" of "Velloran Reach B 4 a". A star with the system's own name keeps it. */
export const shortName = (body: Body, system: string) => {
	const name = body.name ?? undefined;
	if (!name) return body.kind === "barycenter" ? "Shared orbit" : "Unnamed body";
	return name.startsWith(`${system} `) ? name.slice(system.length + 1) : name;
};

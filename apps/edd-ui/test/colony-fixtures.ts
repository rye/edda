// Made-up bodies for the rules of colonies.
import { settingOf, type Reserve, type Setting } from "../src/next/colony/bodies";
import { buildingOf } from "../src/next/colony/buildings";
import type { Placed } from "../src/next/colony/links";
import type { Body } from "../src/next/places/api";

const scanned_at = "2026-05-01T12:00:00Z";
/** A planet of which everything is known, and nothing is special. */
export const planet = (body_id: number, name: string, more: Partial<Body> = {}): Body => ({
	body_id, name, kind: "planet", parent_id: 0, class: "rocky", landable: true, arrival_ls: 100 * body_id, volcanism: "none", terraforming: "none",
	tidally_locked: false, signals: [{ name: "other", count: 1, ring: null }], scanned_at, ...more,
} as Body);
export const star = (more: Partial<Body> = {}): Body => ({ body_id: 0, name: "Ossa A", kind: "star", class: "K", arrival_ls: 0, scanned_at, ...more });
export const setting = (bodies: Body[], reserve: Reserve | null = "common", ...rest: [corrections?: Parameters<typeof settingOf>[1]]): Setting =>
	settingOf({ name: "Ossa", bodies: bodies.some(({ kind }) => kind === "star") ? bodies : [star(), ...bodies] }, rest[0], reserve);

/** "refinery_hub@2" is a Refinery Hub at body 2. Its ID is its place in the list. */
export const place = (...list: string[]): Placed[] => list.map((entry, index) => {
	const [id, body] = entry.split("@"), building = buildingOf(id!);
	if (!building) throw new Error(`no building ${id}`);
	return { id: String(index), name: `${building.name} ${index}`, building, body: Number(body) };
});

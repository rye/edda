// A made-up server that plans tours. No name, number or place in here is from a real journal or a real region.
import type { Gap, GrandTour, RouteStop, Seconds, Sight, Task, TourStop } from "../src/next/explorer/expedition/tour";

const DAY = 86_400_000;
const ago = (days: number) => new Date(Date.now() - days * DAY).toISOString();
const span = (likely: number, low = .75, high = 1.5): Seconds => ({ low: likely * low, likely, high: likely * high });
const add = (all: readonly Seconds[]): Seconds => all.reduce((sum, { low, likely, high }) => ({ low: sum.low + low, likely: sum.likely + likely, high: sum.high + high }), { low: 0, likely: 0, high: 0 });
const jumpTime = 52;

const planet = (system: string, id: string, body: string, kind: string, arrival_ls: number, days: number, more = {}) =>
	({ body_id: id, body: `${system} ${body}`, class: kind, arrival_ls, gravity_g: .41, biological: null, reported_at: ago(days), ...more });
const map = (system: string, id: string, body: string, kind: string, arrival_ls: number, credits: number, days: number, maybe_first: boolean, more = {}): Task =>
	({ what: "map", ...planet(system, id, body, kind, arrival_ls, days, more), credits, maybe_first, seconds: span(120 + arrival_ls ** .5 * 6) });
const land = (system: string, id: string, body: string, kind: string, arrival_ls: number, days: number, more = {}): Task =>
	({ what: "land", ...planet(system, id, body, kind, arrival_ls, days, more), seconds: span(330) });
const find = (state: Gap, reported_total: number | null, missing: number | null, route_only: boolean, days: number | null): Task =>
	({ what: "find", state, reported_total, missing, route_only, reported_at: days === null ? null : ago(days), seconds: span(35 + (reported_total ?? 8) * 7) });

const see = (sight: Sight, name: string, body: string | null, kind: string, arrival_ls: number, days: number, more: Partial<Extract<Task, { what: "see" }>> = {}): Task => ({
	what: "see", sight, body_id: body && "4", body: body && `${name} ${body}`, class: kind, arrival_ls, gravity_g: null, biological: null, reported_at: ago(days), landable: null, ring_radii: null,
	companion: null, companion_km: null, credits: null, ...more, seconds: span(body ? 300 : 120),
});

interface Place { address: string; name: string; at: readonly [number, number, number]; tasks: Task[] }
const system = (n: number, name: string, at: Place["at"], tasks: (name: string) => Task[]): Place => ({ address: String(90000001000 + n), name, at, tasks: tasks(name) });

export const tourStart = { address: "90000000001", name: "Synthuea Start", at: [0, 0, 0] as const };
const payday = [
	system(1, "Synthuea KL-3 d9", [32, 6, 41], name => [map(name, "4", "3", "water_world", 412, 2_840_000, 63, true), map(name, "5", "4", "high_metal_content", 1210, 1_310_000, 63, false)]),
	system(2, "Synthuea KL-3 d14", [71, -4, 58], name => [map(name, "11", "6 a", "earth_like", 1904, 3_120_000, 210, false, { biological: 3 })]),
	system(3, "Veyrith Sector QT-R b4-1", [88, 2, 14], name => [map(name, "2", "2", "ammonia_world", 88, 1_750_000, 12, true)]),
];
const firsts = [
	system(5, "Synthuea AB-1 c22", [-24, 3, 37], () => [find("unscanned", null, null, true, null)]),
	system(7, "Synthuea AB-1 c31", [-41, 6, 45], () => [find("unscanned", null, null, false, 2600)]),
	system(4, "Synthuea AB-1 c7", [-58, 9, 49], () => [find("missing_bodies", 14, 9, false, 480)]),
	system(6, "Synthuea WM-K d8", [-71, -12, 80], name => [land(name, "7", "5 a", "rocky", 640, 34, { biological: 2 }), land(name, "9", "5 c", "icy", 655, 34)]),
];
const sights = [
	system(11, "Synthuea RT-V d2-10", [24, 3, 21], name => [see("neutron_star", name, null, "neutron_star", 0, 90)]),
	system(12, "Synthuea NB-K c9-3", [58, -8, 40], name => [see("close_pair", name, "3 a", "icy", 1210, 400, { companion: `${name} 3 b`, companion_km: 8976, landable: true }), see("water_world", name, "5", "water_world", 2055, 400, { credits: 1_130_000 })]),
	system(13, "Synthuea HX-T d3", [97, 5, 66], name => [see("earth_like", name, "4", "earth_like", 612, 1200, { credits: 1_240_000, ring_radii: 3.1 })]),
	system(14, "Veyrith Sector LC-V b2-5", [122, -2, 83], name => [see("ringed_ground", name, "2 a", "rocky_ice", 340, 45, { landable: true, ring_radii: 2.4, biological: 4 })]),
];
const market = { address: "90000001100", name: "Port Meridian", at: [40, -3, -22] as const };

const between = (from: readonly number[], to: readonly number[], share: number) => from.map((value, axis) => value + (to[axis] - value) * share);
/** A route in jumps of 30 light-years, with a fuel star at every other stop. */
function route(from: readonly number[], to: Pick<Place, "address" | "name" | "at">): RouteStop[] {
	const length = Math.hypot(...to.at.map((value, axis) => value - from[axis])), jumps = length ? Math.ceil(length / 27) : 0;
	return Array.from({ length: jumps }, (_, i) => {
		const last = i === jumps - 1, fuel = i % 2 === 0;
		return {
			address: last ? to.address : `${to.address}${i}`, name: last ? to.name : `Synthuea ${"RSTUVWXYZ"[i]}${to.address.at(-1)}-${i} e${i * 3 + 2}`, position_ly: between(from, to.at, (i + 1) / jumps),
			star_class: fuel ? "K" : "L", scoopable: fuel, jump_ly: length / jumps, boost: null,
		};
	});
}

/** The plan for a request, as the server's answer. `change` makes it an odd one. */
export function tourAnswer(body: Record<string, unknown>, change: Partial<GrandTour> = {}): GrandTour {
	const asked = body as { aim: GrandTour["aim"]; minutes?: number; stops?: { address: string; pinned: boolean }[]; dropped?: string[]; sell?: boolean; to_system?: string; look_for?: GrandTour["look_for"] };
	const order = new Map(asked.stops?.map(({ address }, i) => [address, i])), pinned = new Set(asked.stops?.filter(stop => stop.pinned).map(({ address }) => address));
	const all = asked.aim === "first_light" ? firsts : asked.aim === "scenic_route" ? sights : payday;
	const places = all.filter(({ address }) => !asked.dropped?.includes(address)).sort((a, b) => (order.get(a.address) ?? 99) - (order.get(b.address) ?? 99));
	const stops: TourStop[] = [];
	let from: readonly number[] = tourStart.at;
	const visit = (place: Pick<Place, "address" | "name" | "at">, more: Pick<TourStop, "role" | "tasks" | "sell_at" | "stay">) => {
		const jumps = route(from, place);
		stops.push({ address: place.address, name: place.name, position_ly: place.at, pinned: pinned.has(place.address), jumps: jumps.length, route: jumps, travel: span(jumps.length * jumpTime), ...more });
		from = place.at;
	};
	for (const place of places) visit(place, { role: "visit", tasks: place.tasks, sell_at: null, stay: add(place.tasks.map(({ seconds }) => seconds)) });
	if (asked.sell) visit(market, { role: "sell", tasks: [], stay: span(260), sell_at: { id: "77", name: "Calloway Dock", type: "coriolis", arrival_ls: 412, largest_pad: "large", updated_at: ago(3) } });
	if (asked.to_system) visit({ address: asked.to_system, name: "Velloran Reach", at: [140, 0, 90] }, { role: "destination", tasks: [], stay: span(0), sell_at: null });
	const tasks = stops.flatMap(({ tasks }) => tasks), maps = tasks.filter(task => task.what === "map"), finds = tasks.filter(task => task.what === "find"), jumps = stops.reduce((sum, { jumps }) => sum + jumps, 0);
	const budget = asked.minutes === undefined ? null : asked.minutes * 60;
	return {
		aim: asked.aim, look_for: asked.look_for ?? ({ first_light: "firsts", scenic_route: "sights", payday: "credits" } as const)[asked.aim], start: { address: tourStart.address, position_ly: tourStart.at }, stops,
		end: asked.to_system ? "destination" : asked.sell ? "sells" : "anywhere", is_plotted: true, is_best_so_far: false, is_search_cut_short: false, is_full: false, is_history_known: true, is_out_of_range: false, is_over: false,
		jumps, direct_jumps: asked.to_system ? 7 : null, time: add(stops.flatMap(({ travel, stay }) => [travel, stay])), budget_seconds: budget, reserve_seconds: asked.aim === "payday" && budget ? budget / 10 : 0,
		worth: {
			credits: maps.reduce((sum, { credits }) => sum + credits, 0), planets_to_map: maps.length, maybe_first_maps: maps.filter(({ maybe_first }) => maybe_first).length,
			systems_to_scan: finds.length, unscanned_systems: finds.filter(({ state }) => state === "unscanned").length, sights: tasks.filter(({ what }) => what === "see").length, missing_bodies: finds.reduce((sum, { missing }) => sum + (missing ?? 0), 0), maybe_first_footfalls: tasks.filter(({ what }) => what === "land").length,
		},
		pace: { jump: { ...span(jumpTime), samples: 214, is_own: true }, find: { ...span(7), samples: 31, is_own: true }, map: { ...span(1), samples: 6, is_own: false }, land: { ...span(240), samples: 0, is_own: false } },
		choices: 41, ...change,
	};
}

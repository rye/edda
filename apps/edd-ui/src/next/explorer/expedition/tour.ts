// A Grand Tour: what somebody asks for, what the server answers, and the words for both. DOM-free apart from the
// storage that remembers the form. docs/GRAND-TOUR.md
import { number } from "../../feeds";
import { classWords } from "../../places/names";
import type { SearchRequest } from "../../search-api";
import type { Vec3 } from "../camera";
import type { Route } from "./draw";
import type { NewStop, TripLeg } from "./progress";
import { creditsText, playedText } from "./trail";
import { ly, plural } from "./words";

export const tourPath = "/v1/dashboard/search/galaxy/grand-tour";

export type TourAim = "payday" | "first_light" | "scenic_route";
export type Find = "credits" | "new_bodies" | "footfalls" | "firsts" | "sights";
export type Pad = "small" | "medium" | "large";
/** What a system lacks in the public records: any star or planet, how many there are, or some of them. */
export type Gap = "unscanned" | "no_total" | "missing_bodies";
export type Sight = "black_hole" | "wolf_rayet" | "neutron_star" | "white_dwarf" | "earth_like" | "ammonia_world" | "water_world" | "close_pair" | "ringed_ground" | "wide_rings" | "life";

/** Seconds that something probably takes, with a low and a high estimate. */
export interface Seconds { low: number; likely: number; high: number }
/** One number of the pace. `is_own` is from the commander's journal, and anything else is a guess. */
export interface Rate extends Seconds { samples: number; is_own: boolean }
export interface TaskBody {
	body_id: string; body: string | null; class: string | null; arrival_ls: number | null; gravity_g: number | null;
	/** Null if nobody counted. */
	biological: number | null; reported_at: string | null; seconds: Seconds;
}
export type Task =
	| TaskBody & { what: "map"; credits: number; maybe_first: boolean }
	| TaskBody & { what: "land" }
	/** Without a `body_id` it is the arrival star. */
	| Omit<TaskBody, "body_id"> & {
		what: "see"; sight: Sight; body_id: string | null; landable: boolean | null; /** How far the rings reach, in radii of the planet. */ ring_radii: number | null;
		/** The other planet of a close pair, and what is between their centers. */
		companion: string | null; companion_km: number | null; credits: number | null;
	}
	| { what: "find"; state: Gap; reported_total: number | null; missing: number | null; route_only: boolean; reported_at: string | null; seconds: Seconds };
export interface RouteStop { address: string; name: string | null; position_ly: readonly number[]; star_class: string | null; scoopable: boolean | null; jump_ly: number | null; boost: number | null }
export interface TourStop {
	role: "visit" | "sell" | "destination";
	address: string; name: string | null; position_ly: readonly number[]; pinned: boolean; tasks: Task[];
	sell_at: { id: string | null; name: string | null; type: string | null; arrival_ls: number | null; largest_pad: string | null; updated_at: string | null } | null;
	jumps: number;
	/** The stops of the plotted route to here, this one included. Null if `jumps` is an estimate. */
	route: RouteStop[] | null;
	travel: Seconds; stay: Seconds;
}
export interface GrandTour {
	aim: TourAim; look_for: Find;
	start: { address: string; position_ly: readonly number[] };
	stops: TourStop[];
	end: "anywhere" | "sells" | "nowhere_to_sell" | "destination";
	is_plotted: boolean; /** A route or the planner was cut short. */ is_best_so_far: boolean; /** Not everything around was looked at. */ is_search_cut_short: boolean;
	/** It can't have more stops, although much of the time is left. */
	is_full: boolean;
	/** Whether the journal could be read. If not, the plan is for somebody of whom nothing is known. */
	is_history_known: boolean;
	is_out_of_range: boolean; is_over: boolean;
	/** `direct_jumps` is null if the straight way could not be plotted. */
	jumps: number; direct_jumps: number | null; time: Seconds; budget_seconds: number | null; reserve_seconds: number;
	worth: { credits: number; planets_to_map: number; maybe_first_maps: number; systems_to_scan: number; unscanned_systems: number; missing_bodies: number; maybe_first_footfalls: number; sights: number };
	pace: { jump: Rate; find: Rate; map: Rate; land: Rate };
	choices: number;
}

// What is in the form.

/** What is in the fields, as text. */
export interface TourForm {
	aim: TourAim; minutes: string; extra: string; range: string; scoop: string; look: Find; sell: boolean; /** Empty for the pad that the ship needs. */ pad: "" | "medium" | "large"; arrival: string;
	remnants: boolean; neutron: boolean; dwarf: boolean;
	/** The ship that the range is for. Another one has another range. */
	ship: string;
}
export const usualTour: TourForm = {
	aim: "payday", minutes: "120", extra: "10", range: "", scoop: "4", look: "firsts", sell: false, pad: "", arrival: "10000", remnants: false, neutron: false, dwarf: false, ship: "",
};

/** The limits of each number: least, most, whether it can have a fraction, and what it is. */
export const tourLimits = {
	minutes: [10, 1440, false, "the minutes to play"], extra: [0, 200, false, "a number of jumps"], range: [1, 500, true, "a jump range"],
	scoop: [1, 100, false, "a number of jumps"], arrival: [1, 10_000_000, false, "a distance"],
} as const;
export type TourNumber = keyof typeof tourLimits;
export type TourProblems = Partial<Record<TourNumber | "from" | "to", string>>;

export interface Spot { address: string; name: string; position: Vec3 }
export type Place = Pick<Spot, "address" | "name">;
/** What the player changed in the plan. A pin stays until they take it back, also if a plan can't have it. */
export interface Edits { pinned: readonly Place[]; dropped: readonly Place[] }
export const noEdits: Edits = { pinned: [], dropped: [] };

/** Which fields the aim leaves empty if somebody wants. */
export const isOptional = (field: TourNumber, aim: TourAim) => field === "scoop" || field === "minutes" && aim === "scenic_route";

/**
 * The request for what is in the form. `order` has the stops of the plan before, in the order to keep. Without it, only
 * the pinned ones are sure to come again. `pad` is the one that the ship needs, if it is known.
 */
export function readTour(form: TourForm, range: string, from: Pick<Spot, "address"> | "commander" | undefined, to: Spot | undefined, { pinned, dropped }: Edits, pad?: Pad, order?: readonly string[]):
	{ request: SearchRequest } | { problems: TourProblems } {
	const problems: TourProblems = {}, values: Partial<Record<TourNumber, number>> = {}, { aim } = form, scenic = aim === "scenic_route";
	for (const field of Object.keys(tourLimits) as TourNumber[]) {
		if (field === "extra" && !scenic) continue;
		const [least, most, fraction, what] = tourLimits[field], text = (field === "range" ? range : form[field]).trim(), value = Number(text);
		if (!text) {
			if (!isOptional(field, aim)) problems[field] = `Enter ${what}.`;
			continue;
		}
		if (!(value >= least && value <= most) || !fraction && !Number.isInteger(value)) problems[field] = `Enter ${fraction ? "a number" : "a whole number"} from ${number(least)} to ${number(most)}.`;
		values[field] = value;
	}
	if (!from) problems.from = "Choose a system on the map to start from.";
	if (scenic && !to) problems.to = "Choose where you want to go.";
	if (Object.keys(problems).length) return { problems };
	const pins = pinned.map(({ address }) => address), least = form.pad || pad;
	// One that is not in the plan has no place in its order.
	const stops = [...order ?? [], ...pins.filter(address => !order?.includes(address))];
	return { request: { path: tourPath, body: {
		aim, ...from !== "commander" && { from_system: from!.address }, ...to && { to_system: to.address },
		...values.minutes !== undefined && { minutes: values.minutes }, ...scenic && { extra_jumps: values.extra },
		...aim === "first_light" && { look_for: form.look }, ...!scenic && !to && { sell: aim === "payday" || form.sell },
		...least && least !== "small" && { min_pad: least }, max_arrival_ls: values.arrival,
		rules: {
			jump_range_ly: values.range, ...values.scoop !== undefined && { scoopable_every: values.scoop },
			avoid_remnants: !form.remnants, neutron_boost: form.neutron, white_dwarf_boost: form.dwarf,
		},
		stops: stops.map(address => ({ address, pinned: pins.includes(address) })), dropped: dropped.map(({ address }) => address),
	} } };
}

const key = "eddington.grandTour";
/** The last form in this browser. Where a tour began or went is never kept. */
export function rememberedTour(): TourForm {
	const form: Record<string, unknown> = { ...usualTour };
	try {
		const stored = JSON.parse(localStorage.getItem(key) ?? "null") as Record<string, unknown> | null;
		for (const [field, usual] of Object.entries(usualTour)) {
			const value = stored?.[field];
			if (typeof value === typeof usual && (typeof value !== "string" || value.length <= 24)) form[field] = value;
		}
	} catch { /* The browser may disable persistence. */ }
	const known = (field: keyof TourForm, values: readonly string[]) => { if (!values.includes(form[field] as string)) form[field] = usualTour[field]; };
	known("aim", tourAims.map(([aim]) => aim));
	known("look", ["firsts", "new_bodies", "footfalls", "credits"]);
	// It was for the ship of that day.
	form.pad = usualTour.pad;
	return form as unknown as TourForm;
}
export function rememberTour(form: TourForm) {
	try { localStorage.setItem(key, JSON.stringify(form)); } catch { /* The browser may disable persistence. */ }
}

/**
 * How far a ship jumps with a full tank, a little less than it really is. The game writes only the farthest jump, with
 * hardly any fuel, and a lighter ship jumps farther by as much as it is lighter.
 */
export function fullRange(loadout: { max_jump_range_ly: unknown; unladen_mass: unknown; fuel_capacity_main: unknown } | null | undefined): number | undefined {
	const [most, mass, fuel] = [loadout?.max_jump_range_ly, loadout?.unladen_mass, loadout?.fuel_capacity_main].map(value => value == null ? NaN : Number(value));
	const range = Math.floor(most * mass / (mass + fuel) * 10) / 10;
	return range >= 1 && range <= 500 ? range : undefined;
}

/** What is left of the time that a leg was planned for. Undefined if it had none. */
export function minutesLeft(leg: Pick<TripLeg, "minutes" | "played_seconds"> | undefined): number | undefined {
	return leg?.minutes == null ? undefined : Math.max(0, Math.round(leg.minutes - leg.played_seconds / 60));
}

// The words for a plan.

export const tourAims: readonly (readonly [TourAim, title: string, note: string])[] = [
	["payday", "Payday", "Planets that pay for a scan and a map, and a place to sell at the end."],
	["first_light", "First Light", "Systems with gaps in the public records, stars without any scan first. You may be the first there."],
	["scenic_route", "Scenic Route", "The way to a system, with sights that are worth a few more jumps."],
];

export const minutesText = (minutes: number) => playedText(minutes * 60);
export const aboutText = (seconds: number) => `${seconds < 60 ? "" : "about "}${playedText(seconds)}`;
/** "1 h 10 min to 2 h" */
export function spanText({ low, high }: Seconds): string {
	const [from, to] = [playedText(low), playedText(high)];
	return from === to ? from : `${from} to ${to}`;
}

export const placeName = ({ name, address }: Pick<TourStop, "name" | "address">) => name ?? `System ${address}`;
export const vecOf = ([x, y, z]: readonly number[]): Vec3 => ({ x, y, z });

/** "planet 3 a". The name of its system is above it already. */
export function bodyName({ body, body_id }: Pick<TaskBody, "body" | "body_id">, system: string | null): string {
	if (!body) return `body ${body_id}`;
	return system && body.startsWith(`${system} `) ? `planet ${body.slice(system.length + 1)}` : body;
}

/** What there is to see, and why it is worth a look. */
const sights: Readonly<Record<Sight, readonly [see: string, why: string]>> = {
	black_hole: ["the black hole", "one of the rarest sights, and it bends the light behind it"],
	wolf_rayet: ["the Wolf-Rayet star", "a rare star, hot and bright, that blows its own gas away"],
	neutron_star: ["the neutron star", "tiny and rare, with bright cones of light"],
	white_dwarf: ["the white dwarf", "the small bright core that a star left behind"],
	earth_like: ["the Earth-like world", "one of the rarest planets, with seas and air like home"],
	ammonia_world: ["the ammonia world", "a rare planet with life that needs no water"],
	water_world: ["the water world", "a planet that is nearly all sea"],
	close_pair: ["the close pair", "each fills much of the sky of the other"],
	ringed_ground: ["the rings from the ground", "you can land with the rings above you"],
	wide_rings: ["the wide rings", "few rings reach so far out"],
	life: ["the life", "many kinds of life on one planet"],
};
const isStar = (sight: Sight) => ["black_hole", "wolf_rayet", "neutron_star", "white_dwarf"].includes(sight);

/** What to do, in a few words. */
export function taskTitle(task: Task, system: string | null): string {
	if (task.what === "find") return "Honk, then find every body";
	if (task.what === "see") {
		const { sight, body, body_id, companion } = task, [see] = sights[sight];
		if (body_id === null) return `See ${see}`;
		const name = bodyName({ body, body_id }, system);
		if (isStar(sight)) return `See ${see}, ${name.replace(/^planet /, "star ")}`;
		if (sight === "close_pair") return `See ${see}, ${companion ? `${name.replace(/^planet /, "planets ")} and ${bodyName({ body: companion, body_id }, system).replace(/^planet /, "")}` : name}`;
		return `See ${see}${["life", "ringed_ground", "wide_rings"].includes(sight) ? " of" : ","} ${name}`;
	}
	return `${task.what === "map" ? "Scan and map" : "Land and walk on"} ${bodyName(task, system)}`;
}

/** Why it is worth it. It never says more than the reports do. */
export function taskReason(task: Task): string {
	if (task.what === "find") {
		if (task.missing) return `${number(task.missing)} of ${plural(task.reported_total ?? task.missing, "body", "bodies")} ${task.missing === 1 ? "is" : "are"} missing from the public records`;
		if (task.state !== "unscanned") return "Nobody has reported how many bodies there are";
		return task.route_only ? "Known only from plotted routes, with no report from there" : "The public records have no scan of anything here";
	}
	if (task.what === "see") {
		const { sight, body_id, companion_km, ring_radii, biological, landable, credits } = task, [, why] = sights[sight];
		const facts = [
			companion_km !== null && `${number(companion_km)} km between their centers`, ring_radii !== null && !isStar(sight) && `rings ${number(ring_radii, 1)} times as wide as the planet`,
			biological && plural(biological, "biological signal"), body_id !== null && landable && sight !== "ringed_ground" && "you can land", credits !== null && `about ${creditsText(credits)} for a scan and a map`,
		];
		return [`${why[0].toUpperCase()}${why.slice(1)}`, ...facts].filter(Boolean).join(" · ");
	}
	const what = classWords({ kind: "planet", class: task.class });
	const life = task.biological ? plural(task.biological, "biological signal") : undefined;
	const why = task.what === "map" ? [`about ${creditsText(task.credits)}`, task.maybe_first && "reported as not mapped yet"] : ["reported without footprints", task.gravity_g !== null && `${number(task.gravity_g, 2)} g`];
	return [what, ...why, life].filter(Boolean).join(" · ");
}

/** What all of it could bring, best first. */
export function worthText({ worth: { credits, planets_to_map, maybe_first_maps, systems_to_scan, unscanned_systems, missing_bodies, maybe_first_footfalls, sights } }: GrandTour): string[] {
	const partly = systems_to_scan - unscanned_systems;
	return [
		sights && plural(sights, "sight"),
		planets_to_map && `${plural(planets_to_map, "planet")} to map for about ${creditsText(credits)}`,
		maybe_first_maps && `${maybe_first_maps === planets_to_map ? "all" : number(maybe_first_maps)} reported as not mapped yet`,
		unscanned_systems && `${plural(unscanned_systems, "system")} without any scan on file`,
		partly && `${plural(partly, "system")} with some bodies on file${missing_bodies ? `, and at least ${number(missing_bodies)} missing` : ""}`,
		maybe_first_footfalls && `${plural(maybe_first_footfalls, "chance")} of a first footfall`,
	].filter(text => typeof text === "string");
}

/** "3 jumps", or that it is only an estimate. */
export const jumpsText = ({ jumps, route }: Pick<TourStop, "jumps" | "route">) => !jumps ? "You are there" : route ? plural(jumps, "jump") : `About ${plural(jumps, "jump")}, not plotted`;

const paces: readonly (readonly [keyof GrandTour["pace"], title: string, unit: "time" | "times"])[] = [
	["jump", "A jump", "time"], ["find", "Each body to find in a system", "time"], ["map", "Flying to a planet and mapping it", "times"], ["land", "Landing and stepping out", "time"],
];
const shortTime = (seconds: number) => seconds < 90 ? `${number(seconds)} s` : `${number(seconds / 60, 1)} min`;
/** What each number of the pace is, and where it comes from. */
export const paceRows = ({ pace }: GrandTour) => paces.map(([name, title, unit]) => {
	const { likely, samples, is_own } = pace[name];
	return { name, title, value: unit === "time" ? shortTime(likely) : `${number(likely, 1)} × the usual time`, source: is_own ? `Your pace, from ${number(samples)} times` : "A guess", isOwn: is_own };
});
export const isGuess = ({ pace, stops }: GrandTour) => {
	const does = (what: Task["what"]) => stops.some(({ tasks }) => tasks.some(task => task.what === what));
	// How long somebody looks at a sight is always one.
	return !pace.jump.is_own || does("see") || does("map") && !pace.map.is_own || does("find") && !pace.find.is_own || does("land") && !pace.land.is_own;
};

/** The plan on the map: solid lines along the plotted jumps, and broken ones where there are none. */
export function tourRoute({ start, stops }: GrandTour): Route {
	return {
		start: vecOf(start.position_ly),
		legs: stops.flatMap(({ route, position_ly }) => (route ?? [{ position_ly }]).map(at => ({ to: { position: vecOf(at.position_ly) }, unverified: !route }))),
		marks: stops.map(({ role, position_ly, address }, i) => ({ position: vecOf(position_ly), address, label: role === "visit" ? `Stop ${i + 1}` : role === "sell" ? "Sell here" : "Destination" })),
	};
}

/** The most text that the server keeps with a stop. */
const mostNote = 500;
/** The plan as stops of a trip. Only a stop where every body is to be found is done by finding them. */
export function tourStops({ stops }: GrandTour): NewStop[] {
	return stops.map(({ role, address, name, position_ly: [x, y, z], tasks, sell_at }) => {
		// The trip says by itself that every body of a lead is to be found.
		const does = tasks.map(task => task.what === "find" ? taskReason(task) : `${taskTitle(task, name)} (${taskReason(task)})`).join("; ");
		const note = role === "sell" ? `Sell your data${sell_at?.name ? ` at ${sell_at.name}` : ""}` : role === "destination" ? "Your destination" : does;
		return {
			kind: tasks.some(({ what }) => what === "find") ? "lead" as const : "waypoint" as const, address, name: placeName({ name, address }), position_ly: [x, y, z] as [number, number, number],
			...note && { note: note.length > mostNote ? `${note.slice(0, mostNote - 1)}…` : note },
		};
	});
}

const pads: readonly Pad[] = ["small", "medium", "large"];
/** What to tell about the pads of a place to sell. Nothing if the ship that needs `least` can land there. */
export function padWarning(largest: string | null | undefined, least: Pad | undefined): string | undefined {
	const has = pads.indexOf(largest as Pad);
	if (has < 0) return least === "small" ? undefined : "Nobody has reported its landing pads. Check that your ship fits.";
	return least ? has < pads.indexOf(least) ? `Its largest pad is ${largest}. Your ship needs a ${least} one.` : undefined
		: largest === "large" ? undefined : `Its largest pad is ${largest}. Check that your ship fits.`;
}

/** The systems in their order, for a list outside of the dashboard. */
export const tourList = ({ stops }: GrandTour) => stops.map(placeName).join("\n");
export const jumpText = ({ jump_ly, star_class, scoopable, boost }: RouteStop) => [
	jump_ly !== null && ly(jump_ly), boost !== null && `${number(boost, 1)} × range`,
	star_class ? classWords({ kind: "star", class: star_class }) : "star unknown", scoopable && "gives fuel",
].filter(Boolean).join(" · ");

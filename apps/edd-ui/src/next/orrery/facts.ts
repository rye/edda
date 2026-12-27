/** What is known about a body, in words. Whatever nobody reported is left out, and never shown as 0. */
import { words } from "../words";
import { classKey } from "./looks";
import { KNOWN_DAYS, offsetAt, placeAt } from "./orbits";
import { lightSeconds, stillMotion, tooFast } from "./settings";
import { inPair, kmPerAu, lightSecondsPerAu, type Entry, type OrreryRecord, type Ring, type SystemBody, type SystemModel, type SystemStation } from "./system";

export type Fact = { label: string; value: string; title?: string };

const day = 86_400_000;
const format = (digits: number) => {
	const made = new Intl.NumberFormat("en-US", { maximumFractionDigits: digits });
	return (value: number) => made.format(value);
};
const [whole, tenth, hundredth] = [format(0), format(1), format(2)];
/** As many digits as say something. */
export const rounded = (value: number) => (Math.abs(value) >= 100 ? whole : Math.abs(value) >= 10 ? tenth : hundredth)(value);
const count = (value: number, one: string, many = `${one}s`) => `${whole(value)} ${value === 1 ? one : many}`;

/** Such as `5 days` or `3 months`. */
export const howLong = (days: number) => days < 60 ? count(Math.round(days), "day") : days < 730 ? count(Math.round(days / 30.44), "month") : count(Math.round(days / 365.25), "year");

/** A time in the past or the future, such as `5 days ago`. */
export function fromNow(time: number, now = Date.now()): string {
	const days = Math.round(Math.abs(now - time) / day);
	if (days === 0) return "today";
	const said = howLong(days);
	return time < now ? `${said} ago` : `in ${said}`;
}
export const exactTime = (time: number) => new Date(time).toISOString().replace("T", " ").replace(/:\d+\.\d+Z$/, " UTC");
const reported = (time: string | null | undefined) => {
	const at = time ? Date.parse(time) : NaN;
	return Number.isFinite(at) && at > 0 ? at : undefined;
};

const classes: Record<string, string> = {
	metal_rich: "Metal-rich body", high_metal_content: "High metal content world", rocky: "Rocky body", rocky_ice: "Rocky ice world", icy: "Icy body",
	earth_like: "Earth-like world", water_world: "Water world", ammonia_world: "Ammonia world", water_giant: "Water giant", water_giant_with_life: "Water giant with life",
	gas_giant_with_water_life: "Gas giant with water-based life", gas_giant_with_ammonia_life: "Gas giant with ammonia-based life",
	helium_rich_gas_giant: "Helium-rich gas giant", helium_gas_giant: "Helium gas giant",
	neutron_star: "Neutron star", black_hole: "Black hole", supermassive_black_hole: "Supermassive black hole", exotic: "Exotic star",
	TTS: "T Tauri star", AeBe: "Herbig Ae/Be star",
};

export function className(body: SystemBody): string {
	if (body.kind === "barycenter") return "Barycenter";
	const key = classKey(body.class);
	if (!key) return body.kind === "star" ? "Star of unknown class" : body.kind === "planet" ? "Planet of unknown class" : "Unknown body";
	if (classes[key]) return classes[key];
	const giant = /^gas_giant_class_([1-5])$/.exec(key);
	if (giant) return `Class ${["I", "II", "III", "IV", "V"][+giant[1]! - 1]} gas giant`;
	if (body.kind !== "star") return words(key);
	const kind = `${key.split("_")[0]}${body.subclass ?? ""}`;
	if (/^D/.test(key)) return `White dwarf (${kind})`;
	if (/^W/.test(key)) return `Wolf-Rayet star (${key})`;
	if (/^[LTY]$/.test(key)) return `Brown dwarf (${kind})`;
	const size = /_(super)?giant$/.exec(key);
	return size ? `${kind} ${size[1] ? "supergiant" : "giant"}` : `${kind}${body.luminosity ? ` ${body.luminosity}` : ""} star`;
}

/** What a body or a pair of stars is. */
export function kindName(model: SystemModel, index: number): string {
	const { pair, body } = model.entries[index]!;
	if (!pair) return className(body);
	const stars = model.order.filter(at => model.entries[at]!.kind === "star" && inPair(model, index, at)).length;
	return stars === 2 ? "Pair of stars" : `Group of ${stars} stars`;
}

export function stationType(station: SystemStation) {
	const kind = station.type ?? "";
	return ({ mega_ship: "Megaship", dodec: "Dodec starport", coriolis: "Coriolis starport", orbis: "Orbis starport", ocellus: "Ocellus starport" } as Record<string, string>)[kind]
		?? (kind ? words(kind) : "Station");
}
export const onSurface = (station: SystemStation) => /^(planetary_|settlement|surface_|dockable_planet)/.test(station.type ?? "");

export const ringClass = (ring: Ring) => ring.class ? words(ring.class).replace("Metal rich", "Metal-rich") : "Unknown material";
/** What is left of the name of a ring without that of its body. */
export const ringName = (ring: Ring, body: string) =>
	ring.name?.startsWith(`${body} `) ? ring.name.slice(body.length + 1) : ring.name ?? `Ring ${ring.ordinal}`;

export type RingFacts = { name: string; kind: string; span: string; hotspots: string[] };
export function ringFacts({ body, rings, fullName }: Entry): RingFacts[] {
	return rings.map(ring => ({
		name: ringName(ring, fullName), kind: ringClass(ring),
		span: `${whole(ring.inner_radius_km!)} to ${whole(ring.outer_radius_km!)} km`,
		hotspots: (body.signals ?? []).filter(signal => signal.ring === ring.ordinal).map(signal => signal.count ? `${words(signal.name)} (${signal.count})` : words(signal.name)),
	}));
}

/** Signals on the surface, and the genera of life that a surface scan found. */
export function surfaceSignals(body: SystemBody) {
	const surface = (body.signals ?? []).filter(signal => signal.ring == null);
	return {
		signals: surface.filter(signal => signal.count != null).map(signal => `${words(signal.name)} (${signal.count})`),
		genera: surface.filter(signal => signal.count == null).map(signal => words(signal.name)),
	};
}

/** A distance in astronomical units, in words. */
const distance = (au: number) => au * lightSecondsPerAu >= 1 ? lightSeconds(au * lightSecondsPerAu) : `${whole(au * kmPerAu)} km`;
const exactDistance = (au: number) => `${rounded(au)} au, or ${whole(au * kmPerAu)} km`;
const inYears = (days: number) => days < 2 ? `${tenth(days * 24)} hours` : days < 1_000 ? `${tenth(days)} days` : `${rounded(days / 365.25)} years`;

/** The two of a pair if somebody has reported how they circle each other. */
function circling({ entries, orrery: { nodes } }: SystemModel, index: number) {
	const [one, other] = entries[index]!.pair?.map(at => nodes[at]!) ?? [];
	return one && other && nodes[one.partner] === other ? [one, other] as const : undefined;
}
/** How many days an orbit takes, whether or not anybody knows where on it the body is. */
function reportedDays({ orbital_period_days: days }: SystemBody): number | undefined {
	return days && Number.isFinite(days) ? Math.abs(days) : undefined;
}
/** How long the two of a pair take to circle each other, in days, if what was reported of both agrees. */
export function pairPeriod({ entries }: SystemModel, index: number): number | undefined {
	const [one, other] = entries[index]!.pair?.map(at => reportedDays(entries[at]!.body)) ?? [];
	return one && other && Math.abs(one - other) <= 1e-5 * one ? one : undefined;
}
/** Whether one can see the two of a pair move, for which somebody has to know where they are. */
export const pairMoves = (model: SystemModel, index: number) => !!circling(model, index)?.every(node => Number.isFinite(node.phase));
/** What keeps a pair from having all of its facts, although somebody has reported both orbits. */
export function pairNote(model: SystemModel, index: number): string | undefined {
	const { entries, orrery: { nodes } } = model, { pair } = entries[index]!;
	if (!pair || circling(model, index) || pair.some(at => nodes[at]!.orbit === "unknown")) return undefined;
	const whole = pair.every(at => { const { body } = entries[at]!; return [body.orbital_period_days, body.eccentricity, body.inclination_deg, body.ascending_node_deg, body.periapsis_deg].every(value => value != null); });
	return `${whole ? "The reports of their two orbits don't match" : "Nobody has reported all about their two orbits"}, so their ${pairPeriod(model, index) ? "distance isn't" : "distance and period aren't"} shown.`;
}
/** How far apart the two of a pair are at a time. */
export function pairDistance(model: SystemModel, index: number, time: number): Fact | undefined {
	const both = circling(model, index);
	if (!both || both.some(node => !Number.isFinite(node.phase))) return undefined;
	const at = new Float64Array(6);
	both.forEach((node, place) => offsetAt(node, time, at, place * 3));
	const au = Math.hypot(at[0]! - at[3]!, at[1]! - at[4]!, at[2]! - at[5]!);
	return { label: "Distance at this time", value: distance(au), title: exactDistance(au) };
}

/** Such as `AB` for the pair `A + B`, where that is one of two. */
const asOne = (name: string) => /^[A-Z]+ \+ [A-Z]+$/.test(name) ? name.replace(" + ", "") : name;

function pairFacts(model: SystemModel, index: number): Fact[] {
	const both = circling(model, index), days = pairPeriod(model, index);
	const facts: Fact[] = [], period = { label: "Period", value: inYears(days ?? 0), title: "How long they take to circle each other" };
	if (!both) return days ? [period] : facts;
	const [one, other] = both, axis = one.semiMajorAxis + other.semiMajorAxis, { eccentricity } = one;
	const put = (label: string, au: number) => facts.push({ label, value: distance(au), title: exactDistance(au) });
	put("Average distance", axis);
	put("Closest", axis * (1 - eccentricity));
	put("Farthest", axis * (1 + eccentricity));
	if (days) facts.push(period);
	facts.push({ label: "Eccentricity", value: hundredth(eccentricity) });
	// The heavier one is as much closer to the barycenter as it is heavier.
	const share = Math.round(other.semiMajorAxis / axis * 100);
	const [first, second] = model.entries[index]!.pair!.map(at => asOne(model.entries[at]!.name));
	facts.push({ label: "Share of mass", value: `${first} ${share}%, ${second} ${100 - share}%`, title: "Worked out from the sizes of their orbits" });
	return facts;
}
/** What a pair of stars itself orbits, and how. */
export function pairOrbit({ entries, orrery: { nodes } }: SystemModel, index: number): { around: string; facts: Fact[] } | undefined {
	const { pair, body } = entries[index]!, { parent, orbit, semiMajorAxis } = nodes[index]!, days = reportedDays(body);
	if (!pair || parent < 0) return undefined;
	const facts = [
		...orbit === "unknown" ? [] : [{ label: "Distance", value: distance(semiMajorAxis), title: `Semi-major axis: ${exactDistance(semiMajorAxis)}` }],
		...days ? [{ label: "Time for one orbit", value: inYears(days) }] : [],
	];
	const host = entries[parent]!;
	return facts.length ? { around: host.kind === "barycenter" && !host.pair ? "another barycenter" : host.name, facts } : undefined;
}

export function bodyFacts(model: SystemModel, index: number): Fact[] {
	const { body, kind, pair } = model.entries[index]!;
	if (pair) return pairFacts(model, index);
	const node = model.orrery.nodes[index]!;
	const facts: Fact[] = [];
	const put = (label: string, value: string | undefined | null | false, title?: string) => { if (value) facts.push({ label, value, title }); };
	const known = (value: number | null | undefined): value is number => value != null && Number.isFinite(value);
	if (known(body.arrival_ls)) put("From arrival", body.arrival_ls > 0 ? lightSeconds(body.arrival_ls) : "Where ships arrive");
	if (known(body.radius_km) && body.radius_km > 0) {
		put("Radius", kind === "star" && body.radius_km > 60_000 ? `${rounded(body.radius_km / 695_700)} × the Sun` : `${whole(body.radius_km)} km`, `${whole(body.radius_km)} km`);
	}
	if (known(body.gravity_g)) put("Gravity", `${hundredth(body.gravity_g)} g`);
	if (known(body.temperature_k) && body.temperature_k > 0) put("Temperature", `${whole(body.temperature_k)} K`, `${whole(body.temperature_k - 273.15)} °C`);
	if (kind !== "star") {
		if (body.atmosphere) put("Atmosphere", body.atmosphere === "none" ? "None" : words(body.atmosphere));
		if (body.volcanism && body.volcanism !== "none") put("Volcanism", words(body.volcanism));
		if (body.landable != null) put("Landing", body.landable ? "Possible" : "Not possible");
		const ports = surfacePorts(model.entries[index]!).length;
		put("On the surface", ports > 0 && count(ports, "port or settlement", "ports and settlements"), "As far as anybody has reported");
		if (body.terraforming && body.terraforming !== "none") put("Terraforming", body.terraforming === "terraforming" ? "Under way" : words(body.terraforming));
	}
	const days = node.parent >= 0 && reportedDays(body);
	if (node.orbit !== "unknown") put("Orbit", distance(node.semiMajorAxis), `Semi-major axis: ${exactDistance(node.semiMajorAxis)}`);
	if (days) put("Year", inYears(days), body.orbital_period_days! < 0 ? "It moves backwards." : undefined);
	if (node.orbit !== "unknown" && known(body.eccentricity)) put("Eccentricity", hundredth(body.eccentricity));
	return facts;
}

/** The outermost pair that a body is or belongs to whose two circle each other too fast to follow, or -1. */
export function blurredPair({ entries, orrery: { nodes } }: SystemModel, index: number, rate: number): number {
	let found = -1;
	for (let at = index, from = -1; at >= 0; from = at, at = nodes[at]!.parent) {
		const { pair } = entries[at]!;
		if (pair && (from < 0 || pair.includes(from)) && pair.some(one => tooFast(nodes[one]!.period, rate, stillMotion()))) found = at;
	}
	return found;
}

/** What to know about the place where a body is drawn, unless it is exact. `rate` is how many seconds pass in one, and `left` says that the body isn't drawn for moving too fast. */
export function placeNote(model: SystemModel, index: number, time = Date.now(), rate = 0, left = false): string | undefined {
	const { pair, kind } = model.entries[index]!;
	const blurred = rate ? blurredPair(model, index, rate) : -1;
	if (left && (blurred < 0 || kind !== "star" && !pair)) return "It moves too fast to show at this speed. Pause, or choose a slower speed, to see it.";
	if (blurred >= 0) return `At this speed ${model.entries[blurred]!.pair!.map(at => asOne(model.entries[at]!.name)).join(" and ")} circle each other too fast to follow, so one point stands for both.`;
	if (pair) {
		const both = pair.map(at => model.orrery.nodes[at]!), places = both.map(one => placeAt(one, time));
		if (both.some(one => one.orbit === "unknown")) return "Nobody has reported the orbits of both, so not all of the pair is in the orrery.";
		if (places.includes("unknown")) return "Nobody knows where on their orbits they are, so only the orbits are shown.";
		return places.includes("approximate") ? "Their places at this time are estimates." : undefined;
	}
	const node = model.orrery.nodes[index]!;
	if (node.parent < 0) return undefined;
	if (node.orbit === "unknown") return "Nobody has reported its orbit, so it isn't in the orrery.";
	if (node.place === "unknown") return "Nobody knows where on its orbit it is, so only the orbit is shown.";
	if (node.place === "approximate") return "Its place on the orbit is a rough estimate.";
	return placeAt(node, time) === "approximate" ? `Its scan is more than ${KNOWN_DAYS} days from this time, so its place is an estimate.` : undefined;
}

export function scanAge(body: SystemBody, now = Date.now()): Fact | undefined {
	const at = reported(body.scanned_at);
	return at === undefined ? undefined : { label: "Scanned", value: fromNow(at, now), title: exactTime(at) };
}

/** Such as `1 star, 8 planets, 9 moons`. */
export function census({ entries }: SystemModel): string {
	const all = { star: 0, planet: 0, moon: 0, other: 0 };
	for (const { kind, moon } of entries) if (kind !== "barycenter") all[moon ? "moon" : kind === "unknown" ? "other" : kind]++;
	return ([["star", "star"], ["planet", "planet"], ["moon", "moon"], ["other", "other body", "other bodies"]] as const)
		.filter(([key]) => all[key]).map(([key, one, many]) => count(all[key], one, many)).join(", ");
}

/** A sentence for each thing that keeps the orrery from being complete. */
export function gaps(model: SystemModel, { body_count: bodyCount, stations, known_stations: knownStations }: OrreryRecord, orbits = true): string[] {
	const known = model.entries.filter(({ kind }) => kind === "star" || kind === "planet").length;
	const { withoutOrbit, withoutPlace } = model;
	return [
		...bodyCount && known < bodyCount ? [`${whole(bodyCount - known)} of ${count(bodyCount, "body", "bodies")} not reported yet`] : [],
		...knownStations && stations && stations.length < knownStations ? [`only ${whole(stations.length)} of ${whole(knownStations)} stations listed`] : [],
		...orbits && model.drawable && withoutOrbit ? [`${count(withoutOrbit, "body", "bodies")} without a known orbit`] : [],
		...orbits && model.drawable && withoutPlace ? [`${count(withoutPlace, "dashed orbit")}: nobody has reported where ${withoutPlace === 1 ? "the body is on it" : "the bodies are on them"}`] : [],
	];
}

/** Whether ships can land here, as far as anybody has reported. */
export const landable = ({ body }: Entry) => body.landable === true;
/** The ports and settlements on a body that were reported. There can be others. */
export const surfacePorts = ({ stations }: Entry) => stations.filter(onSurface);
export const landingText = (entry: Entry) => !landable(entry) ? undefined : surfacePorts(entry).length ? "Ships can land, with a port or settlement" : "Ships can land";
/** Whether anybody has reported biological signals, or life itself. */
export const lifeSigns = ({ body }: Entry) => body.kind !== "star" && surfaceSignals(body).signals.concat(surfaceSignals(body).genera).length > 0
	&& (body.signals ?? []).some(signal => signal.ring == null && (/^bio/i.test(signal.name) || signal.count == null));

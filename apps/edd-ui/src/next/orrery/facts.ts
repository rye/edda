/** What is known about a body, in words. Whatever nobody reported is left out, and never shown as 0. */
import { words } from "../words";
import { classKey } from "./looks";
import { KNOWN_DAYS, placeAt } from "./orbits";
import { lightSeconds } from "./settings";
import { kmPerAu, lightSecondsPerAu, type Entry, type OrreryRecord, type Ring, type SystemBody, type SystemModel, type SystemStation } from "./system";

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
export const exactTime = (time: number) => `${new Date(time).toISOString().slice(0, 16).replace("T", " ")} UTC`;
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

export function bodyFacts(model: SystemModel, index: number): Fact[] {
	const { body, kind } = model.entries[index]!;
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
	if (node.orbit !== "unknown") {
		const ls = node.semiMajorAxis * lightSecondsPerAu;
		put("Orbit", ls >= 1 ? lightSeconds(ls) : `${whole(node.semiMajorAxis * kmPerAu)} km`, `Semi-major axis: ${rounded(node.semiMajorAxis)} au, or ${whole(node.semiMajorAxis * kmPerAu)} km`);
		const days = Math.abs(node.period);
		if (Number.isFinite(days) && days > 0) put("Year", days < 2 ? `${tenth(days * 24)} hours` : days < 1_000 ? `${tenth(days)} days` : `${rounded(days / 365.25)} years`, node.period < 0 ? "It moves backwards." : undefined);
		put("Eccentricity", hundredth(node.eccentricity));
	}
	return facts;
}

/** What to know about the place where a body is drawn, unless it is exact. */
export function placeNote(model: SystemModel, index: number, time = Date.now()): string | undefined {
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

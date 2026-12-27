/**
 * Estimates how strong each economy of a port will be, and says why. Frontier published which
 * links and boosts exist. How much each counts was measured by players, so nothing here is certain.
 */
import { economies, economyNames, isPort, type Economy, type Tier } from "./buildings";
import { bodyEconomies, kindWords, type Ground, type Setting } from "./bodies";
import { linksOf, type Placed } from "./links";

/** One reason for the strength of an economy. */
export interface Part { economy: Economy; amount: number; why: string; kind: "own" | "boost" | "strong" | "weak" }
export interface Forecast {
	port: Placed;
	/** Whether it takes links. Only the best port on the ground and the best in orbit of each body do. */
	linked: boolean;
	/** The strongest first. 1 is what a body gives a port by itself. */
	mix: { economy: Economy; strength: number; share: number }[];
	parts: Part[];
	/** What nobody reported and would change the estimate, in sentences. */
	unknown: string[];
}

/** How much a link counts by the tier of what gives it. */
const strongLink: Record<Tier, number> = { 1: 0.4, 2: 0.8, 3: 1.2 };
const weakLink = 0.05;
const boost = 0.4;
/** What is left of an economy that would fall to nothing or below. */
const least = 0.1;
const round = (value: number) => Math.round(value * 100) / 100;

const reserveEconomies: readonly Economy[] = ["extraction", "industrial", "refinery"];
const signs = { biological: "there is life on the body", geological: "the body has geological sites" } as const;
const remnantWords = { black_hole: "there is a black hole in the system", neutron_star: "there is a neutron star in the system", white_dwarf: "there is a white dwarf in the system" } as const;

const isIcy = ({ kind }: Ground) => kind === "icy" || kind === "rocky_ice";

type Boost = { amount: number; why: string };
/**
 * What makes an economy stronger or weaker at a body. A strong link counts each sign by itself.
 * A port counts life, sites and a rare world only once for high tech and tourism.
 */
function boosts(economy: Economy, ground: Ground, setting: Setting, link: boolean): Boost[] {
	const up = (why: string, amount = boost): Boost => ({ amount, why });
	const found: Boost[] = [];
	if (reserveEconomies.includes(economy)) {
		if (setting.reserve === "pristine" || setting.reserve === "major") found.push(up(`the system has ${setting.reserve} reserves`));
		if (setting.reserve === "low" || setting.reserve === "depleted") found.push(up(`the system has ${setting.reserve} reserves`, -boost));
	}
	if (economy === "extraction" && ground.volcanic) found.push(up("the body has volcanism"));
	if (economy === "agriculture") {
		// For a port of its own these two worlds already count more, see `ownStrength`. Frontier's notes name the water
		// world only for tourism. What it does for agriculture, and what rocky ice takes away, was measured by players.
		if (link && ground.kind === "earth_like") found.push(up(kindWords.earth_like, 2 * boost));
		if (link && ground.kind === "water_world") found.push(up(kindWords.water_world));
		if (ground.biological) found.push(up(signs.biological));
		if (ground.terraformable) found.push(up("the body can be terraformed"));
		if (isIcy(ground) || ground.locked) found.push(up(isIcy(ground) ? `the body is ${ground.kind === "icy" ? "icy" : "rock and ice"}` : "the body always shows its star the same side", -boost));
	}
	if (economy === "high_tech" || economy === "tourism") {
		const worlds = economy === "tourism" || link ? ["earth_like", "water_world", "ammonia_world"] : ["earth_like", "ammonia_world"];
		const all = [
			...ground.biological ? [up(signs.biological)] : [], ...ground.geological ? [up(signs.geological)] : [],
			...worlds.includes(ground.kind) ? [up(kindWords[ground.kind])] : [],
		];
		found.push(...link ? all : all.slice(0, 1));
	}
	if (economy === "tourism") for (const remnant of ["black_hole", "neutron_star", "white_dwarf"] as const) if (setting.remnants.has(remnant)) found.push(up(remnantWords[remnant]));
	return found;
}

/** What a body gives a port. Earth-like and water worlds count more for agriculture. */
const ownStrength = (economy: Economy, { kind }: Ground) => 1 + (economy === "agriculture" ? kind === "earth_like" ? 2 * boost : kind === "water_world" ? boost : 0 : 0);

/** What is unknown about a body or system and matters to one of these economies. */
function unknowns(ground: Ground, setting: Setting, present: ReadonlySet<Economy>, takesBody: boolean) {
	const has = (...list: Economy[]) => list.some(economy => present.has(economy));
	return [
		takesBody && ground.kind === "unknown" && "Nobody reported what kind of body this is.",
		ground.rings === null && takesBody && "Nobody reported whether this body has rings, which would bring extraction.",
		ground.terraformable === null && has("agriculture") && "Nobody reported whether this body can be terraformed, which adds to agriculture.",
		ground.volcanic === null && has("extraction") && "Nobody reported whether this body has volcanism, which adds to extraction.",
		setting.reserve === null && has(...reserveEconomies) && "Nobody reported how rich the reserves of the system are. Major or pristine ones add to extraction, industry and refining, and low ones take away.",
		ground.biological === null && (takesBody || has("agriculture", "high_tech", "tourism")) && "Nobody reported whether there is life on this body.",
		ground.geological === null && (takesBody || has("high_tech", "tourism")) && "Nobody reported whether this body has geological sites.",
		ground.locked === null && !isIcy(ground) && has("agriculture") && "Nobody reported whether this body always shows its star the same side, which weakens agriculture.",
	].filter(text => text !== false);
}

/** The estimate for every port, in the order in which they are built. */
export function forecasts(placed: readonly Placed[], setting: Setting): Forecast[] {
	const links = linksOf(placed);
	return placed.filter(one => isPort(one.building) && setting.grounds.has(one.body)).map(port => {
		const ground = setting.grounds.get(port.body)!, parts: Part[] = [];
		const strengths = new Map<Economy, number>();
		const add = (economy: Economy, amount: number, why: string, kind: Part["kind"]) => {
			const strength = round((strengths.get(economy) ?? 0) + amount), gone = strength <= 0;
			strengths.set(economy, gone ? least : strength);
			parts.push({ economy, amount, why, kind });
			if (gone) parts.push({ economy, amount: round(least - strength), why: `No economy falls below ${least}`, kind });
		};
		const boosted = (economy: Economy, link: boolean, about = "") => { for (const { amount, why } of boosts(economy, ground, setting, link)) add(economy, amount, `${amount > 0 ? "Stronger" : "Weaker"}${about}: ${why}`, "boost"); };

		const { economy: own, place } = port.building;
		if (own === "body") for (const { economy, why } of bodyEconomies(ground)) add(economy, ownStrength(economy, ground), `From the body: ${why}`, "own");
		else if (own) add(own, place === "orbit" ? 1 : 0.5, `A port of this kind is always ${own === "contraband" ? "a haven for contraband" : economyNames[own].toLowerCase()}`, "own");
		for (const economy of [...strengths.keys()]) boosted(economy, false);

		const { strong, weak } = links.get(port.id) ?? { strong: [], weak: [] };
		for (const { from, over } of strong) for (const economy of given(from, setting)) {
			add(economy, strongLink[from.building.tier], `Strong link from ${from.name}${over ? `, passed on by ${over.name}` : ""}`, "strong");
			boosted(economy, true, ` link from ${from.name}`);
		}
		for (const from of weak) for (const economy of given(from, setting)) add(economy, weakLink, `Weak link from ${from.name}`, "weak");

		const total = [...strengths.values()].reduce((sum, strength) => sum + strength, 0);
		return {
			port, parts, linked: links.has(port.id), unknown: unknowns(ground, setting, new Set(strengths.keys()), own === "body"),
			mix: [...strengths].map(([economy, strength]) => ({ economy, strength, share: strength / total }))
				.sort((a, b) => b.strength - a.strength || economies.indexOf(a.economy) - economies.indexOf(b.economy)),
		};
	});
}

/** The economies that a building passes on: its own, or those that its body gives it. */
function given({ building, body }: Placed, setting: Setting): Economy[] {
	const ground = setting.grounds.get(body);
	return building.economy === "body" ? ground ? bodyEconomies(ground).map(({ economy }) => economy) : [] : building.economy ? [building.economy] : [];
}

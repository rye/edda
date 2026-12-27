/** Starting points for somebody who never planned a colony: a goal gives the first few buildings, which the player can change. */
import type { Ground, Setting } from "./bodies";
import { buildingOf, isPort, type Building, type Economy } from "./buildings";
import { shipyardTechnology } from "./effects";
import { forecasts, type Forecast } from "./economy";
import { sells } from "./goods";
import type { GoalId } from "./plan";
import { isLarge, ledger, type Outside } from "./points";

interface Suggested {
	building: string;
	/** The reason for the player. */
	why: string;
	/** The reason if the system has its first port already. */
	later?: string;
	/** Which port that stands already does the same. Without it, only the same building does. */
	port?: (building: Building) => boolean;
	/** Whether it is there only to claim the system. */
	claims?: boolean;
	/** Whether the goal is reached without it, and it only makes things better. */
	extra?: boolean;
}
export interface Goal {
	id: GoalId;
	title: string;
	about: string;
	/** Which economy the best body gives. */
	wants: Economy;
	/** Whether it needs ground to land on. */
	lands: boolean;
	first: readonly Suggested[];
	/** What those that aren't necessary are good for. */
	better?: string;
	/** Shown if no known body suits it. */
	otherwise: string;
}

const claims = "The cheapest way to claim the system. The game marks where the first port goes: if that is another body, change it here.";
const pays = "Gives a point that a later step costs.";
export const goals: readonly Goal[] = [
	{
		id: "steel", title: "Steel and CMM composites", about: "A port on a rocky world that sells what other construction sites need most.", wants: "refinery", lands: true,
		first: [
			{ building: "civilian_outpost", why: claims, claims: true },
			{ building: "civilian_surface_outpost", why: "The market you are after. Only refineries on the ground sell CMM composites, and this port has large pads.", port: building => isPort(building) && building.place === "surface" },
			{ building: "refinery_hub", why: "Makes the refinery of the port on this body much stronger. The points of the ports before it pay for it." },
		],
		otherwise: "No rocky world where ships can land is known here. Another system will suit steel and CMM composites better.",
	},
	{
		id: "outfitting", title: "Outfitting hub", about: "A large port that sells ships and modules.", wants: "high_tech", lands: false,
		first: [
			{ building: "coriolis", why: "The only large port of a system usually opens its shipyard and outfitting by itself. As the first port it costs no points, but about 70,000 t, three times an outpost. The game marks where it goes.", later: "The only large port of a system usually opens its shipyard and outfitting by itself. The system has its first port already, so this one costs points, which the steps before it give.", port: isLarge },
			{ building: "communications", why: "Raises technology, and gives a point that a later step costs.", extra: true },
			{ building: "high_tech_hub", why: "Raises technology the most, and brings outfitting to small ports, too.", extra: true },
			{ building: "satellite", why: pays, extra: true },
			{ building: "scientific_hub", why: "Raises technology as much again, and brings Vista Genomics.", extra: true },
		],
		better: "For a better choice of modules and ships. What is in stock depends on technology.",
		otherwise: "No body here gives a port high tech by itself. A large port still opens its shipyard and outfitting, but another system will do better.",
	},
	{
		id: "farm", title: "Farm world", about: "A port that sells food, and a system where people live well.", wants: "agriculture", lands: false,
		first: [
			{ building: "commercial_outpost", why: `Raises the standard of living, too. ${claims}`, later: "The market that sells the food. It raises the standard of living, too.", port: isPort },
			{ building: "space_farm", why: "Adds agriculture to the port, and gives a point." },
			{ building: "farm_medium", why: "Adds agriculture to the port, and gives a point." },
			{ building: "farm_large", why: "Adds twice as much agriculture, and gives two points for a large port later." },
		],
		otherwise: "No body here gives a port agriculture by itself. The farms still bring some, but look for an earth-like, water or terraformable world, or one with life.",
	},
];
export const goalOf = (id: GoalId | null) => goals.find(goal => goal.id === id);

type Steps = { building: string; body: number | null; why: string }[];
export interface Suggestion { steps: Steps; /** What makes it better after these. */ extra?: Steps; /** Why the plan will not do well here. */ warning?: string; /** The port that stands already and serves the goal. */ uses?: string }
/** Something that stands already. */
export interface There { name: string; building: Building; body: number | null }

/** A body suits a goal the more of its port's economy is the one that the goal wants, and the closer it is. */
function score(goal: Goal, ground: Ground, setting: Setting) {
	const placed = goal.first.flatMap(({ building: id }, index) => {
		const building = buildingOf(id)!;
		return building.place === "surface" && !ground.landable ? [] : [{ id: String(index), name: building.name, building, body: ground.id }];
	});
	const port = forecasts(placed, setting).find(({ port: { building } }) => building.place === (goal.lands ? "surface" : "orbit"));
	const own = port?.parts.some(({ kind, economy }) => kind === "own" && economy === goal.wants);
	const found = port?.mix.find(({ economy }) => economy === goal.wants);
	return own && found ? found.share * Math.min(2, found.strength) / (1 + (ground.arrival ?? 5_000) / 20_000) : 0;
}

/** The first steps for a goal, without what is there already. `outside` is what else is known in the system. */
export function suggest(goal: Goal, setting: Setting, there: readonly There[] = [], outside: Outside = []): Suggestion {
	const grounds = [...setting.grounds.values()];
	const roomy = (ground: Ground) => ground.sites.orbit !== 0 && (!goal.lands || ground.landable === true && ground.sites.surface !== 0);
	const scores = new Map(grounds.map(ground => [ground.id, score(goal, ground, setting)]));
	const suited = grounds.filter(ground => roomy(ground) && scores.get(ground.id)! > 0).sort((a, b) => scores.get(b.id)! - scores.get(a.id)!).at(0);
	const claimed = outside.length > 0 || there.some(({ building }) => isPort(building));

	// A port in a place without the right economy only serves if no better place is known. One at an unknown body may be right.
	const role = goal.first.find(({ port }) => port)!, worth = ({ body }: There) => body === null ? .01 : scores.get(body) ?? 0;
	const port = there.filter(one => role.port!(one.building) && (goal.id === "outfitting" || !suited || worth(one) > 0)).sort((a, b) => worth(b) - worth(a)).at(0);
	const best = port ? port.body === null ? undefined : setting.grounds.get(port.body) : suited;
	// What stands on the ground goes to the nearest landable body if the best one has no ground.
	const near = grounds.filter(({ landable, sites }) => landable === true && sites.surface !== 0).sort((a, b) => (a.arrival ?? Infinity) - (b.arrival ?? Infinity))[0];
	const missing = goal.first.filter(one => one === role ? !port : one.claims ? !claimed : !there.some(({ building }) => building.id === one.building));
	const at = (list: readonly Suggested[]): Steps => list.map(({ building, why, later }) => ({
		building, why: claimed && later || why, body: (best && buildingOf(building)!.place === "surface" && best.landable !== true ? near : best)?.id ?? null,
	}));
	const steps = payable(at(missing.filter(({ extra }) => !extra)), [], there, outside), extra = payable(at(missing.filter(({ extra }) => extra)), steps, there, outside);
	return { steps, ...extra.length > 0 && { extra }, ...!suited && { warning: goal.otherwise }, ...port && { uses: port.name } };
}

/** Puts what gives points before what costs them, and adds satellites where that isn't enough. `before` is what the plan builds first. */
function payable(steps: Steps, before: Steps, there: readonly There[], outside: Outside): Steps {
	const rest = [...steps], done: Steps = [];
	const standing = there.map(({ building }, index) => ({ id: `there ${index}`, building, state: "built" as const }));
	while (rest.length) {
		const next = rest[0]!;
		const { missing } = ledger([...standing, ...[...before, ...done, next].map(({ building }, index) => ({ id: String(index), building: buildingOf(building)! }))], undefined, outside).entries.at(-1)!;
		const giver = rest.findIndex(({ building: id }) => { const { cost, gives, kind } = buildingOf(id)!; return !cost.two && !cost.three && gives.two > 0 && kind !== "starport"; });
		if (!missing?.two) done.push(rest.shift()!);
		else if (giver >= 0) done.push(...rest.splice(giver, 1));
		else done.push({ building: "satellite", body: next.body, why: pays });
	}
	return done;
}

/** Whether the plan reaches its goal by the estimate, and what it says about it. `large` is how many large ports there are. */
export function progress(goal: Goal, ports: readonly Forecast[], technology: number, large: number): { reached: boolean; text: string } {
	if (goal.id === "steel") {
		const port = ports.find(port => sells(port).filter(({ good, likely }) => likely && ["steel", "cmmcomposite"].includes(good.id)).length === 2);
		return port ? { reached: true, text: `${port.port.name} will likely sell steel and CMM composites.` } : { reached: false, text: "No port in this plan will likely sell both steel and CMM composites. That takes a port on the ground with refining among its two strongest economies." };
	}
	if (goal.id === "farm") {
		const port = ports.find(({ mix }) => mix[0]?.economy === "agriculture");
		return port ? { reached: true, text: `${port.port.name} will likely be a farm port.` } : { reached: false, text: "Agriculture is not the strongest economy of any port in this plan yet." };
	}
	if (!large) return { reached: false, text: "It takes a large port, such as a Coriolis Starport." };
	const more = "More technology brings a better choice of modules and ships.";
	if (large === 1 && technology <= shipyardTechnology) return { reached: true, text: `The only large port of a system usually opens its shipyard and outfitting by itself, because technology then counts as ${shipyardTechnology} at least. ${more}` };
	const reaches = `Technology reaches ${technology}. From ${shipyardTechnology} on, a large port usually gets a shipyard and outfitting.`;
	return technology >= shipyardTechnology ? { reached: true, text: `${reaches} ${more}` } : { reached: false, text: `${reaches} The game only promises that much to a system with a single large port. More hubs raise it.` };
}

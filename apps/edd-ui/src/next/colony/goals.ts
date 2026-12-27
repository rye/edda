/** Starting points for somebody who never planned a colony: a goal gives the first few buildings, which the player can change. */
import type { Ground, Setting } from "./bodies";
import { buildingOf, type Economy } from "./buildings";
import { shipyardTechnology } from "./effects";
import { forecasts, type Forecast } from "./economy";
import { sells } from "./goods";
import type { GoalId } from "./plan";

/** `why` is the reason for the player. */
interface Suggested { building: string; why: string }
export interface Goal {
	id: GoalId;
	title: string;
	about: string;
	/** Which economy the best body gives. */
	wants: Economy;
	/** Whether it needs ground to land on. */
	lands: boolean;
	first: readonly Suggested[];
	/** Shown if no known body suits it. */
	otherwise: string;
}

const claims = "The cheapest way to claim the system. The game marks where the first port goes: if that is another body, change it here.";
export const goals: readonly Goal[] = [
	{
		id: "steel", title: "Steel and CMM composites", about: "A port on a rocky world that sells what other construction sites need most.", wants: "refinery", lands: true,
		first: [
			{ building: "civilian_outpost", why: claims },
			{ building: "civilian_surface_outpost", why: "The market you are after. Only refineries on the ground sell CMM composites, and this port has large pads." },
			{ building: "refinery_hub", why: "Makes the refinery of the port on this body much stronger. The points of the first two ports pay for it." },
		],
		otherwise: "No rocky world where ships can land is known here. Another system will suit steel and CMM composites better.",
	},
	{
		id: "outfitting", title: "Outfitting hub", about: "A large port with a lot of technology, for ships and modules.", wants: "high_tech", lands: false,
		first: [
			{ building: "coriolis", why: `The first port costs no points, and this one has large pads. It takes about 70,000 t, three times an outpost. The game marks where it goes.` },
			{ building: "communications", why: "Raises technology, and gives the point that pays for the next hub." },
			{ building: "high_tech_hub", why: "Raises technology the most, and brings outfitting to small ports, too." },
			{ building: "satellite", why: "Gives the point that pays for the next hub." },
			{ building: "scientific_hub", why: "Raises technology as much again, and brings Vista Genomics." },
		],
		otherwise: "No body here gives a port high tech by itself. The hubs still raise technology, but another system will do better.",
	},
	{
		id: "farm", title: "Farm world", about: "A port that sells food, and a system where people live well.", wants: "agriculture", lands: false,
		first: [
			{ building: "commercial_outpost", why: `Raises the standard of living, too. ${claims}` },
			{ building: "space_farm", why: "Adds agriculture to the port, and gives a point." },
			{ building: "farm_medium", why: "Adds agriculture to the port, and gives a point." },
			{ building: "farm_large", why: "Adds twice as much agriculture, and gives two points for a large port later." },
		],
		otherwise: "No body here gives a port agriculture by itself. The farms still bring some, but look for an earth-like, water or terraformable world, or one with life.",
	},
];
export const goalOf = (id: GoalId | null) => goals.find(goal => goal.id === id);

export interface Suggestion { steps: { building: string; body: number | null; why: string }[]; /** Why the plan will not do well here. */ warning?: string }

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

export function suggest(goal: Goal, setting: Setting): Suggestion {
	const grounds = [...setting.grounds.values()];
	const roomy = (ground: Ground) => ground.sites.orbit !== 0 && (!goal.lands || ground.landable === true && ground.sites.surface !== 0);
	const best = grounds.filter(roomy).map(ground => ({ ground, score: score(goal, ground, setting) })).filter(({ score }) => score > 0).sort((a, b) => b.score - a.score)[0]?.ground;
	// What stands on the ground goes to the nearest landable body if the best one has no ground.
	const near = grounds.filter(({ landable, sites }) => landable === true && sites.surface !== 0).sort((a, b) => (a.arrival ?? Infinity) - (b.arrival ?? Infinity))[0];
	return {
		steps: goal.first.flatMap(({ building, why }) => {
			const surface = buildingOf(building)!.place === "surface";
			const body = surface && best?.landable !== true ? near : best;
			return [{ building, body: body?.id ?? null, why }];
		}),
		...best ? {} : { warning: goal.otherwise },
	};
}

/** Whether the plan reaches its goal by the estimate, and what it says about it. */
export function progress(goal: Goal, ports: readonly Forecast[], technology: number): { reached: boolean; text: string } {
	if (goal.id === "steel") {
		const port = ports.find(port => sells(port).filter(({ good, likely }) => likely && ["steel", "cmmcomposite"].includes(good.id)).length === 2);
		return port ? { reached: true, text: `${port.port.name} will likely sell steel and CMM composites.` } : { reached: false, text: "No port in this plan will likely sell both steel and CMM composites. That takes a port on the ground with refining among its two strongest economies." };
	}
	if (goal.id === "farm") {
		const port = ports.find(({ mix }) => mix[0]?.economy === "agriculture");
		return port ? { reached: true, text: `${port.port.name} will likely be a farm port.` } : { reached: false, text: "Agriculture is not the strongest economy of any port in this plan yet." };
	}
	const large = ports.some(({ port: { building } }) => building.kind === "starport");
	return large && technology >= shipyardTechnology ? { reached: true, text: `Technology reaches ${technology}. From ${shipyardTechnology} on, a large port usually gets a shipyard and outfitting.` }
		: { reached: false, text: large ? `Technology reaches ${technology}. From ${shipyardTechnology} on, a large port usually gets a shipyard and outfitting. More hubs raise it.` : "It takes a large port, such as a Coriolis Starport." };
}

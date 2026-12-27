/** Everything that the rules say about a plan in its system. */
import type { SystemRecord } from "../places/api";
import { settingOf, type Ground, type Setting } from "./bodies";
import { buildingOf, type Building, type Effects } from "./buildings";
import { obstacles, type Obstacle } from "./check";
import { forecasts, type Forecast } from "./economy";
import { totalEffects } from "./effects";
import { goalOf, progress, type Goal } from "./goals";
import type { Placed } from "./links";
import { materials, sum, type Need } from "./materials";
import { corrections, type Plan, type State, type Step } from "./plan";
import { ledger, type Entry, type Ledger } from "./points";
import { missingFrom, outsideOf, portLike, type Standing } from "./standing";

/** What the commander saw at a construction site that belongs to a step. */
export interface SiteReport { state: Exclude<State, "planned">; /** What it still needs. Undefined if no report listed it. */ needs?: Need[] }
export interface Planned {
	step: Step;
	building: Building;
	/** The name the player gave it, or that of the building, with a number if there are several. */
	name: string;
	ground?: Ground;
	/** What the game says about its site counts more than what the player noted. */
	state: State;
	entry: Entry;
	obstacles: Obstacle[];
	/** What is left to bring. */
	needs: Need[];
	/** Whether the needs come from the site itself. Otherwise they are the usual ones. */
	exact: boolean;
}
export interface Overview {
	setting: Setting;
	steps: Planned[];
	ledger: Ledger;
	/** Ports that are known in the system and aren't steps, and sites that can be one. No planned port is the first then. */
	outside: readonly Standing[];
	ports: Forecast[];
	effects: Effects;
	goal?: Goal & { reached: boolean; text: string };
}

export type Known = Pick<SystemRecord, "name" | "bodies"> & { reserve?: string | null };
export function overviewOf(plan: Plan, record: Known, sites: ReadonlyMap<string, SiteReport> = new Map(), known: readonly Standing[] = []): Overview {
	const setting = settingOf(record, corrections(plan), plan.reserve);
	const list = plan.steps.map(step => {
		const report = step.market === null ? undefined : sites.get(step.market);
		return { step, building: buildingOf(step.building)!, report, state: report?.state ?? step.state };
	});
	const outside = portLike(missingFrom(plan, known));
	const same = new Map<string, number>();
	const names = list.map(({ step, building }) => {
		if (step.name) return step.name;
		const number = (same.get(building.id) ?? 0) + 1;
		same.set(building.id, number);
		return number > 1 ? `${building.name} ${number}` : building.name;
	});
	const balance = ledger(list.map(({ step, building, state }) => ({ id: step.id, building, stands: state !== "planned" })), plan.points, outsideOf(outside));
	const neighbors = list.map(({ step, building }) => ({ building, body: step.body }));
	const steps = list.map(({ step, building, report, state }, index): Planned => {
		const ground = step.body === null ? undefined : setting.grounds.get(step.body);
		const entry = balance.entries[index]!;
		const against = state === "planned" ? obstacles(building, ground, neighbors.slice(0, index), neighbors.filter((_, other) => other !== index), entry) : [];
		return {
			step, building, name: names[index]!, ground, state, entry, exact: report?.needs !== undefined,
			obstacles: state === "planned" && step.body === null ? [{ kind: "later", text: "Choose a body for it." }, ...against] : against,
			needs: state === "built" ? [] : report?.needs ?? materials(building.id, entry.first),
		};
	});
	const placed = steps.flatMap(({ step, building, name }): Placed[] => step.body === null ? [] : [{ id: step.id, name, building, body: step.body }]);
	const ports = forecasts(placed, setting), effects = totalEffects(list.map(({ building }) => building), balance.entries.findIndex(({ first }) => first)), goal = goalOf(plan.goal);
	return { setting, steps, ledger: balance, outside, ports, effects, ...(goal && { goal: { ...goal, ...progress(goal, ports, effects.technology) } }) };
}

/** What to bring for some steps together. */
export const shopping = (steps: readonly Planned[]) => sum(steps.map(({ needs }) => needs));

/** A shopping list to paste into a chat or a note. */
export const listText = (title: string, needs: readonly Need[]) => [title, ...needs.map(({ name, tonnes }) => `${tonnes.toLocaleString("en")} t ${name}`)].join("\n");

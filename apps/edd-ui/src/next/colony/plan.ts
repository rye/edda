/**
 * What a stored plan looks like. It has a version and fixed limits, so that a server can refuse
 * anything else, and it holds only what the player chose: the rules and the catalog add the rest.
 * Addresses and station IDs are decimal strings, because they don't fit into a number of JavaScript.
 */
import { validId } from "../places/api";
import { reserves, type Correction, type Reserve } from "./bodies";
import { buildingOf } from "./buildings";

export const planVersion = 1;
/** The most that a plan holds. A plan that keeps to the others always fits into the bytes, which are those of its JSON. */
export const limits = { steps: 200, bodies: 250, sites: 50, points: 1000, name: 80, notes: 4000, bytes: 131_072 } as const;

export const goalIds = ["steel", "outfitting", "farm"] as const;
export type GoalId = typeof goalIds[number];
export const states = ["planned", "building", "built"] as const;
export type State = typeof states[number];

export interface Step {
	/** Unique within the plan. */
	id: string;
	building: string;
	/** The body it is at, by the game's number. Null until the player chose one. */
	body: number | null;
	name: string;
	layout: string | null;
	state: State;
	/** The station or construction site in the game that this is. */
	market: string | null;
}
export interface Plan {
	version: typeof planVersion;
	id: string;
	system: { address: string; name: string };
	goal: GoalId | null;
	notes: string;
	/** What the player says about the reserves, if the catalog doesn't know. */
	reserve: Reserve | null;
	/** Points that the player has from something that isn't listed. */
	points: { two: number; three: number };
	/** What the player read in the game about bodies. */
	bodies: ({ id: number } & Correction)[];
	/** In the order in which they are to be built. */
	steps: Step[];
	created_at: string;
	updated_at: string;
}

type Loose = Record<string, unknown>;
const isObject = (value: unknown): value is Loose => typeof value === "object" && value !== null && !Array.isArray(value);
const whole = (value: unknown, most: number, least = 0): value is number => Number.isInteger(value) && (value as number) >= least && (value as number) <= most;
/** Text without control characters, and without halves of a character, which a database refuses. Only notes have lines. */
const text = (value: unknown, most: number, lines = false): value is string => typeof value === "string" && value.length <= most && value.isWellFormed() && !(lines ? /[^\P{Cc}\n]/u : /\p{Cc}/u).test(value);
/** Letters, digits and hyphens, so that it is safe in an address. */
const isId = (value: unknown) => typeof value === "string" && /^[A-Za-z0-9-]{1,40}$/.test(value);
/** The decimal ID of a system or station, which is never 0. */
const isGameId = (value: unknown) => typeof value === "string" && value !== "0" && validId(value) === value;
const oneOf = <T extends string>(value: unknown, list: readonly T[]): value is T => list.includes(value as T);
const orNull = (value: unknown, test: (value: unknown) => boolean) => value === null || test(value);
/** As `toISOString` writes it. */
const time = (value: unknown) => typeof value === "string" && Number.isFinite(Date.parse(value)) && new Date(value).toISOString() === value;
/** Body numbers are at most three digits in the game, with room to spare. */
const mostBody = 65_535;
const only = (value: Loose, keys: readonly string[]) => Object.keys(value).every(key => keys.includes(key));

const isStep = (step: unknown): step is Step => isObject(step) && only(step, ["id", "building", "body", "name", "layout", "state", "market"])
	&& isId(step.id) && typeof step.building === "string" && buildingOf(step.building) !== undefined && orNull(step.body, body => whole(body, mostBody)) && text(step.name, limits.name)
	&& orNull(step.layout, layout => buildingOf(step.building as string)!.layouts.some(({ name }) => name === layout)) && oneOf(step.state, states) && orNull(step.market, isGameId);
const isBodyNote = (body: unknown) => isObject(body) && Object.keys(body).length > 1 && only(body, ["id", "orbit", "surface", "biological", "geological", "locked"]) && whole(body.id, mostBody)
	&& [body.orbit, body.surface].every(sites => sites === undefined || whole(sites, limits.sites)) && [body.biological, body.geological, body.locked].every(fact => fact === undefined || typeof fact === "boolean");
const unique = (list: readonly unknown[]) => new Set(list).size === list.length;

/** Reads a stored plan. Undefined if it is of another version, too large or not a plan. */
export function readPlan(value: unknown): Plan | undefined {
	if (!isObject(value) || value.version !== planVersion || !only(value, ["version", "id", "system", "goal", "notes", "reserve", "points", "bodies", "steps", "created_at", "updated_at"])) return;
	const { system, points, bodies, steps } = value;
	const fits = isId(value.id) && isObject(system) && only(system, ["address", "name"]) && isGameId(system.address) && text(system.name, limits.name) && system.name.trim() !== ""
		&& orNull(value.goal, goal => oneOf(goal, goalIds)) && text(value.notes, limits.notes, true) && orNull(value.reserve, reserve => oneOf(reserve, reserves))
		&& isObject(points) && only(points, ["two", "three"]) && whole(points.two, limits.points) && whole(points.three, limits.points)
		&& Array.isArray(bodies) && bodies.length <= limits.bodies && bodies.every(isBodyNote) && unique(bodies.map(({ id }) => id))
		&& Array.isArray(steps) && steps.length <= limits.steps && steps.every(isStep) && unique(steps.map(({ id }) => id)) && unique(steps.flatMap(({ market }) => market ?? []))
		&& time(value.created_at) && time(value.updated_at);
	return fits && new TextEncoder().encode(JSON.stringify(value)).length <= limits.bytes ? value as unknown as Plan : undefined;
}

/** Makes text fit to be kept: without control characters and halves of a character, and no longer than `most`. */
export function clean(value: string, most: number, lines = false): string {
	const kept = value.toWellFormed().replaceAll(/\r\n?/g, "\n").replaceAll(lines ? /[^\P{Cc}\n]/gu : /\p{Cc}/gu, " ").slice(0, most);
	// The cut can go through a character that takes two places.
	const whole = kept.isWellFormed() ? kept : kept.slice(0, -1);
	return lines ? whole : whole.trim();
}
export const newId = () => crypto.randomUUID();
export const newPlan = (system: Plan["system"], goal: GoalId | null = null, now = new Date()): Plan => ({
	version: planVersion, id: newId(), system: { address: system.address, name: clean(system.name, limits.name) || `System ${system.address}` }, goal, notes: "", reserve: null, points: { two: 0, three: 0 }, bodies: [], steps: [],
	created_at: now.toISOString(), updated_at: now.toISOString(),
});
export const newStep = (building: string, body: number | null, more: Partial<Omit<Step, "id" | "building" | "body">> = {}): Step =>
	({ id: newId(), building, body, name: "", layout: null, state: "planned", market: null, ...more });

/** Moves a step so that it is at `to`, and keeps the order of the others. */
export function moved<T>(steps: readonly T[], from: number, to: number): T[] {
	const rest = [...steps], [step] = rest.splice(from, 1);
	if (step !== undefined) rest.splice(Math.max(0, Math.min(rest.length, to)), 0, step);
	return rest;
}
/** Changes what the player said about a body. An undefined value takes a remark back, and a body without any is dropped. */
export function corrected(plan: Plan, id: number, change: Correction): Plan {
	const { id: _, ...old } = plan.bodies.find(body => body.id === id) ?? { id };
	const now = Object.fromEntries(Object.entries({ ...old, ...change }).filter(([, value]) => value !== undefined)) as Correction;
	const others = plan.bodies.filter(body => body.id !== id);
	return { ...plan, bodies: Object.keys(now).length ? [...others, { id, ...now }] : others };
}
export const corrections = (plan: Plan): ReadonlyMap<number, Correction> => new Map(plan.bodies.map(({ id, ...rest }) => [id, rest]));

/** What two versions of a plan have different, in words for the player. */
import { buildingOf } from "./buildings";
import { goalOf } from "./goals";
import type { Plan, Step } from "./plan";

/** The order of the fields says nothing, because a database can change it. */
const text = (value: unknown) => JSON.stringify(value, (_, part) => part && typeof part === "object" && !Array.isArray(part) ? Object.fromEntries(Object.entries(part).sort(([a], [b]) => a < b ? -1 : 1)) : part);
const same = (a: unknown, b: unknown) => text(a) === text(b);
const nameOf = (step: Step) => step.name || buildingOf(step.building)!.name;
const states = { planned: "planned", building: "under construction", built: "built" } as const;

/** What the page calls a body, such as "at body 2". The plan only has its number in the game. */
type BodyName = (id: number) => string;

/** What a step has that its other version doesn't. */
function stepWords(step: Step, other: Step, bodyOf: BodyName) {
	const differs = (field: keyof Step) => step[field] !== other[field];
	return [
		differs("name") && (step.name ? `named ${step.name}` : "without a name"),
		differs("building") && buildingOf(step.building)!.name,
		differs("body") && (step.body === null ? "no body yet" : bodyOf(step.body)),
		differs("layout") && (step.layout ?? "any layout"),
		differs("state") && states[step.state],
		differs("market") && (step.market ? "linked to a station" : "not linked to a station"),
	].filter(Boolean).join(", ");
}

export interface Difference { what: string; mine: string; other: string }
/** Nothing if both plan the same. When they were changed is no difference. */
export function differences(mine: Plan, other: Plan, bodyOf: BodyName = id => `at body number ${id}`): Difference[] {
	const found: Difference[] = [];
	const compare = (what: string, words: (plan: Plan, against: Plan) => string) => {
		const [a, b] = [words(mine, other), words(other, mine)];
		if (a !== b) found.push({ what, mine: a || "None", other: b || "None" });
	};
	const twin = ({ id }: Step, { steps }: Plan) => steps.find(step => step.id === id);
	compare("Only here", (plan, against) => plan.steps.filter(step => !twin(step, against)).map(nameOf).join(", "));
	for (const step of mine.steps) {
		const theirs = twin(step, other);
		if (theirs && !same(step, theirs)) found.push({ what: nameOf(step), mine: stepWords(step, theirs, bodyOf), other: stepWords(theirs, step, bodyOf) });
	}
	const shared = (plan: Plan, against: Plan) => plan.steps.filter(step => twin(step, against));
	if (!same(shared(mine, other).map(({ id }) => id), shared(other, mine).map(({ id }) => id))) found.push({ what: "Order", mine: shared(mine, other).map(nameOf).join(", "), other: shared(other, mine).map(nameOf).join(", ") });
	compare("Goal", ({ goal }) => goalOf(goal)?.title ?? "Something else");
	compare("Points you already have", ({ points: { two, three } }) => `${two} T2, ${three} T3`);
	compare("Reserves", ({ reserve }) => reserve ?? "As reported");
	const bodies = (plan: Plan) => plan.bodies.toSorted((a, b) => a.id - b.id);
	if (!same(bodies(mine), bodies(other))) found.push({ what: "Your entries about bodies", mine: `For ${mine.bodies.length}`, other: `For ${other.bodies.length}, not the same` });
	compare("Notes", ({ notes }) => notes);
	return found;
}

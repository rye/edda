// The rules of a trip as somebody types them. DOM-free apart from the storage that remembers them.
import type { Refuel, Rules } from "./planner";

/** What is in the fields, as text. The jump range has no usual value, because every ship has another one. */
export interface Form { range: string; tank: string; refuel: Refuel; back: boolean; jumps: string; stops: string }
export const usualForm: Form = { range: "", tank: "4", refuel: "known", back: false, jumps: "60", stops: "10" };

/** The limits of each number: least, most, and whether it can have a fraction. */
export const limits = { range: [1, 500, true], tank: [1, 100, false], jumps: [1, 500, false], stops: [1, 20, false] } as const;
export type NumberField = keyof typeof limits;
const names: Record<NumberField, string> = { range: "a jump range", tank: "a number of jumps", jumps: "a number of jumps", stops: "a number of stops" };

export type Problems = Partial<Record<NumberField, string>>;
export function readForm(form: Form): { rules: Rules } | { problems: Problems } {
	const problems: Problems = {}, values = {} as Record<NumberField, number>;
	for (const field of Object.keys(limits) as NumberField[]) {
		const [least, most, fraction] = limits[field], text = form[field].trim(), value = Number(text);
		if (!text) problems[field] = `Enter ${names[field]}.`;
		else if (!(value >= least && value <= most) || !fraction && !Number.isInteger(value)) problems[field] = `Enter ${fraction ? "a number" : "a whole number"} from ${least} to ${most}.`;
		values[field] = value;
	}
	if (Object.keys(problems).length) return { problems };
	return { rules: { rangeLy: values.range, tankJumps: values.tank, refuel: form.refuel, back: form.back, mostJumps: values.jumps, mostStops: values.stops } };
}

const key = "eddington.expedition";
const refuels: readonly unknown[] = ["known", "assumed", "none"];
/** The last rules in this browser. Where a trip began is never kept. */
export function rememberedForm(): Form {
	try {
		const stored = JSON.parse(localStorage.getItem(key) ?? "null") as Partial<Record<keyof Form, unknown>> | null;
		const text = (field: NumberField) => typeof stored?.[field] === "string" ? stored[field].slice(0, 12) : usualForm[field];
		return {
			range: text("range"), tank: text("tank"), jumps: text("jumps"), stops: text("stops"),
			refuel: refuels.includes(stored?.refuel) ? stored!.refuel as Refuel : usualForm.refuel, back: stored?.back === true,
		};
	} catch { return usualForm; }
}
export function rememberForm({ range, tank, refuel, back, jumps, stops }: Form) {
	try { localStorage.setItem(key, JSON.stringify({ range, tank, refuel, back, jumps, stops })); } catch { /* The browser may disable persistence. */ }
}

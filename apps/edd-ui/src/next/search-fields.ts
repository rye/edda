// Search form fields: one declaration drives the form, the URL and validation.
import { validAddress } from "./explorer/url-state";
import type { Terms } from "./search-terms";
import type { Kind } from "./stances/api";
import type { IconName, Segment } from "./ui";

/** Raw form text by field key, plus the center system's decimal address under `system`. */
export type Draft = Readonly<Record<string, string>>;
export type Value = string | number | boolean | readonly string[];
/** Checked values of the active fields. A blank optional field is absent. */
export type Values = Readonly<Record<string, Value | undefined>>;

export type Field = {
	key: string;
	label: string;
	hint?: string;
	initial: string;
	required?: boolean;
	/** Required as long as another field is empty. */
	requiredWithout?: { key: string; problem: string };
	/** Whom it names. The form then offers those on the commander's list. */
	whose?: Kind | "any";
	/** The side that this field is about. */
	side?: "support" | "oppose";
	/** In view from the start. The others are behind "More filters". */
	main?: boolean;
	/** Whether the field applies to the rest of the form. Inactive fields are hidden and never sent. */
	active?: (draft: Draft) => boolean;
} & (
	| {
		kind: "text"; maxBytes: number; pattern?: RegExp;
		/** Offers the names that the API knows for this. */
		suggest?: Terms;
		/** Offers these while typing. Others are fine too. */
		options?: readonly string[];
	}
	| {
		kind: "number"; min: number; max?: number; integer?: boolean;
		/** A value below this other number field's value can match nothing. */
		notBelow?: { key: string; problem: string };
		/** Set with a slider. It needs a `max` and an `initial` value. */
		slider?: boolean;
	}
	| { kind: "choice"; options: readonly Segment[] }
	| { kind: "toggle" }
	| {
		/** Names that somebody types, one after the other. */
		kind: "names"; most: number; maxBytes: number;
		/** Offers these while typing. Others are fine too. */
		options?: readonly string[];
		/** What a name was taken for, if the same name can mean several things. */
		tell?: (name: string) => string;
	}
	| {
		kind: "many"; options: readonly string[];
		/** How to show an option. Without it, its own words do. Those that are not `popular` come after a click. */
		look?: (option: string) => { label: string; icon?: IconName; popular?: boolean };
	});

/** What the form and the URL need to know about a search mode. */
export interface FieldSet {
	id: string;
	fields: readonly Field[];
	/** Whether the search is measured from a center. */
	near: boolean;
}

export const listed = (raw: string) => raw === "" ? [] : raw.split(",");
/** Names each end with a semicolon, because some have a comma. After the last one is what is still being typed, which counts too. */
export const namesOf = (raw: string) => raw.split(";").map(name => name.trim()).filter((name, index, all) => name && all.findIndex(other => other.toLowerCase() === name.toLowerCase()) === index);
export const joinNames = (names: readonly string[]) => names.map(name => `${name};`).join("");
export const isActive = (field: Field, draft: Draft) => field.active?.(draft) ?? true;

function range(field: Field & { kind: "number" }) {
	const name = field.integer ? "Enter a whole number" : "Enter a number";
	return field.max === undefined ? `${name}, ${field.min} or more.` :
		`${name} from ${field.min.toLocaleString("en-US")} to ${field.max.toLocaleString("en-US")}.`;
}

/** Reads one field's raw text. Neither key is set when an optional field is blank. */
export function readField(field: Field, raw: string): { value?: Value; problem?: string; missing?: boolean } {
	// A blank number means its default, which the URL then leaves out.
	const text = raw.trim() || (field.kind === "number" ? field.initial : "");
	if (text === "" && field.required) return { missing: true, problem: field.kind === "many" ? "Choose at least one." : "Enter a value." };
	if (text === "" && field.kind !== "choice") return {};
	switch (field.kind) {
		case "text":
			if (new TextEncoder().encode(text).length > field.maxBytes) return { problem: "That is too long." };
			return /\p{Cc}/u.test(text) || field.pattern && !field.pattern.test(text) ? { problem: "Use letters or digits." } : { value: text };
		case "number": {
			const value = /^(?:\d+(?:\.\d+)?|\.\d+)(?:e[+-]?\d+)?$/i.test(text) ? Number(text) : NaN;
			const valid = value >= field.min && value <= (field.max ?? Number.MAX_SAFE_INTEGER) && (!field.integer || Number.isInteger(value));
			return valid ? { value } : { problem: range(field) };
		}
		case "choice":
			if (!field.options.some(([option]) => option === text)) return { problem: "Choose one of the options." };
			return text === "" ? {} : { value: text };
		case "toggle":
			return text === "true" || text === "false" ? { value: text === "true" } : { problem: "Choose on or off." };
		case "many": {
			const chosen = new Set(listed(text));
			const value = field.options.filter(option => chosen.has(option));
			return value.length === chosen.size ? { value } : { problem: "Choose from the list." };
		}
		case "names": {
			const names = namesOf(text);
			if (names.some(name => new TextEncoder().encode(name).length > field.maxBytes)) return { problem: "One of the names is too long." };
			if (names.some(name => /\p{Cc}/u.test(name))) return { problem: "Use letters or digits." };
			if (names.length > field.most) return { problem: `Enter at most ${field.most} names.` };
			return names.length ? { value: names } : {};
		}
	}
}

/** Problems of ranges whose end comes before their start. */
function crossed(fields: readonly Field[], values: Values) {
	const problems: Record<string, string> = {};
	for (const field of fields) {
		if (field.kind !== "number" || !field.notBelow) continue;
		const [end, start] = [values[field.key], values[field.notBelow.key]];
		if (typeof end === "number" && typeof start === "number" && end < start) problems[field.key] = field.notBelow.problem;
	}
	return problems;
}

export function readDraft({ fields }: FieldSet, draft: Draft) {
	const values: Record<string, Value | undefined> = {};
	const problems: Record<string, string> = {};
	let missing = false;
	for (const field of fields) {
		if (!isActive(field, draft)) continue;
		const read = readField(field, draft[field.key]);
		if (read.value !== undefined) values[field.key] = read.value;
		if (read.missing) missing = true;
		if (read.problem) problems[field.key] = read.problem;
	}
	for (const { key, requiredWithout: other } of fields) {
		if (!other || problems[key] || values[key] !== undefined || values[other.key] !== undefined) continue;
		missing = true;
		problems[key] = other.problem;
	}
	Object.assign(problems, crossed(fields, values));
	return { values: values as Values, problems, missing };
}

export function emptyDraft({ fields }: FieldSet): Draft {
	return { ...Object.fromEntries(fields.map(field => [field.key, field.initial])), system: "" };
}

/** Keeps the center and the fields both modes declare when switching modes. */
export function carryDraft(from: FieldSet, to: FieldSet, draft: Draft): Draft {
	const shared = to.fields.filter(field => from.fields.includes(field));
	return {
		...emptyDraft(to),
		...Object.fromEntries(shared.map(field => [field.key, draft[field.key]])),
		system: from.near && to.near ? draft.system : "",
	};
}

/**
 * Search parameters for a valid draft. Defaults and inactive fields are left
 * out. `system` names the center because the router keeps that key a string.
 */
export function encodeSearch(mode: FieldSet, draft: Draft): Record<string, string | number | boolean> {
	const { values } = readDraft(mode, draft);
	const search: Record<string, string | number | boolean> = { mode: mode.id };
	for (const { key, kind, initial } of mode.fields) {
		const value = values[key];
		if (value === undefined || String(value) === initial) continue;
		// The router quotes text that looks like a number, which only free text needs.
		search[key] = typeof value === "object" ? kind === "names" ? joinNames(value) : value.join(",") : kind === "choice" && /^\d+$/.test(String(value)) ? Number(value) : value;
	}
	if (mode.near && draft.system) search.system = draft.system;
	return search;
}

/**
 * Reads a draft from the router's parsed search object. `invalid` holds the
 * problem for each unusable parameter; a blank required field is not one.
 * Text keeps its bad value for correction, other controls show their default.
 */
export function decodeSearch<Mode extends FieldSet>(modes: readonly Mode[], search: Readonly<Record<string, unknown>>) {
	// The router has already turned number-like and JSON-like parameters into values.
	const text = (value: unknown) => typeof value === "string" ? value : JSON.stringify(value) ?? "";
	const mode = search.mode === undefined ? modes[0] : modes.find(({ id }) => id === search.mode);
	const invalid: Record<string, string> = mode ? {} : { mode: "This dashboard does not have that search." };
	const chosen = mode ?? modes[0];
	const draft: Record<string, string> = { ...emptyDraft(chosen) };
	for (const field of chosen.fields) {
		if (search[field.key] === undefined) continue;
		if ((field.kind === "text" || field.kind === "names") && typeof search[field.key] === "object") {
			invalid[field.key] = "Enter one value.";
			continue;
		}
		const raw = text(search[field.key]);
		const { problem, missing } = readField(field, raw);
		if (problem && !missing) invalid[field.key] = problem;
		if (field.kind === "names") draft[field.key] = joinNames(namesOf(raw));
		else if (!problem || field.kind === "text" || field.kind === "number") draft[field.key] = raw;
	}
	for (const field of chosen.fields) if (!isActive(field, draft)) delete invalid[field.key];
	Object.assign(invalid, crossed(chosen.fields, readDraft(chosen, draft).values));
	if (chosen.near && search.system !== undefined) {
		const system = text(search.system);
		if (validAddress(system)) draft.system = system;
		else invalid.system = "That center system address is not valid.";
	}
	return { mode: chosen, draft: draft as Draft, invalid };
}

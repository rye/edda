// What the search form takes from the list of the ones a commander supports and opposes. A search only ever gets plain names.
import { Link } from "@tanstack/react-router";
import { powerName } from "../places/names";
import { currentPowers, formerPowers } from "../powers";
import { joinNames, listed, namesOf, type Draft, type Field } from "../search-fields";
import type { Preset } from "../search-presets";
import { Chip, Chips, Icon } from "../ui";
import { nameOf, named, type Kind, type Named } from "./api";
import { useStances, type Stances } from "./state";
import styles from "./stances.module.css";

/** Nobody can do anything for a power that the game no longer has. */
const isActive = ({ kind, name }: Named) => kind !== "power" || !Object.hasOwn(formerPowers, name);
const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();
const listText = (names: readonly string[]) => new Intl.ListFormat("en", { type: "conjunction" }).format(names);

/** How a field writes the name of somebody on the list, or undefined if it can't have it. */
function written(field: Field, kind: Kind, name: string) {
	const options = field.kind === "choice" ? field.options.map(([value]) => value) : field.kind === "many" ? field.options : undefined;
	const text = nameOf({ kind, name });
	return options ? options.find(option => named(kind, option)?.name === name) : text;
}
/** Those on the list that a field can take, as it writes them. */
export function choicesOf(field: Field, stances: Stances, side: "support" | "oppose") {
	const found = stances.list.filter(one => one.side === side && isActive(one) && (field.whose === "any" || one.kind === field.whose))
		.flatMap(({ kind, name }) => { const value = written(field, kind, name); return value === undefined ? [] : [{ value, label: nameOf({ kind, name }) }]; });
	return field.kind === "names" ? found.slice(0, field.most) : found;
}
const isMany = (field: Field) => field.kind === "names" || field.kind === "many";
const valuesOf = (field: Field, value: string) => field.kind === "names" ? namesOf(value) : field.kind === "many" ? listed(value) : value.trim() ? [value.trim()] : [];

/** Beside a field that takes a power, a minor faction or a superpower: those on the commander's list, for one press. */
export function FromList({ field, value, change }: { field: Field; value: string; change: (value: string) => void }) {
	const stances = useStances();
	if (!stances || !field.whose) return null;
	const chosen = valuesOf(field, value), has = (one: string) => chosen.some(other => same(one, other));
	if (!isMany(field)) {
		// A field for one name can only be about somebody to work with.
		const ours = choicesOf(field, stances, "support").slice(0, 4);
		return ours.length > 0 && <div className={styles.own}><Chips label="You support">{ours.map(one =>
			<Chip key={one.value} pressed={has(one.value)} onClick={() => change(has(one.value) ? "" : one.value)}>{one.label}</Chip>)}</Chips></div>;
	}
	const write = (values: readonly string[]) => change(field.kind === "names" ? joinNames(values) : values.join(","));
	const sides = (field.side ? [field.side] : ["support", "oppose"] as const).flatMap(side => {
		const all = choicesOf(field, stances, side).map(({ value }) => value);
		return all.length ? [{ side, all, pressed: all.every(has) }] : [];
	});
	return sides.length > 0 && <div className={styles.own}><Chips label="From your list">{sides.map(({ side, all, pressed }) =>
		<Chip key={side} pressed={pressed} onClick={() => write(pressed ? chosen.filter(one => !all.some(other => same(one, other))) : [...chosen, ...all.filter(one => !has(one))])}>
			The ones I {side}</Chip>)}</Chips></div>;
}

/** Fills in the fields for those a commander supports and opposes, unless somebody is named already. */
export function started(fields: readonly Field[], draft: Draft, stances?: Stances): Draft {
	const own = fields.filter(field => field.kind === "names" && field.side);
	if (!stances || own.some(({ key }) => draft[key])) return draft;
	return { ...draft, ...Object.fromEntries(own.map(field => [field.key, joinNames(choicesOf(field, stances, field.side!).map(({ value }) => value))])) };
}

/** Says which names of the form are on the commander's list, and that a change to them stays here. */
export function UsedNames({ fields, draft }: { fields: readonly Field[]; draft: Draft }) {
	const stances = useStances();
	if (!stances) return null;
	const used = new Set(fields.flatMap(field => {
		if (!field.whose) return [];
		const chosen = valuesOf(field, draft[field.key] ?? "");
		return (["support", "oppose"] as const).flatMap(side => choicesOf(field, stances, side)).filter(({ value }) => chosen.some(one => same(one, value))).map(({ label }) => label);
	}));
	return used.size > 0 && <p className={styles.used}><Icon name="handshake" /><span><strong>{listText([...used])}</strong> {used.size === 1 ? "is" : "are"} on your list. What you change here only counts for this search.{" "}
		<Link to="/commander" search={{ tab: "ranks", view: "reputation" } as never}>Change your list</Link></span></p>;
}

/** A preset for whomever the commander supports. */
export interface OwnPreset {
	label: string;
	/** Whom it needs. */
	of: readonly Kind[];
	/** Its label if there are several to choose from. */
	named: (...names: string[]) => string;
	fields: (...names: string[]) => Draft;
	alone?: boolean;
	/** What to ask for if the list has nobody. Without it, the preset is left out then. */
	ask?: { key: string; problem: string };
}
/** Chips for more would push the form off the screen. */
const mostNames = 3;

/** The presets as they are for this commander. */
export function presetsFor(items: readonly (Preset | OwnPreset)[], stances?: Stances): Preset[] {
	return items.flatMap((item): Preset[] => {
		if (!("of" in item)) return [item];
		const { label, of, alone, ask } = item;
		const ours = of.map(kind => stances?.names("support", kind).filter(name => isActive({ kind, name })) ?? []);
		if (ours.some(names => !names.length)) return ask ? [{ label, alone, fields: item.fields(...of.map(() => "")), ask }] : [];
		if (of.length > 1 || ours[0].length === 1) return [{ label, alone, fields: item.fields(...ours.map(names => names[0])) }];
		return ours[0].slice(0, mostNames).map(name => ({ label: item.named(nameOf({ kind: of[0], name })), alone, fields: item.fields(name) }));
	});
}

/** Offered while somebody types a power. */
export const powerNames = currentPowers.map(powerName);

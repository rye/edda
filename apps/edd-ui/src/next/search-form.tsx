// The search form: a few fields in view, and the rest behind "More filters".
import { useEffect, useId, useRef, type FormEvent, type ReactNode } from "react";
import { FeedHttpError } from "./feeds";
import type { Position } from "./search-columns";
import { isActive, joinNames, listed, namesOf, type Draft, type Field } from "./search-fields";
import type { Mode } from "./search-modes";
import { filled, type Preset } from "./search-presets";
import { FromList, presetsFor, UsedNames } from "./stances/fill";
import { useStances } from "./stances/state";
import { useTerms, type Terms } from "./search-terms";
import { systemPosition, SystemSearch, useSystemRecord, type DirectorySystem } from "./system-directory";
import { Button, Chip, Chips, Field as Labeled, Icon, Notice, Panel, Segments, useScrollingRow } from "./ui";
import { classes } from "./ui/classes";
import tabs from "./ui/tabs.module.css";
import { words } from "./words";

export type Problems = Readonly<Record<string, string>>;

/** Names to choose from while typing. Without them the box still works. */
function Suggestions({ id, vocabulary }: { id: string; vocabulary: Terms }) {
	const { data = [] } = useTerms(vocabulary);
	return <datalist id={id}>{data.map(name => <option key={name} value={name} />)}</datalist>;
}

/** The options of a field that takes several, as words that are on or off. */
function Many({ field, value, problem, change }: { field: Field & { kind: "many" }; value: string; problem?: string; change: (value: string) => void }) {
	const id = useId();
	const chosen = new Set(listed(value));
	const looks = field.options.map(option => ({ option, ...field.look?.(option) ?? { label: words(option) } }));
	const popular = looks.filter(look => look.popular);
	const others = looks.filter(look => !look.popular);
	const options = (some: typeof looks) => <div className="search-options">{some.map(({ option, label, icon }) => <label key={option}>
		<input type="checkbox" name={field.key} checked={chosen.has(option)} aria-invalid={problem ? true : undefined}
			onChange={() => change(field.options.filter(item => chosen.has(item) !== (item === option)).join(","))} />
		{icon && <Icon name={icon} />}{label}
	</label>)}</div>;
	const folded = others.filter(({ option }) => chosen.has(option)).length;
	return <fieldset className="search-many" aria-describedby={problem || field.hint ? id : undefined}>
		<legend>{field.label}{chosen.size > 0 && <span> {chosen.size} chosen</span>}</legend>
		{popular.length > 0 && options(popular)}
		{popular.length === 0 ? options(others) : <details><summary>{others.length} more{folded > 0 && `, ${folded} chosen`}</summary>{options(others)}</details>}
		{(problem ?? field.hint) && <small id={id} className={problem && "search-problem"}>{problem ?? field.hint}</small>}
	</fieldset>;
}

/** Names that somebody types, each a button that removes it again. */
function Names({ field, value, problem, change }: { field: Field & { kind: "names" }; value: string; problem?: string; change: (value: string) => void }) {
	const id = useId();
	const box = useRef<HTMLInputElement>(null);
	const end = value.lastIndexOf(";") + 1;
	const [chosen, typing] = [namesOf(value.slice(0, end)), value.slice(end)];
	const add = () => {
		change(joinNames(namesOf(value)));
		box.current?.focus();
	};
	return <div className="search-names">
		<Labeled label={field.label} hint={field.hint} problem={problem && <span className="search-problem">{problem}</span>}>
			<input ref={box} name={field.key} type="text" autoComplete="off" list={field.options && `${id}-names`} value={typing} placeholder={chosen.length ? "Add another" : undefined}
				onChange={event => change(joinNames(chosen) + event.target.value)}
				onKeyDown={event => {
					if (event.key !== "Enter" || !typing.trim() || event.nativeEvent.isComposing) return;
					event.preventDefault();
					add();
				}} />
		</Labeled>
		{field.options && <datalist id={`${id}-names`}>{field.options.filter(name => !chosen.includes(name)).map(name => <option key={name} value={name} />)}</datalist>}
		<button type="button" className="search-add" disabled={!typing.trim()} aria-label={`Add to “${field.label}”`} onClick={add}>Add</button>
		<FromList field={field} value={value} change={change} />
		{chosen.length > 0 && <ul aria-label={field.label}>{chosen.map(name => <li key={name}><button type="button" onClick={() => {
			change(joinNames(chosen.filter(other => other !== name)) + typing);
			box.current?.focus();
		}}><span className="visually-hidden">Remove </span>{name}{field.tell && <small> {field.tell(name)}</small>}<Icon name="x" /></button></li>)}</ul>}
	</div>;
}

export function FieldControl({ field, value, problem, change }: { field: Field; value: string; problem?: string; change: (value: string) => void }) {
	const id = useId();
	const wrong = problem && <span className="search-problem">{problem}</span>;
	switch (field.kind) {
		case "names": return <Names field={field} value={value} problem={problem} change={change} />;
		case "many": return <Many field={field} value={value} problem={problem} change={change} />;
		case "toggle": return <div className="search-toggle">
			<label><input type="checkbox" name={field.key} checked={value === "true"} aria-invalid={problem ? true : undefined} aria-describedby={problem || field.hint ? id : undefined}
				onChange={event => change(String(event.target.checked))} /> {field.label}</label>
			{(problem ?? field.hint) && <small id={id}>{wrong || field.hint}</small>}
		</div>;
		case "choice": return field.options.length <= 4 ?
			<Segments label={field.label} name={field.key} options={field.options} value={value} onChange={change} hint={field.hint} problem={problem} /> :
			<Labeled label={field.label} hint={field.hint} problem={wrong}>
				<select name={field.key} value={value} onChange={event => change(event.target.value)}>
					{field.options.map(([option, label]) => <option key={option} value={option}>{label}</option>)}</select>
			</Labeled>;
		default: {
			if (field.kind === "number" && field.slider) return <div className="search-slider">
				<Labeled label={field.label} hint={field.hint} problem={wrong}>
					<input name={field.key} type="range" min={field.min} max={field.max} step={1} value={value} onChange={event => change(event.target.value)} />
				</Labeled>
				<output aria-hidden="true">{value} of {field.max}</output>
			</div>;
			const { suggest, options } = field.kind === "text" ? field : {};
			return <>
				{/* Numbers stay text so that an unusable value is still visible next to its problem. */}
				<Labeled label={field.label} hint={field.hint} problem={wrong}>
					<input name={field.key} type="text" inputMode={field.kind === "number" ? field.integer ? "numeric" : "decimal" : undefined} autoComplete="off"
						required={field.required} list={(suggest || options) && `${id}-names`} value={value} onChange={event => change(event.target.value)} />
				</Labeled>
				{suggest ? <Suggestions id={`${id}-names`} vocabulary={suggest} /> : options && <datalist id={`${id}-names`}>{options.map(name => <option key={name} value={name} />)}</datalist>}
			</>;
		}
	}
}

export interface Center { name: string; position?: Position; pending: boolean; problem?: string; retry?: () => void }

/** Resolves a center address. A system chosen on this page needs no lookup. */
export function useCenter(address: string, picked: ReadonlyMap<string, DirectorySystem>): Center | undefined {
	const row = picked.get(address);
	const record = useSystemRecord(address && !row ? address : undefined);
	if (!address) return undefined;
	const { x, y, z } = systemPosition(record.data, row);
	const name = row?.name ?? record.data?.name ?? "The chosen system";
	const position = x !== undefined && y !== undefined && z !== undefined ? [x, y, z] as const : undefined;
	if (!row && record.isPending) return { name, pending: true };
	// A failed refresh keeps the position already known.
	if (!row && !record.data && record.error instanceof FeedHttpError && record.error.code === "system_not_found") return {
		name, pending: false, problem: "Eddington has no record of that center system. Choose another.",
	};
	if (!row && !record.data && record.error) return {
		name, pending: false, problem: "The center system could not be looked up. Try again, or choose another.", retry: () => void record.refetch(),
	};
	return { name, position, pending: false, problem: position ? undefined : `Eddington does not know where ${name} is. Choose another center.` };
}

export function CenterControl({ address, center, problem, pick }: { address: string; center?: Center; problem?: string; pick: (row?: DirectorySystem) => void }) {
	const label = useId();
	return <div className="search-center" role="group" aria-labelledby={label}>
		<span id={label}>Near</span>
		<p><Icon name={address ? "map-pin" : "crosshair"} /><strong>{address ? center?.name : "Your last confirmed position"}</strong>
			{address && <button type="button" onClick={() => pick()}>Use my position</button>}</p>
		<SystemSearch label="Choose another system" onSelect={pick} />
		{problem && <small className="search-problem">{problem}</small>}
	</div>;
}

/** Whether a field asks for nothing beyond its default. */
export const plain = (field: Field, value: string) => (value.trim() || (field.kind === "number" ? field.initial : "")) === field.initial;

/** What a filter is set to, in a few words. */
export function setting(field: Field, value: string) {
	if (field.kind === "toggle") return value === "true" ? field.label : `Not: ${field.label.toLowerCase()}`;
	const text = field.kind === "choice" ? field.options.find(([option]) => option === value)?.[1] ?? value :
		field.kind === "many" ? listed(value).map(option => field.look?.(option).label ?? words(option)).join(", ") : field.kind === "names" ? namesOf(value).join(", ") : value;
	return `${field.label}: ${text}`;
}

/** Puts the focus on the first field with a problem. False if there is none. */
export function focusProblem(form: HTMLFormElement, mode: Mode, problems: Problems) {
	const first = mode.fields.find(field => problems[field.key]);
	if (!first) return false;
	const control = form.querySelector<HTMLElement>(`[name="${first.key}"]`);
	const fold = control?.closest("details");
	if (fold) fold.open = true;
	control?.focus();
	return true;
}

/** The tabs of the search modes. `href` is the page of a mode, and `open` goes there without loading it again. */
export function ModeTabs({ modes, mode, href, open }: { modes: readonly Mode[]; mode: Mode; href: (mode: Mode) => string; open: (mode: Mode) => void }) {
	const row = useScrollingRow(mode);
	return <nav {...row} className={classes("search-modes", tabs.tabs)} aria-label="Search for">{modes.map(item =>
		<a key={item.id} href={href(item)} aria-current={item === mode ? "page" : undefined} onClick={event => {
			if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
			event.preventDefault();
			if (item !== mode) open(item);
		}}><Icon name={item.icon} />{item.label}</a>)}</nav>;
}

export function SearchForm({ mode, draft, problems, place, edit, fill, submit, id }: {
	id: string; mode: Mode; draft: Draft; problems: Problems; /** Chooses what the search is measured from. */ place: ReactNode;
	edit: (key: string, value: string) => void; fill: (preset: Preset) => void; submit: (event: FormEvent<HTMLFormElement>) => void;
}) {
	const folds = useRef<HTMLDetailsElement>(null);
	const fields = mode.fields.filter(field => isActive(field, draft));
	const folded = fields.filter(({ main }) => !main);
	const set = folded.filter(field => !plain(field, draft[field.key]));
	const hidden = folded.some(({ key }) => problems[key]);
	useEffect(() => {
		// Nobody can correct what they can't see.
		if (hidden && folds.current) folds.current.open = true;
	}, [hidden, problems]);
	const control = (field: Field): ReactNode => {
		const own = { field, value: draft[field.key], change: (value: string) => edit(field.key, value) };
		const input = <FieldControl key={field.key} {...own} problem={problems[field.key]} />;
		// The one for names has them inside.
		return field.whose && field.kind !== "names" ? <div key={field.key} className={classes("search-own", field.kind === "many" && "search-many")}>{input}<FromList {...own} /></div> : input;
	};
	const [first, rest] = [true, false].map(before => fields.filter(({ main, key }) => main && (key !== "radius_ly") === before).map(control));
	// An edit can hide a field along with its problem.
	const unfit = Object.keys(problems).some(key => mode.fields.every(field => field.key !== key || isActive(field, draft)));
	const advice = mode.advice?.(draft);
	const presets = presetsFor(mode.presets?.items ?? [], useStances());
	// What a preset asks for is no mistake, and its field says it.
	const asking = Object.keys(problems).length === 1 && presets.some(({ ask }) => ask && problems[ask.key] === ask.problem);
	const form = useRef<HTMLFormElement>(null), asked = useRef<string>(undefined);
	useEffect(() => {
		// A preset that needs a name goes to where it is missing.
		if (!asked.current || !form.current) return;
		focusProblem(form.current, mode, { [asked.current]: "missing" });
		asked.current = undefined;
	});
	return <Panel className="search-panel">
		<form ref={form} id={id} className="search-form" noValidate onSubmit={submit} aria-label={`Search ${mode.label.toLowerCase()}`}>
			{mode.presets && <Chips label={mode.presets.label}>{presets.map(preset => <Chip key={preset.label} pressed={preset.alone ? undefined : filled(preset, draft)}
				// On a phone they are in a row that scrolls, and a browser leaves one alone of which only the edge can be seen.
				onFocus={event => event.currentTarget.scrollIntoView?.({ block: "nearest", inline: "nearest" })}
				onClick={() => { asked.current = preset.ask?.key; fill(preset); }}>{preset.label}</Chip>)}</Chips>}
			<div className="search-main">
				{first}
				{mode.near && place}
				{rest}
				<Button type="submit" look="primary" icon="search" className="search-submit">Search</Button>
			</div>
			{unfit && !asking && <p role="alert">{problems.mode ?? "Some values cannot be used."} Check the form, then search.</p>}
			<UsedNames fields={fields} draft={draft} />
			{advice && <Notice tone="quiet">{advice}</Notice>}
			<div className="search-more">
				<details ref={folds} key={mode.id}>
					<summary><Icon name="sliders-horizontal" />More filters</summary>
					<div className="search-fields">{folded.map(control)}</div>
				</details>
				{set.length > 0 && <ul aria-label="Filters that are set">{set.map(field => <li key={field.key}>
					<button type="button" onClick={() => edit(field.key, field.initial)}><span className="visually-hidden">Remove </span>{setting(field, draft[field.key])}<Icon name="x" /></button></li>)}</ul>}
			</div>
		</form>
	</Panel>;
}

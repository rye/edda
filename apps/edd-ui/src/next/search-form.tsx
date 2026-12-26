// The search form: a few fields in view, and the rest behind "More filters".
import { useQuery } from "@tanstack/react-query";
import { useContext, useEffect, useId, useRef, type FormEvent, type ReactNode } from "react";
import { sessionContext } from "./access";
import { FeedHttpError } from "./feeds";
import { listTerms } from "./search-api";
import type { Position } from "./search-columns";
import { isActive, listed, type Draft, type Field } from "./search-fields";
import type { Mode } from "./search-modes";
import { filled } from "./search-presets";
import { systemPosition, SystemSearch, useSystemRecord, type DirectorySystem } from "./system-directory";
import { Button, Chip, Chips, Field as Labeled, Icon, Notice, Panel, Segments } from "./ui";
import { words } from "./words";

export type Problems = Readonly<Record<string, string>>;

/** Names to choose from while typing. Without them the box still works. */
function Suggestions({ id, vocabulary }: { id: string; vocabulary: string }) {
	const { token, revision } = useContext(sessionContext);
	const { data = [] } = useQuery({
		queryKey: ["search-terms", revision, vocabulary],
		queryFn: ({ signal }) => listTerms(vocabulary, signal, token),
		staleTime: Infinity, retry: false, refetchOnWindowFocus: false, refetchOnReconnect: false,
	});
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

function FieldControl({ field, value, problem, change }: { field: Field; value: string; problem?: string; change: (value: string) => void }) {
	const id = useId();
	const wrong = problem && <span className="search-problem">{problem}</span>;
	switch (field.kind) {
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
			const suggest = field.kind === "text" ? field.suggest : undefined;
			return <>
				{/* Numbers stay text so that an unusable value is still visible next to its problem. */}
				<Labeled label={field.label} hint={field.hint} problem={wrong}>
					<input name={field.key} type="text" inputMode={field.kind === "number" ? field.integer ? "numeric" : "decimal" : undefined} autoComplete="off"
						required={field.required} list={suggest && `${id}-names`} value={value} onChange={event => change(event.target.value)} />
				</Labeled>
				{suggest && <Suggestions id={`${id}-names`} vocabulary={suggest} />}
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

function CenterControl({ address, center, problem, pick }: { address: string; center?: Center; problem?: string; pick: (row?: DirectorySystem) => void }) {
	const label = useId();
	return <div className="search-center" role="group" aria-labelledby={label}>
		<span id={label}>Near</span>
		<p><Icon name={address ? "map-pin" : "crosshair"} /><strong>{address ? center?.name : "Your last confirmed position"}</strong>
			{address && <button type="button" onClick={() => pick()}>Use my position</button>}</p>
		<SystemSearch label="Choose another system" onSelect={pick} />
		{problem && <small className="search-problem">{problem}</small>}
	</div>;
}

const plain = (field: Field, value: string) => (value.trim() || (field.kind === "number" ? field.initial : "")) === field.initial;

/** What a folded filter is set to, in a few words. */
function setting(field: Field, value: string) {
	if (field.kind === "toggle") return value === "true" ? field.label : `Not: ${field.label.toLowerCase()}`;
	const text = field.kind === "choice" ? field.options.find(([option]) => option === value)?.[1] ?? value :
		field.kind === "many" ? listed(value).map(option => field.look?.(option).label ?? words(option)).join(", ") : value;
	return `${field.label}: ${text}`;
}

export function SearchForm({ mode, draft, problems, center, edit, fill, pick, submit, id }: {
	id: string; mode: Mode; draft: Draft; problems: Problems; center?: Center;
	edit: (key: string, value: string) => void; fill: (fields: Draft, alone?: boolean) => void; pick: (row?: DirectorySystem) => void; submit: (event: FormEvent<HTMLFormElement>) => void;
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
	const control = (field: Field): ReactNode => <FieldControl key={field.key} field={field} value={draft[field.key]} problem={problems[field.key]} change={value => edit(field.key, value)} />;
	const [first, rest] = [true, false].map(before => fields.filter(({ main, key }) => main && (key !== "radius_ly") === before).map(control));
	// An edit can hide a field along with its problem.
	const unfit = Object.keys(problems).some(key => mode.fields.every(field => field.key !== key || isActive(field, draft)));
	const advice = mode.advice?.(draft);
	return <Panel className="search-panel">
		<form id={id} className="search-form" noValidate onSubmit={submit} aria-label={`Search ${mode.label.toLowerCase()}`}>
			{mode.presets && <Chips label={mode.presets.label}>{mode.presets.items.map(preset => <Chip key={preset.label} pressed={preset.alone ? undefined : filled(preset, draft)}
				onClick={() => fill(preset.fields, preset.alone)}>{preset.label}</Chip>)}</Chips>}
			<div className="search-main">
				{first}
				{mode.near && <CenterControl address={draft.system} center={center} problem={problems.system ?? center?.problem} pick={pick} />}
				{rest}
				<Button type="submit" look="primary" icon="search" className="search-submit">Search</Button>
			</div>
			{unfit && <p role="alert">{problems.mode ?? "Some values cannot be used."} Check the form, then search.</p>}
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

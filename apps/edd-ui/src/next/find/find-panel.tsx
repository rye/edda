// Below the search bar: the filters, what is set, and the matches.
import { useQuery } from "@tanstack/react-query";
import { useRouter, useRouterState } from "@tanstack/react-router";
import { useContext, useEffect, useId, useImperativeHandle, useRef, useState, type FormEvent, type ReactNode, type RefObject } from "react";
import { sessionContext } from "../access";
import { kindOf, pageOf } from "../bookmarks/api";
import { useBookmarks } from "../bookmarks/state";
import { materialCount } from "../commander-api";
import { useRead } from "../commander/reads";
import { FeedHttpError, ReaderRefused, readJson } from "../feeds";
import { classWords, stationName, stationType } from "../places/names";
import { runSearch, SearchFailure } from "../search-api";
import { CenterControl, FieldControl, useCenter } from "../search-form";
import { useTerms, type Terms } from "../search-terms";
import { failure, resultLabel, systemsPath, useDirectoryQuery, useSystemSelection, type DirectoryAnswer, type DirectorySystem } from "../system-directory";
import { Button, Icon } from "../ui";
import { categories, categoryOf, chosen, nothing, type Category, type Find } from "./categories";
import { carry, described, fullSearch, panelFields, searchOf } from "./filters";
import type { FindKeys, FindList } from "./find-bar";
import { matches, plainText } from "./match";
import { shortcuts, type Shortcut, type Sources } from "./shortcuts";
import { modes } from "../search-modes";

/** Systems and names wait until nobody has typed for so long. */
const pause = 220;
const namesPath = "/v1/dashboard/search/galaxy/names";
interface Place { address: string; name: string | null }
interface NamedStation { id: string; name: string; type: string | null; system: Place | null; updated_at: string }
interface NamedBody { body_id: number; name: string; class: string | null; system: Place }
interface Names { stations: NamedStation[]; bodies: NamedBody[]; search_complete: boolean }

interface Option { id: string; content: ReactNode; go: () => void }
interface Group { category: Exclude<Category, "all">; options: Option[]; note?: string }

/** The API is older than this page and has no such list. */
const isAbsent = (error: unknown) => error instanceof FeedHttpError && error.status === 404 || error instanceof SearchFailure && error.reason === "missing";

export function FindPanel({ find, change, filtering, keys, input, onList, close }: {
	find: Find; change: (find: Find) => void; filtering: boolean;
	keys: RefObject<FindKeys | null>; input: RefObject<HTMLInputElement | null>; onList: (list: FindList) => void; close: () => void;
}) {
	const router = useRouter(), id = useId();
	const { select } = useSystemSelection();
	const { token, revision, onRefused } = useContext(sessionContext);
	const { text, category, filters } = find;
	const typed = text.trim();
	const usable = typed.length > 0 && new TextEncoder().encode(typed).length <= 256;
	const long = usable && [...typed].length >= 2;
	const wants = (...some: Category[]) => category === "all" || some.includes(category);

	const [settledText, settle] = useState("");
	useEffect(() => {
		const timeout = setTimeout(() => settle(typed), pause);
		return () => clearTimeout(timeout);
	}, [typed]);
	const waits = typed !== settledText;

	const path = usable && !waits && wants("systems") ? `${systemsPath}?${new URLSearchParams({ q: typed, limit: "20" })}` : undefined;
	const systems = useDirectoryQuery(path, (signal, token) => readJson<DirectoryAnswer>(path!, signal, token));
	const limit = category === "all" ? 5 : 20;
	const names = useQuery({
		queryKey: ["search-names", revision, typed, limit], enabled: long && !waits && wants("stations", "bodies"), retry: false, staleTime: 30_000,
		queryFn: async ({ signal }) => await runSearch({ path: namesPath, body: { prefix: typed, limit } }, signal, { token }) as Names,
	});
	// The API answers two searches at a time, so the lists come one after the other.
	const list = (vocabulary: Terms, category: Category, ready = true) => useTerms(vocabulary, long && wants(category) && ready);
	const commodity = list("commodity", "commodities"), module = list("module", "modules", !commodity.isFetching), ship = list("ship", "ships", !commodity.isFetching && !module.isFetching);
	const signedOut = [names, commodity, module, ship].some(({ error }) => error instanceof SearchFailure && error.reason === "unauthorized");
	useEffect(() => { if (signedOut) onRefused?.(); }, [signedOut, onRefused]);

	// What only the commander may see. The key of each read has the session and the commander in it.
	const engineers = useRead("engineers", "", long && wants("engineers"), true);
	const nameless: Sources = { terms: { commodity: commodity.data, module: module.data, ship: ship.data } };
	const isMaterial = long && wants("materials") && shortcuts(text, "materials", nameless, 1).length > 0;
	const inventory = useRead("inventory", "", isMaterial, true);
	// A read that was refused has nothing to show, whatever it had before.
	const mine = <Data,>({ data, error }: { data?: Data; error: Error | null }) => error instanceof ReaderRefused ? undefined : data;
	const held = mine(inventory);
	const sources: Sources = { ...nameless, engineers: mine(engineers)?.engineers.map(({ name }) => name), held: held && (material => materialCount(held, material)) };

	const [picked, setPicked] = useState<ReadonlyMap<string, DirectorySystem>>(new Map());
	const center = useCenter(filters.system ?? "", picked);

	const leave = (search: Record<string, unknown>) => {
		change(nothing);
		close();
		void router.navigate({ to: "/search", search: search as never });
	};
	const wordsOf = (left: readonly string[]) => left.map(key => described(key, filters[key]!)).join("; ");
	function shortcut({ id, label, detail, icon, form, page }: Shortcut): Option {
		const carried = form && carry(modes.find(mode => mode.id === form.mode)!, filters, form.fields);
		return {
			id, go: () => {
				if (carried) return leave(carried.search);
				close();
				void router.navigate(page as never);
			},
			content: <><Icon name={icon} /><span><strong>{label}</strong><small>{detail}{carried && carried.left.length > 0 && <em> · Leaves out {wordsOf(carried.left)}</em>}</small></span></>,
		};
	}
	const open = (to: string, params: object, search?: object) => () => { close(); void router.navigate({ to, params, search } as never); };

	const onMap = useRouterState({ select: ({ location }) => location.pathname === "/explorer" });
	const kept = useBookmarks()?.bookmarks;
	const bookmarks = kept && usable && wants("bookmarks") ? matches(plainText(text), kept, ({ title, name, tags }) => [title, name, ...tags]).slice(0, limit) : [];
	const found = systems.data?.systems ?? [], shown = category === "all" ? found.slice(0, 5) : found;
	const hasFilters = Object.keys(filters).length > 0;
	const unfiltered = hasFilters ? "Any with this name. The filters are for the full search." : undefined;
	const more = "Type more of the name to narrow the list.";
	const places: Partial<Record<Category, { options: Option[]; note?: string }>> = {
		bookmarks: {
			options: bookmarks.map(({ item }) => {
				const page = pageOf(item), { system_address: address, system_name: name, position } = item;
				return {
					id: `bookmark ${item.place}`,
					// The map selects its system, and every other page opens the place itself.
					go: onMap && address && position ? () => { select({ address, name: name ?? `System ${address}`, position_ly: [...position], updated_at: null }); close(); }
						: open(page.to, page.params, "search" in page ? page.search : undefined),
					content: <span><strong>{item.title}</strong><small>{[item.title !== item.name && item.name, kindOf(item) !== "system" && item.system_name, ...item.tags].filter(Boolean).join(" · ") || "System"}</small></span>,
				};
			}),
		},
		systems: {
			options: shown.map(row => ({ id: `system ${row.address}`, content: <span>{resultLabel(row)}</span>, go: () => { select(row); close(); } })),
			note: unfiltered ?? (found.length > shown.length ? "The first 5. Choose Systems in the filters for more." : undefined),
		},
		stations: {
			options: (wants("stations") ? names.data?.stations ?? [] : []).map(station => ({
				id: `station ${station.id}`, go: open("/station/$id", { id: station.id }),
				content: <span><strong>{stationName(station)}</strong><small>{stationType(station.type)} · {station.system?.name ?? "Unknown system"}</small></span>,
			})), note: unfiltered,
		},
		bodies: {
			options: (wants("bodies") ? names.data?.bodies ?? [] : []).map(body => ({
				id: `body ${body.system.address} ${body.body_id}`, go: open("/system/$address", { address: body.system.address }, { tab: "bodies" }),
				content: <span><strong>{body.name}</strong><small>{classWords({ class: body.class }) ?? "Body"} · {body.system.name}</small></span>,
			})), note: unfiltered,
		},
	};
	const groups: Group[] = !usable ? [] : categories.flatMap(({ id }) => {
		if (id === "all" || !wants(id)) return [];
		const options = [...places[id]?.options ?? [], ...shortcuts(text, id, sources).map(shortcut)];
		return options.length ? [{ category: id, options, note: places[id]?.options.length ? places[id]?.note : undefined }] : [];
	});
	const options = groups.flatMap(group => group.options);

	// Enter goes nowhere before the names are there, or a match that comes later could take the place of what is read now.
	// The system that was typed in full comes first in any case.
	const loading = waits && (wants("systems") || long && wants("stations", "bodies")) || systems.isFetching || names.isFetching;
	const ready = !loading || shown[0] !== undefined && plainText(shown[0].name) === plainText(text);
	const [mark, setMark] = useState<{ text: string; id: string }>();
	const marked = mark?.text === text ? options.findIndex(({ id }) => id === mark.id) : -1;
	const active = marked >= 0 ? marked : ready && options.length ? 0 : -1;
	const at = (index: number) => `${id}-${index}`;
	const full = fullSearch(find, sources);
	const problems = panelFields(find).filter(({ field, problem }) => problem && filters[field.key] !== undefined);

	const form = useRef<HTMLFormElement>(null);
	const [half, setHalf] = useState(false);
	function openFull(event?: FormEvent) {
		event?.preventDefault();
		if (!full) return;
		const box = form.current?.querySelector<HTMLInputElement>(".search-center [role=combobox]");
		// A center that was typed but not chosen, or a number that is none, must not get lost.
		setHalf(Boolean(box?.value.trim()));
		if (box?.value.trim()) return box.focus();
		if (problems.length) return form.current?.querySelector<HTMLElement>(`[name="${problems[0]!.field.key}"]`)?.focus();
		leave(full.search);
	}
	useImperativeHandle(keys, () => ({
		move: step => {
			if (!options.length) return;
			const next = active < 0 ? step > 0 ? 0 : options.length - 1 : (active + options.length + step) % options.length;
			setMark({ text, id: options[next]!.id });
		},
		enter: () => {
			if (options[active]) options[active].go();
			else if (!typed && chosen(find)) openFull();
		},
	}));
	const listed = options.length ? id : undefined, current = active >= 0 ? at(active) : undefined;
	useEffect(() => {
		onList({ list: listed, active: current });
		if (current) document.getElementById(current)?.scrollIntoView?.({ block: "nearest" });
	}, [listed, current, onList]);
	useEffect(() => () => onList({}), [onList]);

	function set(key: string, value: string) {
		const { [key]: _, ...others } = filters;
		const initial = key === "system" ? "" : panelFields(find).find(({ field }) => field.key === key)?.field.initial;
		change({ ...find, filters: value === initial || value === "" ? others : { ...others, [key]: value } });
	}
	function remove(key: string) {
		const { [key]: _, ...others } = filters;
		change({ ...find, filters: others });
		input.current?.focus();
	}
	const mode = searchOf(category);
	const left = new Set(full?.left ?? Object.keys(filters).filter(key => category !== "all" || key !== "system"));
	if (category !== "all" && !mode && filters.system) left.add("system");
	const inUse = Object.keys(filters).filter(key => category === "all" || !left.has(key));
	const unused = category === "all" ? [] : [...left];
	const say = (key: string) => key === "system" ? `Near ${center?.name ?? "the chosen system"}` : described(key, filters[key]!);
	const chip = (key: string) => <li key={key}><button type="button" onClick={() => remove(key)}><span className="visually-hidden">Remove </span>{say(key)}<Icon name="x" /></button></li>;

	const failed = [
		{ what: "systems", query: systems }, { what: "stations and bodies", query: names }, { what: "commodities", query: commodity }, { what: "modules", query: module }, { what: "ships", query: ship },
	].filter(({ query: { error, isFetching } }) => error && !isFetching && (category !== "all" || !isAbsent(error)));
	const privately = category === "engineers" && long && engineers.error ? "Your engineers could not be read." : undefined;
	const counts = groups.map(({ category, options }) => `${options.length} ${options.length === 1 ? categoryOf(category).one : categoryOf(category).many}`);
	const partial = systems.data?.search_complete === false || names.data?.search_complete === false;
	const pending = loading || [commodity, module, ship].some(({ isFetching }) => isFetching) || category === "engineers" && long && !engineers.data && !engineers.error;
	const status = !typed ? "" : !usable ? "Search text is too long." : options.length ? `${counts.join(", ")} found${partial ? `. ${more}` : ""}` :
		pending ? "Searching…" : failed.length || privately ? "" : !long && category !== "systems" && category !== "all" ? "Type at least 2 characters." :
		partial ? "Nothing found in time. Type more of the name." : "No matches.";
	const footer = mode !== undefined;
	if (!typed && !filtering && !chosen(find)) return null;
	return <div className="system-search-popover find-panel" tabIndex={-1}>
		<form ref={form} noValidate onSubmit={openFull} aria-label="Search filters">
			{filtering && <div className="find-form">
				<label className="find-category">Look for <select value={category} onChange={event => change({ ...find, category: event.target.value as Category })}>
					{categories.map(({ id, label }) => <option key={id} value={id}>{label}</option>)}</select></label>
				{mode ? <>
					{panelFields(find).map(({ field, value, problem }) => <FieldControl key={field.key} field={field} value={value} problem={problem} change={value => set(field.key, value)} />)}
					<CenterControl address={filters.system ?? ""} center={center} problem={half ? "Choose the system from the list, or clear its name." : center?.problem} pick={row => {
						setHalf(false);
						if (row) setPicked(previous => new Map(previous).set(row.address, row));
						set("system", row?.address ?? "");
					}} />
				</> : <p className="caption">{category === "engineers" ? "Engineers come from your own journal and have no filters." : category === "bookmarks" ? "Your bookmarks have no filters here." : "Choose what to look for to filter it."}</p>}
			</div>}
			{chosen(find) > 0 && <div className="find-set">
				<ul aria-label="Active filters">
					{category !== "all" && <li><button type="button" onClick={() => { change({ ...find, category: "all" }); input.current?.focus(); }}><span className="visually-hidden">Remove </span>{categoryOf(category).label}<Icon name="x" /></button></li>}
					{inUse.map(chip)}
				</ul>
				{unused.length > 0 && <div className="find-unused"><p id={`${id}-unused`}>Not for {categoryOf(category).label.toLowerCase()}, so the search leaves out:</p>
					<ul aria-labelledby={`${id}-unused`}>{unused.map(chip)}</ul></div>}
			</div>}
			{full?.text === false && footer && <p className="find-unused">The full search has no place for “{typed}”. Choose a match below to search for it.</p>}
			{(footer || chosen(find) > 0) && <div className="find-actions">
				{footer && <Button type="submit" look="primary" icon="search">Open full search</Button>}
				{chosen(find) > 0 && <Button onClick={() => { change({ ...nothing, text }); input.current?.focus(); }}>Clear all</Button>}
			</div>}
		</form>
		{options.length > 0 && <div role="listbox" id={id} aria-label="Search results" className="system-results">
			{groups.map(({ category, options: some, note }) => {
				const heading = `${id}-${category}`, from = options.indexOf(some[0]!);
				return <div key={category} role="group" aria-labelledby={heading}>
					<div id={heading} className="find-heading" role="presentation">{categoryOf(category).label}{note && <small>{note}</small>}</div>
					{some.map((option, index) => <div key={option.id} id={at(from + index)} role="option" aria-selected={active === from + index}
						onPointerMove={() => setMark({ text, id: option.id })} onMouseDown={event => event.preventDefault()} onClick={option.go}>{option.content}</div>)}
				</div>;
			})}
		</div>}
		<p className={options.length || !status ? "visually-hidden" : "caption"} role="status">{status}</p>
		{typed && (failed.length > 0 || privately) && <p className="find-failed">{privately ?? (failed.length === 1 && failed[0]!.what === "systems" ? failure(failed[0]!.query.error!) : `Could not search ${failed.map(({ what }) => what).join(", ")}.`)}{" "}
			<button type="button" onClick={() => { if (privately) engineers.retry(); for (const { query } of failed) void query.refetch(); }}>Try again</button></p>}
	</div>;
}

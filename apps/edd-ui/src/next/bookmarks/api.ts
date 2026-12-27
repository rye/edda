// Bookmarks, and where they are kept: with the account, or in this browser if the server has no accounts.
import { FeedHttpError, ReaderRefused, readJson } from "../feeds";
import type { Position } from "../search-columns";

export const colors = ["blue", "green", "yellow", "orange", "red", "purple"] as const;
export type Color = typeof colors[number];

/** What the API allows. */
export const limits = { title: 100, note: 500, tag: 32, tags: 12 } as const;

/** What a bookmark is for, with what is known about it now, so that it still says something if the catalog loses it. */
export interface Place {
	/** `system-<address>`, `body-<address>-<body ID>` or `station-<market ID>`. The IDs exceed 2^53, so they stay text. */
	place: string;
	name: string;
	/** Null for a station that nobody has reported. */
	system_address: string | null;
	system_name: string | null;
	position: Position | null;
}
export interface Bookmark extends Place {
	title: string;
	note: string;
	color: Color;
	tags: string[];
	added_at_unix: number;
}
/** What people choose for a bookmark, apart from its tags. */
export interface Own { title: string; note: string; color: Color }
/** What is left out stays as it is. */
export interface Change extends Partial<Own> {
	places: string[];
	/** What it replaces. If something else is there by now, the change is refused. */
	was?: Partial<Own>;
	add_tags?: string[];
	remove_tags?: string[];
}
export interface Library {
	kept: "account" | "browser";
	/** Whose it is, if an account keeps it. */
	account?: string;
	/** As many as anybody can have. */
	most: number;
	/** The newest first. */
	bookmarks: Bookmark[];
}

export type Edit = { add: Bookmark[] } | { change: Change } | { remove: string[] };

const known = (coords?: readonly (number | null | undefined)[] | null): Position | null =>
	coords?.length === 3 && coords.every(axis => typeof axis === "number" && Number.isFinite(axis)) ? coords as unknown as Position : null;
interface InSystem { address: string; name?: string | null; position?: readonly (number | null | undefined)[] | null }
const inSystem = ({ address, name, position }: InSystem) => ({ system_address: address, system_name: name || null, position: known(position) });

export const systemPlace = (system: InSystem): Place =>
	({ place: `system-${system.address}`, name: system.name || `System ${system.address}`, ...inSystem(system) });
export const bodyPlace = (system: InSystem, id: string | number, name?: string | null): Place =>
	({ place: `body-${system.address}-${id}`, name: name || `${system.name || `System ${system.address}`}, body ${id}`, ...inSystem(system) });
export const stationPlace = (id: string, name: string, system?: InSystem | null): Place =>
	({ place: `station-${id}`, name, ...system ? inSystem(system) : { system_address: null, system_name: null, position: null } });

export const kindOf = ({ place }: Pick<Place, "place">) => place.slice(0, place.indexOf("-")) as "system" | "body" | "station";
/** The page that is about a place. */
export const pageOf = (bookmark: Place) => {
	const id = bookmark.place.slice(bookmark.place.indexOf("-") + 1);
	return kindOf(bookmark) === "station" ? { to: "/station/$id", params: { id } } as const
		: { to: "/system/$address", params: { address: bookmark.system_address! }, search: kindOf(bookmark) === "body" ? { tab: "bodies" } : {} } as const;
};

const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();
/** Text as the API takes it. A tab, which only a paste brings, becomes a space. */
export const plain = (text: string) => text.replace(/[^\P{Cc}\n]/gu, " ").trim();
/** Whether nobody could see it, such as a space of no width. */
export const isBlank = (text: string) => /^[\s\u2800\p{Default_Ignorable_Code_Point}]*$/u.test(text);
/** What somebody typed with commas between the tags: each once, whatever its case. */
export const readTags = (text: string) => text.split(",").map(plain).filter(tag => !isBlank(tag))
	.filter((tag, at, all) => all.findIndex(other => same(tag, other)) === at);

/** The list after an edit. The API does the same, so the page need not wait for it. */
export function edited(list: readonly Bookmark[], edit: Edit): Bookmark[] {
	if ("add" in edit) {
		const kept = new Set(list.map(({ place }) => place));
		return [...edit.add.filter(({ place }) => !kept.has(place)), ...list].sort((a, b) => b.added_at_unix - a.added_at_unix);
	}
	if ("remove" in edit) return list.filter(({ place }) => !edit.remove.includes(place));
	const { places, was: _, add_tags = [], remove_tags = [], ...rest } = edit.change;
	return list.map(bookmark => !places.includes(bookmark.place) ? bookmark : {
		...bookmark, ...rest,
		tags: readTags([...bookmark.tags.filter(tag => !remove_tags.some(gone => same(tag, gone))), ...add_tags].join(",")),
	});
}

/** The list after the API's answer to an edit, which has what is there now, or what was removed. */
export function answered(list: readonly Bookmark[], edit: Edit, answer: readonly Bookmark[]): Bookmark[] {
	const now = new Map("remove" in edit ? [] : answer.map(bookmark => [bookmark.place, bookmark]));
	if ("add" in edit) return [...answer, ...list.filter(({ place }) => !now.has(place))].sort((a, b) => b.added_at_unix - a.added_at_unix);
	// A place that is missing from the answer was removed elsewhere.
	const places = new Set("remove" in edit ? edit.remove : edit.change.places);
	return list.flatMap(bookmark => places.has(bookmark.place) ? now.get(bookmark.place) ?? [] : bookmark);
}

/** Whether a change would replace something that its author never saw. */
export const isStale = (bookmark: Bookmark, { was = {}, ...change }: Change) => (["title", "note", "color"] as const).some(field =>
	was[field] !== undefined && change[field] !== undefined && ![was[field], change[field]].includes(bookmark[field]));

const path = "/v1/dashboard/bookmarks";
/** Where a browser keeps them for a server without accounts. */
export const browserKey = "eddington.bookmarks";

function inBrowser(): Bookmark[] {
	try {
		const list: unknown = JSON.parse(localStorage.getItem(browserKey) ?? "[]");
		return Array.isArray(list) ? list : [];
	} catch { return []; }
}

/** Null if the server is older than this page and has none. */
export async function readLibrary(signal: AbortSignal, token?: string): Promise<Library | null> {
	try {
		const answer = await readJson<Omit<Library, "bookmarks"> & { bookmarks?: Bookmark[] }>(path, signal, token);
		return { ...answer, bookmarks: answer.kept === "browser" ? inBrowser() : answer.bookmarks ?? [] };
	} catch (error) {
		if (error instanceof FeedHttpError && error.status === 404) return null;
		throw error;
	}
}

/** A request may have 1 MiB, and a full library can have more. */
const mostBytes = 500_000;
function parts(bookmarks: readonly Bookmark[], most: number) {
	const parts: Bookmark[][] = [];
	let size = Infinity;
	for (const bookmark of bookmarks) {
		const bytes = new TextEncoder().encode(JSON.stringify(bookmark)).length + 1;
		if (size + bytes > mostBytes || parts.at(-1)!.length === most) { parts.push([]); size = 0; }
		parts.at(-1)!.push(bookmark);
		size += bytes;
	}
	return parts;
}

function saveInBrowser(most: number, edit: Edit): Bookmark[] {
	const before = inBrowser(), list = edited(before, edit);
	if ("add" in edit && list.length > most) throw new FeedHttpError(409, "too_many_bookmarks");
	if ("change" in edit && before.some(bookmark => edit.change.places.includes(bookmark.place) && isStale(bookmark, edit.change))) throw new FeedHttpError(409, "changed_elsewhere");
	if (list.some(({ tags }) => tags.length > limits.tags)) throw new FeedHttpError(400, "invalid_request");
	try { localStorage.setItem(browserKey, JSON.stringify(list)); } catch { throw new FeedHttpError(409, "too_many_bookmarks"); }
	const places = "add" in edit ? edit.add.map(({ place }) => place) : "remove" in edit ? edit.remove : edit.change.places;
	return ("remove" in edit ? before : list).filter(({ place }) => places.includes(place));
}

/** Returns the bookmarks that it is about as they are now, or as they were if it removes them. An addition can be sent again if a part of it failed. */
export async function save({ kept, most, account }: Library, edit: Edit): Promise<Bookmark[]> {
	if (kept === "browser") return saveInBrowser(most, edit);
	if ("change" in edit) return send("PATCH", path, { account, ...edit.change });
	if ("remove" in edit) return send("POST", `${path}/remove`, { account, places: edit.remove });
	const answers: Bookmark[] = [];
	for (const bookmarks of parts(edit.add, most)) answers.push(...await send("POST", path, { account, bookmarks }));
	return answers;
}

async function send(method: string, target: string, body: object): Promise<Bookmark[]> {
	const response = await fetch(target, {
		method, mode: "same-origin", credentials: "same-origin", cache: "no-store", redirect: "error",
		// The page's no-referrer policy would send `Origin: null`, which the API refuses.
		referrerPolicy: "same-origin",
		headers: { "content-type": "application/json" }, body: JSON.stringify(body),
	});
	if (response.ok) return (await response.json() as { bookmarks: Bookmark[] }).bookmarks;
	const problem = await response.json().catch(() => undefined) as { error?: string } | undefined;
	if (response.status === 401) throw new ReaderRefused();
	throw new FeedHttpError(response.status, problem?.error);
}

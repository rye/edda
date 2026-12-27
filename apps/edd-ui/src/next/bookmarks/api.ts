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
/** What is left out stays as it is. */
export interface Change {
	places: string[];
	title?: string;
	note?: string;
	color?: Color;
	add_tags?: string[];
	remove_tags?: string[];
}
export interface Library {
	kept: "account" | "browser";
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
/** What somebody typed with commas between the tags: each once, whatever its case. */
export const readTags = (text: string) => text.split(",").map(tag => tag.trim()).filter(Boolean)
	.filter((tag, at, all) => all.findIndex(other => same(tag, other)) === at);

/** The list after an edit. The API does the same, so the page need not wait for it. */
export function edited(list: readonly Bookmark[], edit: Edit): Bookmark[] {
	if ("add" in edit) {
		const kept = new Set(list.map(({ place }) => place));
		return [...edit.add.filter(({ place }) => !kept.has(place)), ...list].sort((a, b) => b.added_at_unix - a.added_at_unix);
	}
	if ("remove" in edit) return list.filter(({ place }) => !edit.remove.includes(place));
	const { places, add_tags = [], remove_tags = [], ...rest } = edit.change;
	return list.map(bookmark => !places.includes(bookmark.place) ? bookmark : {
		...bookmark, ...rest,
		tags: readTags([...bookmark.tags.filter(tag => !remove_tags.some(gone => same(tag, gone))), ...add_tags].join(",")),
	});
}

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
		const answer = await readJson<{ kept: Library["kept"]; most: number; bookmarks?: Bookmark[] }>(path, signal, token);
		return { ...answer, bookmarks: answer.kept === "browser" ? inBrowser() : answer.bookmarks ?? [] };
	} catch (error) {
		if (error instanceof FeedHttpError && error.status === 404) return null;
		throw error;
	}
}

export async function save({ kept, most }: Library, edit: Edit): Promise<void> {
	if (kept === "browser") {
		const list = edited(inBrowser(), edit);
		if ("add" in edit && list.length > most) throw new FeedHttpError(409, "too_many_bookmarks");
		if (list.some(({ tags }) => tags.length > limits.tags)) throw new FeedHttpError(400, "invalid_request");
		return localStorage.setItem(browserKey, JSON.stringify(list));
	}
	const [method, target, body] = "add" in edit ? ["POST", path, { bookmarks: edit.add }] as const
		: "change" in edit ? ["PATCH", path, edit.change] as const : ["POST", `${path}/remove`, { places: edit.remove }] as const;
	const response = await fetch(target, {
		method, mode: "same-origin", credentials: "same-origin", cache: "no-store", redirect: "error",
		// The page's no-referrer policy would send `Origin: null`, which the API refuses.
		referrerPolicy: "same-origin",
		headers: { "content-type": "application/json" }, body: JSON.stringify(body),
	});
	if (response.ok) return;
	const problem = await response.json().catch(() => undefined) as { error?: string } | undefined;
	if (response.status === 401) throw new ReaderRefused();
	throw new FeedHttpError(response.status, problem?.error);
}

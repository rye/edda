// Whom a commander supports or opposes, and where that is kept: with the account, or in this browser if the server has no accounts.
import { FeedHttpError, forCommander, readJson } from "../feeds";
import { sendChange } from "../own-changes";
import { powerName } from "../places/names";
import { powers, superpowers } from "../powers";

export type Kind = "power" | "superpower" | "faction";
/** `neither` is an answer too: nobody is to suggest that name again. */
export type Side = "support" | "oppose" | "neither";
export interface Named {
	kind: Kind;
	/** The game's name of a minor faction, or else the name that the searches take, such as `edmund_mahon`. */
	name: string;
}
export interface Stance extends Named { side: Side }
/** Without a `side`, the name leaves the list. `was` is what the page showed. */
export interface Change extends Named { was?: Side; side?: Side }

export interface List {
	kept: "account" | "browser";
	/** Whose it is, if an account keeps it. */
	account?: string;
	/** Which of the account's lists it is. */
	commander: string;
	/** As many names as a list can have. */
	most: number;
	stances: Stance[];
}

const code = (name: string) => name.toLowerCase().replace(/[^a-z]+/g, "_");
/** The name of a power as the searches take it, or undefined if it is none. */
export const powerOf = (name: string): string | undefined => powers.find(power => power === code(name));
export const superpowerOf = (name: string): string | undefined => superpowers.find(superpower => superpower === code(name));

/** Names from anywhere, as a list has them. Undefined for those that nobody can take a side on, such as "independent". */
export function named(kind: Kind, name?: string | null): Named | undefined {
	const known = !name ? undefined : kind === "power" ? powerOf(name) : kind === "superpower" ? superpowerOf(name) : name.trim();
	return known ? { kind, name: known } : undefined;
}
/** The name as people read it. */
export const nameOf = ({ kind, name }: Named) => kind === "faction" ? name : powerName(name);
export const kindNames: Readonly<Record<Kind, string>> = { power: "Power", superpower: "Superpower", faction: "Minor faction" };

const order: readonly Kind[] = ["power", "superpower", "faction"];
const isSame = (a: Named, b: Named) => a.kind === b.kind && a.name.toLowerCase() === b.name.toLowerCase();
export const find = (list: readonly Stance[], one: Named) => list.find(other => isSame(one, other));

/** The list after a change. The API does the same, so the page need not wait for it. */
export function changed(list: readonly Stance[], { kind, name, side }: Change): Stance[] {
	const before = find(list, { kind, name });
	return [...list.filter(one => one !== before), ...side ? [{ kind, name: before?.name ?? name, side }] : []]
		.sort((a, b) => order.indexOf(a.kind) - order.indexOf(b.kind) || (a.name < b.name ? -1 : 1));
}

const path = "/v1/dashboard/stances";
/** Where a browser keeps a commander's list for a server without accounts. */
export const browserKey = (commander: string) => `eddington.stances.${commander}`;

function inBrowser(commander: string): Stance[] {
	try {
		const list: unknown = JSON.parse(localStorage.getItem(browserKey(commander)) ?? "[]");
		return Array.isArray(list) ? list : [];
	} catch { return []; }
}

/** Null if there is nobody to have a list, or if the server is older than this page. */
export async function readStances(signal: AbortSignal, token?: string, commander?: string): Promise<List | null> {
	try {
		const answer = await readJson<Omit<List, "stances"> & { stances?: Stance[] }>(forCommander(path, commander), signal, token);
		return { ...answer, stances: answer.kept === "browser" ? inBrowser(answer.commander) : answer.stances ?? [] };
	} catch (error) {
		if (error instanceof FeedHttpError && (error.status === 404 || error.code === "commander_required")) return null;
		throw error;
	}
}

/** Returns the whole list as it is afterwards. */
export async function save({ kept, account, commander, most }: List, change: Change): Promise<Stance[]> {
	if (kept === "account") return (await sendChange<{ stances: Stance[] }>("PATCH", path, { account, commander, changes: [change] })).stances;
	const before = inBrowser(commander), now = find(before, change)?.side;
	if (now !== change.was && now !== change.side) throw new FeedHttpError(409, "changed_elsewhere");
	const list = changed(before, change);
	if (list.length > most) throw new FeedHttpError(409, "too_many_stances");
	try { localStorage.setItem(browserKey(commander), JSON.stringify(list)); } catch { throw new FeedHttpError(409, "too_many_stances"); }
	return list;
}

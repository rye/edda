// Where plans are kept: with the account, or in this browser if the server has no accounts.
import { FeedHttpError, readJson } from "../../feeds";
import { sendChange } from "../../own-changes";
import { readPlan, type Plan } from "../../colony/plan";

/** A plan, and which of its versions it is. Each change gives it another revision, and none comes twice. */
export interface Kept { revision: string; plan: Plan }
export interface Shelf {
	kept: "account" | "browser";
	/** Whose it is, if an account keeps it. */
	account?: string;
	/** As many as anybody can have. */
	most: number;
	plans: Kept[];
	/** What the plans are called that this page can't read, because a newer one made them. */
	unreadable: string[];
}
/** Something else is there than what a change is based on: this, or nothing anymore. */
export class ChangedElsewhere extends Error {
	constructor(readonly now: Kept | null) { super("changed_elsewhere"); }
}

const path = "/v1/dashboard/colony-plans";
/** The plans of a browser, for a server without accounts. */
export const browserKey = "eddington.colony-plans";
interface Raw { revision: string; plan: unknown }

const read = ({ revision, plan }: Raw): Kept | undefined => { const known = readPlan(plan); return known && { revision, plan: known }; };
function sorted(all: readonly Raw[]): Pick<Shelf, "plans" | "unreadable"> {
	return { plans: all.flatMap(one => read(one) ?? []), unreadable: all.filter(one => !read(one)).map(({ plan }) => (plan as Partial<Plan> | null)?.system?.name ?? "an unknown system") };
}
function inBrowser(): Raw[] {
	try {
		const list: unknown = JSON.parse(localStorage.getItem(browserKey) ?? "[]");
		return Array.isArray(list) ? list.filter(one => typeof one?.revision === "string") : [];
	} catch { return []; }
}
function keepInBrowser(all: readonly Raw[]) {
	try { localStorage.setItem(browserKey, JSON.stringify(all)); } catch { throw new FeedHttpError(507, "no_room"); }
}
/** What this browser kept without an account. */
export const leftInBrowser = () => sorted(inBrowser());

export async function readShelf(signal: AbortSignal, token?: string): Promise<Shelf> {
	try {
		const { plans, ...answer } = await readJson<Omit<Shelf, "plans" | "unreadable"> & { plans?: Raw[] }>(path, signal, token);
		return { ...answer, ...sorted(answer.kept === "browser" ? inBrowser() : plans ?? []) };
	} catch (error) {
		// The server is older than this page. Once it is not, the account can take over what the browser kept.
		if (error instanceof FeedHttpError && error.status === 404) return { kept: "browser", most: 100, ...leftInBrowser() };
		throw error;
	}
}

/** The place in the browser's list where a change goes, if it is based on what is there. Another tab may have changed it. */
function placeOf(all: readonly Raw[], id: string, was: string | null) {
	const at = all.findIndex(({ plan }) => (plan as Partial<Plan> | null)?.id === id), there = all[at];
	if ((there?.revision ?? null) !== was) throw elsewhere(there ?? null);
	return at;
}
function elsewhere(now: Raw | null) {
	const kept = now && read(now);
	return kept === undefined ? new FeedHttpError(409, "newer_page") : new ChangedElsewhere(kept);
}
async function send(method: string, target: string, body: object, leaving?: boolean) {
	try {
		await sendChange(method, target, body, leaving);
	} catch (error) {
		throw error instanceof FeedHttpError && error.code === "changed_elsewhere" ? elsewhere((error.answer as { now: Raw | null }).now) : error;
	}
}

/** Keeps a plan in place of the revision `was`, or as a new one if that is null. */
export async function savePlan({ kept, account, most }: Shelf, was: string | null, { revision, plan }: Kept, leaving?: boolean): Promise<void> {
	if (kept === "account") return send("PUT", path, { account, was, revision, plan }, leaving);
	if (!readPlan(plan)) throw new FeedHttpError(400, "invalid_request");
	const all = inBrowser(), at = placeOf(all, plan.id, was);
	if (at < 0 && all.length >= most) throw new FeedHttpError(409, "too_many_colony_plans");
	keepInBrowser(at < 0 ? [...all, { revision, plan }] : all.with(at, { revision, plan }));
}
export async function removePlan({ kept, account }: Shelf, id: string, was: string, leaving?: boolean): Promise<void> {
	if (kept === "account") return send("POST", `${path}/remove`, { account, id, was }, leaving);
	const all = inBrowser();
	if (all.some(({ plan }) => (plan as Partial<Plan> | null)?.id === id)) keepInBrowser(all.toSpliced(placeOf(all, id, was), 1));
}
/** Takes a plan out of the browser that the account has now. */
export const forgetInBrowser = (revision: string) => keepInBrowser(inBrowser().filter(one => one.revision !== revision));

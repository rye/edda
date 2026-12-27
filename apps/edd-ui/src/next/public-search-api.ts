// The searches that anyone may run, and why one doesn't run. See docs/PUBLIC-SEARCH.md.
import { parseExact } from "./feeds";
import type { Position } from "./search-columns";
import { identities } from "./search-api";

export type Fields = Readonly<Record<string, unknown>>;
export interface PublicRequest { center: Position; radius_ly?: unknown; limit?: unknown; filter: Fields }

/** A search that would run now, near its center. */
export interface Offer {
	kind: string;
	request: PublicRequest;
	/** How far from its center it may be asked for. */
	within_ly: number;
	/** After a refusal: the fields that it answers another question with. */
	differs?: readonly string[];
}

/** Whether waiting helps. Otherwise only another search does. */
type Kind = "ended" | "later";
interface Text { kind: Kind; title: string; next: string }

const texts = {
	limited_caller: { kind: "later", title: "You have reached the limit for one visitor.", next: "It fills up again by itself." },
	limited_everyone: { kind: "later", title: "Visitors have reached the limit for everyone together.", next: "It fills up again by itself." },
	busy: { kind: "later", title: "Search is busy.", next: "Other searches are still running." },
	unavailable: { kind: "later", title: "Search is unavailable.", next: "The server did not answer the question." },
	timeout: { kind: "later", title: "The search took too long.", next: "Another search may be quicker." },
	not_approved: { kind: "ended", title: "This search is not open to visitors.", next: "Waiting does not change that. Choose one that is, or sign in." },
	not_proven: { kind: "ended", title: "This search is closed to visitors for now.", next: "Nothing shows that it is quick enough. Choose another, or sign in." },
	exceeds_limits: { kind: "ended", title: "This search is too large for visitors.", next: "Waiting does not change that. Choose a smaller one, or sign in." },
	needs_private_data: { kind: "ended", title: "This search needs an account.", next: "It uses what a commander has done. Sign in, or choose another search." },
	invalid_request: { kind: "ended", title: "This search did not work.", next: "Check the values and search again." },
	unknown_search: { kind: "ended", title: "There is no such search for visitors.", next: "Choose another, or sign in." },
} as const satisfies Record<string, Text>;
export type Reason = keyof typeof texts;

export class PublicFailure extends Error {
	/** When the same search may work, for one that only time refuses. */
	readonly retryAt?: number;
	constructor(readonly reason: Reason, readonly seconds?: number, readonly alternatives: readonly Offer[] = []) {
		super(texts[reason].title);
		if (this.text.kind === "later") this.retryAt = Date.now() + (seconds ?? 5) * 1000;
	}
	get text(): Text { return texts[this.reason]; }
}

const isPosition = (value: unknown): value is Position => Array.isArray(value) && value.length === 3 && value.every(Number.isFinite);
const isFields = (value: unknown): value is Fields => typeof value === "object" && value !== null && !Array.isArray(value);
function offersOf(value: unknown): Offer[] {
	const offers = Array.isArray(value) ? value as Offer[] : [];
	return offers.filter(offer => typeof offer?.kind === "string" && Number.isFinite(offer.within_ly) && isPosition(offer.request?.center) && isFields(offer.request.filter));
}

function reasonOf(status: number, answer: Fields): Reason {
	const { error, reason, limit } = answer;
	if (error === "public_search_refused" && typeof reason === "string" && Object.hasOwn(texts, reason)) return reason as Reason;
	if (error === "public_search_limited") return limit === "caller" ? "limited_caller" : "limited_everyone";
	if (status === 429 || String(error).endsWith("_busy")) return "busy";
	if (error === "galaxy_query_timeout" || status === 408) return "timeout";
	return status === 400 || status === 413 ? "invalid_request" : status === 404 ? "unknown_search" : "unavailable";
}

async function read(path: string, signal?: AbortSignal, request?: PublicRequest): Promise<Fields> {
	const response = await fetch(path, {
		signal, method: request ? "POST" : "GET",
		// Who asks makes no difference to the answer, so nothing says it.
		mode: "same-origin", credentials: "omit", referrerPolicy: "same-origin", cache: "no-store", redirect: "error",
		headers: request && { "content-type": "application/json" }, body: request && JSON.stringify(request),
	});
	if (response.ok) return parseExact(await response.text(), identities);
	const answer: unknown = await response.json().catch(() => undefined);
	const fields = isFields(answer) ? answer : {};
	const seconds = Number(fields.retry_after_seconds ?? response.headers.get("retry-after") ?? NaN);
	throw new PublicFailure(reasonOf(response.status, fields), seconds > 0 ? seconds : undefined, offersOf(fields.alternatives));
}

const told = (error: unknown) => error instanceof PublicFailure ? error : new PublicFailure("unavailable");

/** What visitors may search for now. Null if this server has no search for them. */
export async function listOffers(signal: AbortSignal): Promise<{ isAvailable: boolean; offers: readonly Offer[] } | null> {
	try {
		const { status, searches } = await read("/v1/public/search", signal);
		return typeof status === "string" ? { isAvailable: status === "available", offers: offersOf(searches) } : null;
	} catch (error) {
		if (signal.aborted) throw error;
		const failure = told(error);
		// Only a server with such a search has a limit for it. Everything else leaves the sign-in page as it is.
		if (failure.reason.startsWith("limited") || failure.reason === "busy") throw failure;
		return null;
	}
}

export async function searchPublic(kind: string, request: PublicRequest): Promise<unknown> {
	try {
		return await read(`/v1/public/search/${kind}`, undefined, request);
	} catch (error) {
		throw told(error);
	}
}

/** Whether an offer runs at a place. The API decides, and this only says which place to ask for. */
export const covers = ({ request, within_ly }: Offer, place: Position) =>
	Math.hypot(...request.center.map((from, axis) => from - place[axis])) <= within_ly;

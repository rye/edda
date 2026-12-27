// Search requests and the reasons one can fail.
import { forCommander, parseExact, type Credentials } from "./feeds";

/** Round coverage down to a tenth, or to two significant digits below 1 ly. */
export function roundDown(radius: number) {
	if (!Number.isFinite(radius) || radius <= 0) return 0;
	const scale = 10 ** Math.min(20, Math.max(1, 1 - Math.floor(Math.log10(radius))));
	const units = Math.floor(radius * scale);
	return units / scale > radius ? (units - 1) / scale : units / scale;
}

export interface SearchRequest {
	path: string;
	/** Sent as a JSON POST. Without a body the search is a GET. */
	body?: Readonly<Record<string, unknown>>;
}

export type FailureReason = "invalid" | "unauthorized" | "refused" | "center" | "busy" | "timeout" | "unprepared" | "missing" | "unavailable" |
	"gone" | "running" | "commander" | "stale" | "spent";

export class SearchFailure extends Error {
	/** `detail` is the API's own words about what is wrong with the request. */
	constructor(readonly reason: FailureReason, readonly detail?: string) {
		super(failures[reason].title);
	}
}

/** What happened and what to do next. `retry` marks failures that the same search can outlive. */
export const failures: Record<FailureReason, { title: string; next: string; retry?: boolean }> = {
	invalid: { title: "This search did not work.", next: "Check the values and search again." },
	unauthorized: { title: "You are signed out.", next: "Sign in again, then search." },
	refused: { title: "You may not search from here.", next: "Open Eddington at its usual address, then search again." },
	center: { title: "Your position is unknown.", next: "Choose a center system, then search again." },
	busy: { title: "Search is busy.", next: "Other searches are still running. Try again in a few seconds.", retry: true },
	timeout: { title: "The search timed out.", next: "Try a smaller radius or stricter limits.", retry: true },
	unprepared: { title: "The galaxy is not ready yet.", next: "Its data is still being set up. Try again later.", retry: true },
	missing: { title: "This search is not available yet.", next: "The server needs an update first." },
	unavailable: { title: "Search is unavailable.", next: "The server did not answer. Try again in a minute.", retry: true },
	// Only for a search that goes on from an earlier part.
	gone: { title: "This search can no longer go on.", next: "Too much time has passed, or it went on somewhere else. Start it again." },
	running: { title: "This search is still running.", next: "Try again in a few seconds.", retry: true },
	commander: { title: "This search belongs to another commander.", next: "Switch back to go on, or start it again." },
	stale: { title: "The galaxy data has changed.", next: "The parts of this search would no longer fit together. Start it again." },
	spent: { title: "This search has had all the time it may take.", next: "Try a smaller radius or stricter limits." },
};

/** Identities exceed 2^53, so they stay decimal strings even when sent as numbers. */
const identities = new Set(["address", "system_address", "market_id"]);

const continuationFailures: Readonly<Record<string, FailureReason>> = {
	search_continuation_gone: "gone",
	search_continuation_running: "running",
	search_continuation_other_commander: "commander",
	search_continuation_stale: "stale",
	search_continuation_work_limit: "spent",
};

export function failureReason(status: number, code?: unknown): FailureReason {
	const name = typeof code === "string" ? code : "";
	if (Object.hasOwn(continuationFailures, name)) return continuationFailures[name];
	if (status === 400 || status === 413) return "invalid";
	if (status === 401) return "unauthorized";
	if (status === 403) return "refused";
	if (status === 404 || status === 405) return "missing";
	if (status === 409 && name.startsWith("center_unavailable")) return "center";
	if (status === 429) return "busy";
	if (status === 503 && name.endsWith("_busy")) return "busy";
	if (status === 503 && name === "galaxy_query_timeout") return "timeout";
	if (status === 503 && name === "typed_galaxy_unavailable") return "unprepared";
	return "unavailable";
}

export async function runSearch({ path, body }: SearchRequest, signal: AbortSignal,
	{ token, commander }: Pick<Credentials, "token" | "commander"> = {}): Promise<unknown> {
	try {
		const response = await fetch(forCommander(path, commander), {
			signal,
			method: body ? "POST" : "GET",
			mode: "same-origin",
			// The page's no-referrer policy would make this POST send `Origin: null`, which the API refuses.
			referrerPolicy: "same-origin",
			credentials: "same-origin",
			cache: "no-store",
			redirect: "error",
			headers: {
				...(body && { "content-type": "application/json" }),
				...(token && { authorization: `Bearer ${token}` }),
			},
			body: body && JSON.stringify(body),
		});
		if (!response.ok) {
			const problem = await response.json().catch(() => undefined) as { error?: unknown; detail?: unknown } | undefined;
			const detail = problem?.error === "refused" && typeof problem.detail === "string" ? problem.detail : undefined;
			throw new SearchFailure(failureReason(response.status, problem?.error), detail);
		}
		return parseExact(await response.text(), identities);
	} catch (error) {
		if (error instanceof SearchFailure || signal.aborted) throw error;
		throw new SearchFailure("unavailable");
	}
}

/** The names that a filter of the API knows. */
export async function listTerms(vocabulary: string, signal: AbortSignal, token?: string): Promise<readonly string[]> {
	const payload = await runSearch({ path: "/v1/dashboard/search/galaxy/terms", body: { vocabulary } }, signal, { token });
	const terms = (payload as { terms?: unknown } | null)?.terms;
	return Array.isArray(terms) ? terms.filter(term => typeof term === "string") : [];
}

// Search requests and the reasons one can fail.
import { forCommander, parseExact, type Credentials } from "./feeds";

export interface SearchRequest {
	path: string;
	/** Sent as a JSON POST. Without a body the search is a GET. */
	body?: Readonly<Record<string, unknown>>;
}

export type FailureReason = "invalid" | "unauthorized" | "refused" | "center" | "busy" | "timeout" | "unprepared" | "missing" | "unavailable";

export class SearchFailure extends Error {
	/** `detail` is the API's own words about what is wrong with the request. */
	constructor(readonly reason: FailureReason, readonly detail?: string) {
		super(failures[reason].title);
	}
}

/** What happened and what to do next. `retry` marks failures that the same search can outlive. */
export const failures: Record<FailureReason, { title: string; next: string; retry?: boolean }> = {
	invalid: { title: "The API refused this search.", next: "Check the values and search again." },
	unauthorized: { title: "Not authorized.", next: "Enter a valid reader token to search." },
	refused: { title: "Not authorized from this address.", next: "Open the dashboard at its own address and search again." },
	center: { title: "Your position is unknown.", next: "Choose a center system, then search again." },
	busy: { title: "Search is busy.", next: "Other searches are still running. Try again in a few seconds.", retry: true },
	timeout: { title: "The search timed out.", next: "Try a smaller radius or stricter limits.", retry: true },
	unprepared: { title: "The galaxy tables are not ready.", next: "Check that the API has a galaxy database and run edd-galaxy-store install, then search again.", retry: true },
	missing: { title: "The API does not have this search yet.", next: "Restart the API after upgrading it." },
	unavailable: { title: "Search is unavailable.", next: "Check that the API and its database are running, then try again.", retry: true },
};

/** Identities exceed 2^53, so they stay decimal strings even when sent as numbers. */
const identities = new Set(["address", "system_address", "market_id"]);

export function failureReason(status: number, code?: unknown): FailureReason {
	const name = typeof code === "string" ? code : "";
	if (status === 400 || status === 413) return "invalid";
	if (status === 401) return "unauthorized";
	if (status === 403) return "refused";
	if (status === 404 || status === 405) return "missing";
	if (status === 409 && name.startsWith("center_unavailable")) return "center";
	if (status === 429) return "busy";
	if (status === 503 && name === "galaxy_query_busy") return "busy";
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

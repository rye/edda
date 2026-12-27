// Reads and changes the trips that the server keeps for one commander, and says what they show.
// docs/EXPEDITION-PROGRESS.md
import { useQuery, type QueryClient } from "@tanstack/react-query";
import { useEffect } from "react";
import { FeedHttpError, forCommander, number, parseExact, ReaderRefused, readJson, type Credentials, type Revision } from "../../feeds";
import { inTurnWhenBusy, urgency } from "../../private-reads";
import type { Vec3 } from "../camera";
import type { Route } from "./draw";
import type { Leg } from "./planner";
import { findsText, nameOf, plural } from "./words";

export const expeditionsPath = "/v1/dashboard/commander/expeditions";
/** What the server keeps of one trip. */
export const mostStops = 64;
/** While a trip is active. */
export const followMs = 10_000;

export type StopStatus = "untracked" | "planned" | "plotted" | "visited" | "honked" | "surveyed";
export interface Observed {
	arrivals: number; systems_visited: number; systems_honked: number; systems_surveyed: number;
	bodies_found: number; stars: number; planets: number; planets_mapped: number; rings_mapped: number; belt_clusters: number; unclassified: number;
	game_undiscovered: number; game_unmapped: number;
}
export interface StopObserved extends Observed {
	began_here: boolean;
	first_arrived_at: string | null;
	last_arrived_at: string | null;
	body_count: number | null;
	bodies_not_found: number | null;
	complete: boolean | null;
	may_be_outdated: boolean;
}
export interface PublicChange {
	what: "system" | "body_count" | "body" | "detail";
	outcome: "confirmed" | "not_published" | "already_public" | "unresolved";
	reason: "no_baseline" | "baseline_incomplete" | "late_baseline" | "route" | "plot_or_visit" | "other_report" | "no_observation" | "journal_gap" | "undated" | "unwatched" | null;
	count: number;
}
/** One look at the public catalog. Without `is_complete`, a missing system proves nothing. */
export interface CatalogCheck {
	checked_at: string | null;
	is_complete: boolean;
	catalog: { state: string; route_only: boolean; last_reported_at: string | null; reported_total: number | null; cataloged: number; lacking_detail: number } | null;
}
export interface TripStop {
	kind: Leg["kind"];
	address: string | null;
	name: string;
	position_ly: readonly number[];
	note: string | null;
	status: StopStatus;
	is_done: boolean;
	is_skipped: boolean;
	is_passed: boolean;
	plotted_at: string | null;
	observed: StopObserved | null;
	comparison: { start: CatalogCheck | null; latest: CatalogCheck | null; before_plot: { plotted_at: string | null; class: string; uncertain_because: string | null } | null };
	changes: PublicChange[];
}
export interface TripSummary { id: string; is_active: boolean; started_at: string | null; ended_at: string | null; stops: number; first_stop: string | null; last_stop: string | null }
export interface TripProgress extends Omit<TripSummary, "stops"> {
	parts: { started_at: string | null; ended_at: string | null }[];
	progress: { stops: number; done: number; skipped: number; passed: number; remaining: number };
	baseline: { status: "complete" | "partial" | "pending" | "not_configured"; systems: number; checked: number; is_whole_catalog: boolean; first_checked_at: string | null; last_checked_at: string | null };
	jumps: number;
	on_plan: { observed: Observed; changes: PublicChange[] };
	elsewhere: { observed: Observed; changes: PublicChange[] };
	journal: { may_be_incomplete: boolean; is_behind: boolean; lost_records: number; is_truncated: boolean; commander_reset: boolean };
	stops: TripStop[];
}
export interface ExpeditionsFeed {
	schema_version: number;
	/** The newest first. */
	expeditions: TripSummary[];
	/** The trip that was asked for, or else the active one. */
	selected: TripProgress | null;
	caveat: string;
}

interface NewStop { kind: Leg["kind"]; address: string | null; name: string; position_ly: [number, number, number]; note?: string }
export type TripChange =
	| { action: "start"; stops: NewStop[] }
	| { action: "finish" | "resume" | "delete"; expedition: string }
	| { action: "skip"; expedition: string; stop: number; skipped: boolean };

const keyOf = (revision: Revision, trip = "active") => ["expeditions", revision, trip] as const;

/** Reads the active trip, or the one with this ID. */
export function useExpeditions({ token, commander, revision, onRefused }: Credentials, trip?: string) {
	const query = useQuery({
		queryKey: keyOf(revision, trip),
		queryFn: async ({ signal, client, queryKey }) => {
			const path = trip === undefined ? expeditionsPath : `${expeditionsPath}?expedition=${encodeURIComponent(trip)}`;
			try {
				return await inTurnWhenBusy(signal, signal => readJson<ExpeditionsFeed>(forCommander(path, commander), signal, token),
					client.getQueryData(queryKey) ? urgency.refresh : urgency.missing);
			} catch (error) {
				// Nothing from before a refusal may stay on the screen.
				if (error instanceof ReaderRefused && !signal.aborted) client.setQueryData(queryKey, null);
				throw error;
			}
		},
		refetchInterval: ({ state }) => state.data?.selected && (state.data.selected.is_active || trip !== undefined) && !(state.error instanceof ReaderRefused) ? followMs : false,
		refetchOnWindowFocus: ({ state }) => !(state.error instanceof ReaderRefused),
		retry: false,
	});
	const refused = query.error instanceof ReaderRefused;
	useEffect(() => { if (refused) onRefused?.(); }, [refused, onRefused]);
	return { feed: refused ? undefined : query.data ?? undefined, error: query.error, refetch: query.refetch };
}

/** The server keeps no trips, because it is older or reads no journal. */
export const isMissing = (error: unknown) => error instanceof FeedHttpError && error.status === 404 && error.code !== "expedition_not_found";

/** Why a change was not made, for the person who asked for it. */
export class TripChangeError extends Error {}
const refusals: Record<string, string> = {
	admin_required: "Only an administrator can change an expedition.",
	dashboard_origin_refused: "The server refused the change, because it did not come from its own page.",
	expedition_active: "Another expedition is active. Finish it first.",
	expedition_finished: "This expedition is finished already.",
	expedition_resumed_too_often: "This expedition was resumed too often. Start a new one.",
	expedition_not_found: "This expedition is no longer there.",
	invalid_expedition_change: "The server did not understand the change. This page and the server may be of different versions. Reload the page, then try again.",
	expeditions_unavailable: "The file with your expeditions could not be read or written, and nothing was changed.",
};

export async function changeTrip(change: TripChange, { token, commander, onRefused }: Credentials): Promise<ExpeditionsFeed> {
	const unknown = "The server did not answer, so nobody knows whether this was saved. Look at the expedition before you try again.";
	let response: Response, body: string;
	try {
		response = await fetch(forCommander(expeditionsPath, commander), {
			method: "POST", mode: "same-origin", referrerPolicy: "same-origin", credentials: "same-origin", redirect: "error", cache: "no-store",
			headers: { "content-type": "application/json", ...token && { authorization: `Bearer ${token}` } },
			body: JSON.stringify(change), signal: AbortSignal.timeout(10_000),
		});
		body = await response.text();
	} catch {
		throw new TripChangeError(unknown);
	}
	if (response.ok) {
		try { return parseExact<ExpeditionsFeed>(body); } catch { throw new TripChangeError(unknown); }
	}
	let code: unknown;
	try { code = JSON.parse(body)?.error; } catch { /* A proxy answers without a code. */ }
	const known = typeof code === "string" ? refusals[code] : undefined;
	if (!known && (response.status === 401 || response.status === 403)) onRefused?.();
	throw new TripChangeError(known ?? (response.status === 404 ? "This server keeps no expeditions." : response.status >= 500 && response.status !== 503 ? unknown : "The change was not accepted. Try again."));
}

/** Shows the answer to a change at once, for everything that reads trips. */
export async function keepAnswer(client: QueryClient, revision: Revision, answer: ExpeditionsFeed) {
	// An answer from before the change must not replace it.
	await client.cancelQueries({ queryKey: ["expeditions", revision] });
	const { selected, expeditions } = answer;
	if (selected) client.setQueryData(keyOf(revision, selected.id), answer);
	if (selected?.is_active) client.setQueryData(keyOf(revision), answer);
	else if (!expeditions.some(trip => trip.is_active)) client.setQueryData(keyOf(revision), { ...answer, selected: null });
	else await client.invalidateQueries({ queryKey: keyOf(revision) });
}

/** The stops of a plan, as the server keeps them. */
export const stopsOf = (legs: readonly Leg[]): NewStop[] => legs.map(({ kind, to, lead }) => ({
	kind, address: to.address ?? null, name: nameOf(to), position_ly: [to.position.x, to.position.y, to.position.z],
	...lead && { note: findsText(lead.finds).join(", ") },
}));

export const placeOf = ({ position_ly: [x, y, z] }: TripStop): Vec3 => ({ x, y, z });
const isVisited = ({ status }: TripStop) => status === "visited" || status === "honked" || status === "surveyed";

/** What the map, the list and the status say about a stop, so that they never differ. */
export function stopWord(stop: TripStop): string {
	if (stop.is_done) return "done";
	if (stop.is_skipped) return "skipped";
	return { untracked: "not tracked", planned: "not visited", plotted: "plotted only", visited: "visited", honked: "honked", surveyed: "done" }[stop.status];
}

/** What each stop is called: a number for a target, as in the plan. */
export function titlesOf(stops: readonly TripStop[]) {
	let at = 0;
	return stops.map(({ kind }) => kind === "lead" ? `Stop ${++at}` : kind === "fuel" ? "Fuel" : "Return");
}

/** Broken lines lead to stops that nobody has reached. Where the trip began is not kept, so the first line begins at the first stop. */
export function routeOf({ stops }: TripProgress): Route {
	const titles = titlesOf(stops);
	return {
		start: placeOf(stops[0]), legs: stops.slice(1).map(stop => ({ to: { position: placeOf(stop) }, unverified: !isVisited(stop) })),
		marks: stops.map((stop, i) => ({ position: placeOf(stop), label: `${titles[i]} · ${stopWord(stop)}`, address: stop.address ?? undefined })),
	};
}

export const nextStop = (stops: readonly TripStop[]) => {
	const left = stops.filter(stop => !stop.is_done && !stop.is_skipped && stop.status !== "untracked");
	return left.find(stop => !stop.is_passed) ?? left[0];
};

export const progressText = ({ progress: { stops, done, skipped, remaining } }: TripProgress) =>
	`${number(done)} of ${plural(stops, "stop")} done · ${number(remaining)} left${skipped ? ` · ${number(skipped)} skipped` : ""}`;

/** What the journal says about a stop. */
export function observedText({ observed, kind }: TripStop): string | undefined {
	if (!observed) return;
	const { arrivals, began_here, systems_honked, bodies_found, body_count, planets_mapped, rings_mapped, may_be_outdated } = observed;
	return [
		arrivals ? plural(arrivals, "arrival") : began_here ? "You were here when the trip began" : "No arrival in this trip",
		systems_honked ? "honked" : kind === "lead" && "not honked",
		bodies_found || body_count !== null ? body_count === null ? `${plural(bodies_found, "body", "bodies")} found of an unknown number` : `${number(bodies_found)} of ${plural(body_count, "body", "bodies")} found` : undefined,
		planets_mapped && `${plural(planets_mapped, "planet")} mapped`, rings_mapped && `${plural(rings_mapped, "ring")} mapped`,
		may_be_outdated && "some of the journal is missing",
	].filter(Boolean).join(" · ");
}

const things: Record<PublicChange["what"], (count: number) => string> = {
	system: count => plural(count, "system"), body_count: count => `the number of bodies of ${plural(count, "system")}`,
	body: count => plural(count, "star or planet", "stars or planets"), detail: count => `the class or scan of ${plural(count, "known body", "known bodies")}`,
};
export const thingText = ({ what, count }: Pick<PublicChange, "what" | "count">) => things[what](count);
export const reasonText: Record<NonNullable<PublicChange["reason"]>, string> = {
	no_baseline: "The catalog was not checked for this.",
	baseline_incomplete: "It was missing from a catalog that was not known to be whole.",
	late_baseline: "The first check already found it with the time of your own report.",
	route: "A plotted route added the system. That is no visit.",
	plot_or_visit: "A plotted route and your visit both came between two checks.",
	other_report: "The public report has another time than what you did there.",
	no_observation: "Nothing in your journal fits. Somebody else may have reported it.",
	journal_gap: "Nothing in your journal fits, but some of the journal is missing.",
	undated: "The journal or the public record has no time to compare.",
	unwatched: "The last check without it was too long before you were there.",
};

/** What the public catalog had at one time. */
export function catalogText(check: CatalogCheck | null): string {
	if (!check) return "not checked";
	const { catalog, is_complete } = check;
	if (!catalog) return is_complete ? "not in the catalog" : "not found, in a catalog that was not known to be whole";
	if (catalog.route_only) return "only named by plotted routes";
	const { cataloged, reported_total } = catalog;
	return reported_total === null ? `${plural(cataloged, "body", "bodies")} known, and not how many there are` : `${number(cataloged)} of ${plural(reported_total, "body", "bodies")} known`;
}
/** What the check of a plotted route found, from before the plot could change the catalog. */
export const beforePlotText = (kind: string) => ({
	not_in_catalog: "not in the catalog", route_only: "only named by plotted routes", survey_incomplete: "in the catalog, with something missing", count_matches: "in the catalog, with all bodies",
} as Record<string, string>)[kind] ?? "uncertain";

export function baselineText({ baseline: { status, checked, systems, is_whole_catalog } }: TripProgress): string {
	if (status === "not_configured") return "This server has no public catalog to compare with, so nothing can be confirmed as an addition.";
	if (status === "pending") return "The public catalog was not checked yet. What becomes public before the first check cannot be attributed.";
	const read = status === "complete" ? "The start of the trip was compared with the public catalog." : `Only ${number(checked)} of ${plural(systems, "system")} could be compared with the public catalog.`;
	return is_whole_catalog ? read : `${read} That catalog was not known to be whole, so what it lacked proves nothing.`;
}

export function journalText({ journal: { may_be_incomplete, is_behind, lost_records, is_truncated, commander_reset } }: TripProgress): string | undefined {
	if (!may_be_incomplete) return;
	const why = [
		is_behind && "the newest records are not read yet", lost_records > 0 && `${plural(lost_records, "record")} could not be read`,
		is_truncated && "the trip is longer than what is kept", commander_reset && "the commander was reset or changed in between",
	].filter(Boolean).join(", ");
	return `Some of what you did may be missing here: ${why}.`;
}

// Reads and changes the trips that the server keeps for one commander, and says what they show.
// docs/EXPEDITION-PROGRESS.md
import { keepPreviousData, useQuery, type QueryClient } from "@tanstack/react-query";
import { useEffect, useRef } from "react";
import { FeedHttpError, forCommander, number, parseExact, ReaderRefused, readJson, type Credentials, type Revision } from "../../feeds";
import { inTurnWhenBusy, urgency, whenBusy } from "../../private-reads";
import type { Vec3 } from "../camera";
import type { Route } from "./draw";
import type { Leg } from "./planner";
import { findsText, nameOf, plural } from "./words";

export const expeditionsPath = "/v1/dashboard/commander/expeditions";
/** The stops that can lie ahead of a trip, and so the most that can be added at once. */
export const mostStops = 64;
/** While a trip is active. */
export const followMs = 10_000;

/** What a leg of the trip is for. "free" is to wander. */
export type Aim = "survey" | "payday" | "first_light" | "scenic_route" | "free";
/** A waypoint is a place to go to, with nothing to do there. */
export type StopKind = Leg["kind"] | "waypoint";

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
	kind: StopKind;
	/** The index of the leg that has it. */
	leg: number;
	/** The aim changed before the commander got there. */
	is_left_out: boolean;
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
/** What a leg or the whole trip brought. Values are estimates, and null if nothing could be valued. */
export interface Found {
	systems: number; jumps: number; light_years: number; played_seconds: number;
	honked: number; bodies: number; undiscovered: number; mapped: number; unmapped: number; footfalls: number; untrodden: number; samples: number;
	credits: number | null; sample_credits: number | null; possible_bonus: number | null; unvalued: number;
	/** Null if too little was played to tell. */
	credits_per_hour: number | null;
}
export interface TripLeg extends Found { aim: Aim; /** The time to play that it was planned for. */ minutes: number | null; started_at: string | null; ended_at: string | null; stops: { all: number; done: number; left_out: number } }
export interface TripSummary { id: string; aims: Aim[]; is_active: boolean; started_at: string | null; ended_at: string | null; stops: number; first_stop: string | null; last_stop: string | null }
export interface TripProgress extends Omit<TripSummary, "stops"> {
	parts: { started_at: string | null; ended_at: string | null }[];
	progress: { stops: number; done: number; skipped: number; passed: number; remaining: number };
	baseline: { status: "complete" | "partial" | "pending" | "not_configured"; systems: number; checked: number; is_whole_catalog: boolean; first_checked_at: string | null; last_checked_at: string | null };
	jumps: number;
	on_plan: { observed: Observed; changes: PublicChange[] };
	elsewhere: { observed: Observed; changes: PublicChange[] };
	journal: { may_be_incomplete: boolean; is_behind: boolean; lost_records: number; is_truncated: boolean; commander_reset: boolean };
	stops: TripStop[];
	/** In order. The last one is the current one. */
	legs: TripLeg[];
	total: Found & { /** `may_lack_sales`: older ones are not kept, and some of those may be of this trip. */ sold: { sales: number; credits: number | null; may_lack_sales: boolean } };
	/** All that is unsold, also from before the trip. */
	unsold: { credits: number | null; uncertain_credits: number | null; systems: number; samples: number; possible_bonus: number | null; last_death_at: string | null };
	/** Where the commander was last. */
	place: { address: string; name: string | null; position_ly: readonly number[] | null } | null;
	/** The trail has more once this changes. */
	trail_through: string | null;
}
export interface ExpeditionsFeed {
	schema_version: number;
	/** The newest first. */
	expeditions: TripSummary[];
	/** The trip that was asked for, or else the active one. */
	selected: TripProgress | null;
	caveat: string;
}
/** One stay in a system, from the journal. What is none or zero is left out. */
export interface TrailStep {
	address: string; name?: string; position_ly?: readonly number[];
	/** The index of the leg. */
	leg: number;
	/** "began" is where the trip, or this leg, began. "other" is a carrier, a ship that somebody else flew, or a jump that the journal lacks. */
	by: "jump" | "other" | "began";
	arrived_at?: string;
	body_count?: number; honked?: number; bodies?: number; undiscovered?: number; mapped?: number; unmapped?: number; footfalls?: number; untrodden?: number;
	credits?: number; sample_credits?: number; possible_bonus?: number; unvalued?: number;
	samples?: { name: string; credits: number | null; was_logged: boolean | null }[];
}
/** The oldest first. The server leaves out the oldest of a very long one. */
export interface TrailFeed {
	schema_version: number; expedition: string; through: string | null; omitted: number;
	/** The place of the first step in the whole trail. It is more than `omitted` if only what is new was asked for. */
	first: number;
	steps: TrailStep[];
}

export interface NewStop { kind: StopKind; address: string | null; name: string; position_ly: [number, number, number]; note?: string }
export type TripChange =
	/** `minutes` is the time to play that the leg is planned for. */
	| { action: "start"; aim?: Aim; stops?: NewStop[]; minutes?: number }
	/** Without `keep`, the stops that are left are left out. */
	| { action: "change_aim"; expedition: string; aim: Aim; stops?: NewStop[]; keep?: boolean; minutes?: number }
	/** With `next`, before the first one that is left. */
	| { action: "add_stops"; expedition: string; stops: NewStop[]; next?: boolean }
	| { action: "finish" | "resume" | "delete"; expedition: string }
	| { action: "skip"; expedition: string; stop: number; name: string; skipped: boolean };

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

/** Puts what is new at the end of a trail. Undefined if the two don't fit together. */
export function joinTrail(known: TrailFeed, news: TrailFeed): TrailFeed | undefined {
	const kept = news.first - known.first;
	if (news.first === news.omitted) return news;
	if (known.expedition !== news.expedition || kept < 0 || kept > known.steps.length || news.omitted < known.first) return;
	return { ...news, first: news.omitted, steps: [...known.steps.slice(news.omitted - known.first, kept), ...news.steps] };
}

/** Reads where a trip went, again whenever the journal has more of it, or its legs changed. */
export function useTrail({ token, commander, revision }: Credentials, trip?: TripProgress) {
	const id = trip?.id;
	// A leg begins a new stay where the commander is, and a part ends the trail or goes on with it.
	const shape = trip && JSON.stringify([trip.legs.map(({ aim, started_at }) => [aim, started_at]), trip.parts]);
	const last = useRef<{ trail: TrailFeed; shape?: string }>(undefined);
	const query = useQuery({
		queryKey: ["expedition-trail", revision, id, trip?.trail_through, shape], enabled: id !== undefined,
		queryFn: async ({ signal }) => {
			const read = (after?: string) => inTurnWhenBusy(signal, signal => readJson<TrailFeed>(
				forCommander(`${expeditionsPath}/trail?expedition=${encodeURIComponent(id!)}${after ? `&after=${after}` : ""}`, commander), signal, token), urgency.more);
			// It can be long, so only what is new comes over the line.
			const known = last.current?.shape === shape && last.current?.trail.expedition === id ? last.current?.trail : undefined;
			const trail = known?.through ? joinTrail(known, await read(known.through)) ?? await read() : await read();
			last.current = { trail, shape };
			return trail;
		},
		// The longer one replaces it in place. Each has all the steps, so an older one is of no use.
		placeholderData: keepPreviousData, gcTime: 0, ...whenBusy, refetchOnWindowFocus: false,
	});
	// If the newest part can't be read, the rest is still true.
	const trail = query.data ?? last.current?.trail;
	// The trail of another trip must not show, not even for a moment. Whoever may not read the trip loses it, and its trail with it.
	return { trail: trail?.expedition === id ? trail : undefined, error: query.error, refetch: query.refetch };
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
	expedition_changed: "The stops have changed meanwhile. Look at them, then try again.",
	expedition_full: `An expedition can have ${mostStops} stops ahead. Skip some that are left, or change the aim without keeping them, then add these.`,
	expedition_aim_changed_too_often: "The aim of this expedition was changed too often. Finish it and start a new one.",
	expedition_not_found: "This expedition is no longer there.",
	invalid_expedition_change: "The server did not understand the change. This page and the server may be of different versions. Reload the page, then try again.",
	expeditions_unavailable: "The file with your expeditions could not be read or written, and nothing was changed.",
};

const unknown = "The server did not answer in time, so nobody knows whether this was saved until the expedition is read again. If your change is missing then, make it again. It is never made twice.";
/** The IDs of changes that may have been made. The same change goes out with the same ID, so that the server makes it once. */
const unsure = new Map<string, string>();
// `crypto.randomUUID` is only there on a secure page, and a server at home may have none.
const newId = () => [...crypto.getRandomValues(new Uint8Array(16))].map(byte => byte.toString(16).padStart(2, "0")).join("");

export async function changeTrip(change: TripChange, { token, commander, onRefused }: Credentials): Promise<ExpeditionsFeed> {
	const same = JSON.stringify([commander, change]), id = unsure.get(same) ?? newId();
	unsure.set(same, id);
	let response: Response, body: string;
	try {
		response = await fetch(forCommander(expeditionsPath, commander), {
			method: "POST", mode: "same-origin", referrerPolicy: "same-origin", credentials: "same-origin", redirect: "error", cache: "no-store",
			headers: { "content-type": "application/json", ...token && { authorization: `Bearer ${token}` } },
			body: JSON.stringify({ ...change, request_id: id }), signal: AbortSignal.timeout(10_000),
		});
		body = await response.text();
	} catch {
		throw new TripChangeError(unknown);
	}
	if (response.ok) {
		// Whoever sees the answer and presses again means one more.
		unsure.clear();
		try { return parseExact<ExpeditionsFeed>(body); } catch { throw new TripChangeError(unknown); }
	}
	let code: unknown;
	try { code = JSON.parse(body)?.error; } catch { /* A proxy answers without a code. */ }
	const known = typeof code === "string" ? refusals[code] : undefined;
	if (!known && (response.status === 401 || response.status === 403)) onRefused?.();
	// Behind this answer, the server may still be at work.
	const mayBeMade = code === "store_read_timeout" || response.status >= 500 && response.status !== 503;
	throw new TripChangeError(known ?? (response.status === 404 ? "This server keeps no expeditions." : mayBeMade ? unknown : "The change was not accepted. Try again."));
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
	if (stop.is_left_out) return "left out";
	if (stop.is_skipped) return "skipped";
	return { untracked: "not tracked", planned: "not visited", plotted: "plotted only", visited: "visited", honked: "honked", surveyed: "done" }[stop.status];
}

/** What each stop is called: a number for a target, as in the plan. Each leg counts from one. */
export function titlesOf(stops: readonly TripStop[]) {
	const counted = new Map<number, number>();
	return stops.map(({ kind, leg }) => {
		if (kind !== "lead") return { fuel: "Fuel", return: "Return", waypoint: "Waypoint" }[kind];
		counted.set(leg, (counted.get(leg) ?? 0) + 1);
		return `Stop ${counted.get(leg)}`;
	});
}

const isLeft = (stop: TripStop) => !stop.is_done && !stop.is_skipped && !stop.is_left_out && stop.status !== "untracked";
/** The stops that are still to be made, the next one first. Those that the commander went past come last. */
export function stopsLeft(trip: Pick<TripProgress, "stops" | "legs">): TripStop[] {
	const left = trip.stops.filter(stop => stop.leg === trip.legs.length - 1 && isLeft(stop));
	return [...left.filter(stop => !stop.is_passed), ...left.filter(stop => stop.is_passed)];
}

/** Where a system is, unless the journal doesn't say so. */
export const pointOf = (position?: readonly number[] | null): Vec3 | undefined => position ? { x: position[0], y: position[1], z: position[2] } : undefined;

/** Broken lines lead from where the commander is to the stops that are left, in their order. Where they really went is the trail. */
export function routeOf(trip: TripProgress): Route {
	const { stops, legs, place, is_active } = trip, titles = titlesOf(stops);
	const left = is_active ? stopsLeft(trip).map(placeOf) : [], start = pointOf(place?.position_ly) ?? left.shift();
	return {
		start, legs: left.map(position => ({ to: { position }, unverified: true })),
		marks: stops.flatMap((stop, i) => stop.leg === legs.length - 1 ? { position: placeOf(stop), label: `${titles[i]} · ${stopWord(stop)}`, address: stop.address ?? undefined } : []),
	};
}

export const progressText = ({ progress: { stops, done, skipped, remaining } }: TripProgress) => stops
	? `${number(done)} of ${plural(stops, "stop")} done · ${number(remaining)} left${skipped ? ` · ${number(skipped)} skipped` : ""}` : "No stops planned";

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
	system: count => plural(count, "system"), body_count: count => `body count for ${plural(count, "system")}`,
	body: count => plural(count, "star or planet", "stars or planets"), detail: count => `the class or scan of ${plural(count, "known body", "known bodies")}`,
};
export const thingText = ({ what, count }: Pick<PublicChange, "what" | "count">) => things[what](count);
export const reasonText: Record<NonNullable<PublicChange["reason"]>, string> = {
	no_baseline: "The catalog was not checked for this.",
	baseline_incomplete: "The catalog may have been incomplete at the first check.",
	late_baseline: "The first check already found it with the time of your own report.",
	route: "A plotted route added the system. That is no visit.",
	plot_or_visit: "A plotted route and your visit both came between two checks.",
	other_report: "The public report doesn’t match the time or count in your journal.",
	no_observation: "Nothing in your journal fits. Somebody else may have reported it.",
	journal_gap: "Nothing in your journal fits, but some of the journal is missing.",
	undated: "The journal or the public record has no time to compare.",
	unwatched: "The last check without it was too long before you were there.",
};

/** What the public catalog had at one time. */
export function catalogText(check: CatalogCheck | null): string {
	if (!check) return "not checked";
	const { catalog, is_complete } = check;
	if (!catalog) return is_complete ? "not in the catalog" : "not found, catalog may be incomplete";
	if (catalog.route_only) return "only named by plotted routes";
	const { cataloged, reported_total } = catalog;
	return reported_total === null ? `${plural(cataloged, "body", "bodies")} known, total unknown` : `${number(cataloged)} of ${plural(reported_total, "body", "bodies")} known`;
}
/** What the check of a plotted route found, from before the plot could change the catalog. */
export const beforePlotText = (kind: string) => ({
	not_in_catalog: "not in the catalog", route_only: "only named by plotted routes", survey_incomplete: "in the catalog, with something missing", count_matches: "in the catalog, with all bodies",
} as Record<string, string>)[kind] ?? "uncertain";

export function baselineText({ baseline: { status, checked, systems, is_whole_catalog } }: TripProgress): string {
	if (status === "not_configured") return "This server has no public catalog to compare with, so nothing can be confirmed as an addition.";
	if (status === "pending") return "The public catalog was not checked yet. What becomes public before the first check cannot be attributed.";
	const read = status === "complete" ? "All planned systems were checked against the public catalog." : `Only ${number(checked)} of ${plural(systems, "system")} could be compared with the public catalog.`;
	return is_whole_catalog ? read : `${read} The catalog may be incomplete, so missing records are inconclusive.`;
}

export function journalText({ journal: { may_be_incomplete, is_behind, lost_records, is_truncated, commander_reset } }: TripProgress): string | undefined {
	if (!may_be_incomplete) return;
	const why = [
		is_behind && "the newest records are not read yet", lost_records > 0 && `${plural(lost_records, "record")} could not be read`,
		is_truncated && "the trip is longer than what is kept", commander_reset && "the commander was reset or changed in between",
	].filter(Boolean).join(", ");
	return `Some of what you did may be missing here: ${why}.`;
}

// What the pages about a system and a station read. In these answers null is what nobody reported.
import { useQuery } from "@tanstack/react-query";
import { useContext, useEffect, useMemo } from "react";
import { sessionContext } from "../access";
import { commanderLocation, type CommanderContext, type CommanderLocation } from "../explorer/commander";
import { FeedHttpError, forCommander, ReaderRefused, readJson, type Credentials } from "../feeds";
import { inTurn, urgency, whenBusy } from "../private-reads";
import { failures, runSearch, SearchFailure } from "../search-api";

type Text = string | null;
type Amount = number | null;

export interface Faction {
	name: string; allegiance?: Text; government?: Text; influence_percent?: Amount;
	state?: Text; active_states?: string[] | null; pending_states?: string[] | null; recovering_states?: string[] | null;
}
interface Side { faction: string; stake?: Text; days_won?: Amount }
export interface Conflict { kind?: Text; status?: Text; first: Side; second: Side }
export interface Ring { ordinal: number; name?: Text; class?: Text; mass_mt?: Amount; inner_radius_km?: Amount; outer_radius_km?: Amount;
	/** When somebody reported its hotspots. */ signals_at?: Text }
export interface Signal { name: string; count?: Amount; ring?: Amount }
/** A star, planet or moon. Barycenters are in the list too, because other bodies orbit them. */
export interface Body {
	body_id: number; parent_id?: Amount; name?: Text; kind?: Text; class?: Text; luminosity?: Text; landable?: boolean | null; arrival_ls?: Amount;
	gravity_g?: Amount; temperature_k?: Amount; radius_km?: Amount; atmosphere?: Text; pressure_atm?: Amount; gas_helium_pct?: Amount; rotation_days?: Amount; tidally_locked?: boolean | null; volcanism?: Text; terraforming?: Text; reserve?: Text; value_cr?: Amount;
	materials_percent?: Record<string, number> | null; rings?: Ring[] | null; signals?: Signal[] | null;
	claims?: { discovered?: boolean | null; mapped?: boolean | null; footfall?: boolean | null; observed_at?: Text } | null; scanned_at?: Text;
}
export type Pad = "small" | "medium" | "large";
export interface Station {
	id: string; name?: Text; type?: Text; arrival_ls?: Amount; body_id?: Amount; latitude_deg?: Amount; longitude_deg?: Amount; faction?: Text; allegiance?: Text; government?: Text; economy?: Text; economies?: string[] | null;
	state?: Text; docking_access?: Text; pads?: Partial<Record<Pad, Amount>> | null; largest_pad?: Pad | null; services?: string[] | null;
	updated_at?: Text; docked_at?: Text; market_at?: Text; modules_at?: Text; ships_at?: Text;
}
export interface Place { address: string; name: string; position_ly: [x: number, y: number, z: number] }
/** A system with everything that was reported about it. */
export interface SystemRecord extends Place {
	/** When somebody there last reported anything. Null if it is known only from plotted routes. */
	updated_at: Text;
	population?: Amount; allegiance?: Text; government?: Text; economy?: Text; second_economy?: Text; security?: Text; controlling_faction?: Text;
	power?: Text; powers?: string[] | null; power_state?: Text; star_class?: Text;
	/** How many stars, planets and moons the game counts. */
	body_count?: Amount;
	/** How many stations there are. The list ends after the first 1,000. */
	known_stations?: Amount;
	factions?: Faction[] | null; factions_at?: Text; conflicts?: Conflict[] | null; stations?: Station[] | null; bodies?: Body[] | null;
}

export interface Offer { commodity: string; category?: Text; rare?: boolean | null; buy_price?: Amount; sell_price?: Amount; supply?: Amount; demand?: Amount }
export interface Module { name: string; class?: Amount; rating?: Text; ship?: Text; category?: Text }
export interface StationRecord extends Station {
	system?: Pick<Place, "address" | "name"> | null; market?: Offer[] | null; prohibited?: string[] | null; modules?: (Module | string)[] | null; ships?: string[] | null;
}

export interface Change { at: string; influence_percent: number }
export interface History { factions_at?: Text; influence_since?: Text; influence?: { faction: string; changes: Change[] }[] | null }

interface Evidence { observed_at?: Text }
interface Progress { construction_progress?: Amount; construction_complete?: boolean | null; construction_failed?: boolean | null; total_remaining?: Amount }
export interface Site extends Progress {
	market_id: string; identity?: { station_name?: Text; system_name?: Text; system_address?: Text } | null;
	latest_observation?: Evidence | null; latest_contribution?: Evidence | null; newer_invalid_report?: Evidence | null; awaiting_report_after_contribution?: boolean;
}
export interface Requirement { name: string; display_name: string; required: number; provided: number; remaining: number; payment?: Amount }
export interface Depot { status: string; transport_gap?: boolean; site?: Site; snapshot?: Progress & { evidence?: Evidence | null; resources?: Requirement[] } }
export interface DepotHistory { observations?: (Progress & { evidence?: Evidence | null })[]; has_more?: boolean }

const addressPattern = /^\d{1,20}$/;
/** A system address or station ID from the page's address, or undefined if it cannot be one. */
export const validId = (id?: string | null) => id && addressPattern.test(id) && BigInt(id) <= 18446744073709551615n ? BigInt(id).toString() : undefined;

/** Why something could not be loaded, in a sentence. */
export function explain(error: unknown): string {
	if (error instanceof SearchFailure && error.reason === "unprepared") return failures.unprepared.title;
	if (error instanceof SearchFailure && error.reason === "timeout") return "The server took too long.";
	if (error instanceof SearchFailure && error.reason === "busy" || error instanceof FeedHttpError && [429, 503, 504].includes(error.status)) return "The server is busy.";
	if (error instanceof SearchFailure && ["unauthorized", "refused"].includes(error.reason) || error instanceof ReaderRefused) return "You are signed out, or may not see this.";
	return "The server did not answer.";
}

/** Reads once and keeps what it has when a later read fails. */
export function usePlaceQuery<T>(key: readonly unknown[], read: ((signal: AbortSignal, credentials: Credentials) => Promise<T>) | undefined, options?: { /** How many parts of `key` have to stay the same to show the previous answer until the next one arrives. */ keep?: number; every?: number }) {
	const credentials = useContext(sessionContext);
	const queryKey = ["place", credentials.revision, ...key];
	const same = JSON.stringify(queryKey.slice(0, 2 + (options?.keep ?? 0)));
	const query = useQuery({
		queryKey, enabled: read !== undefined, ...whenBusy,
		queryFn: ({ signal }) => read!(signal, credentials),
		placeholderData: options?.keep ? (previous, before) => JSON.stringify(before?.queryKey.slice(0, 2 + options.keep!)) === same ? previous : undefined : undefined,
		refetchInterval: options?.every,
	});
	const refused = query.error instanceof ReaderRefused || query.error instanceof SearchFailure && query.error.reason === "unauthorized";
	const { onRefused } = credentials;
	useEffect(() => { if (refused) onRefused?.(); }, [refused, onRefused]);
	return query;
}

/** How influence changed in the last `days`, and the value before that. */
export const useHistory = (address?: string, days = 30) => usePlaceQuery(["history", address, days], address === undefined ? undefined : async (signal, credentials) =>
	(await runSearch({ path: "/v1/dashboard/search/galaxy/history", body: { system: address, days } }, signal, credentials) as { history: History | null }).history, { keep: 2 });

/** A station with its market, modules and ships. Null if nobody reported it. */
export const useStation = (id?: string) => usePlaceQuery(["station", id], id === undefined ? undefined : async (signal, credentials) =>
	(await runSearch({ path: "/v1/dashboard/search/galaxy/read-station", body: { id, market: true, outfitting: true } }, signal, credentials) as { station: StationRecord | null }).station);

const construction = "/v1/dashboard/commander/construction";
/** What the commander's own journal says about a construction site. Null if it says nothing. */
async function readConstruction<T>(query: string, signal: AbortSignal, { token, commander, isWithoutCommander }: Credentials, urgent?: number): Promise<T | null> {
	try {
		return await inTurn(signal, signal => readJson<T>(forCommander(`${construction}?${query}`, commander), signal, token), urgent);
	} catch (error) {
		// An older API has no such answer, and one without commanders has nobody to ask.
		if (error instanceof FeedHttpError && (error.status === 404 || isWithoutCommander && error.code === "commander_required")) return null;
		throw error;
	}
}
const minute = 60_000;
export const useDepot = (id?: string) => usePlaceQuery(["depot", id], id === undefined ? undefined : (signal, credentials) => readConstruction<Depot>(`market_id=${id}`, signal, credentials), { every: minute });
export const useDepotHistory = (id?: string) => usePlaceQuery(["depot-history", id], id === undefined ? undefined : (signal, credentials) =>
	readConstruction<DepotHistory>(`market_id=${id}&view=history&changes_only=true&limit=100`, signal, credentials, urgency.more), { every: minute });
/** Several depots at once, by station ID. */
export const useDepots = (ids: readonly string[]) => usePlaceQuery(["depots-of", ids.join()], !ids.length ? undefined : async (signal, credentials) =>
	new Map(await Promise.all(ids.map(async id => [id, await readConstruction<Depot>(`market_id=${id}`, signal, credentials)] as const))), { every: minute, keep: 1 });
/** Every construction site that the commander has docked at, for a part of the page that shows them. */
export const useSites = (shown: boolean) => usePlaceQuery(["depots"], !shown ? undefined : async (signal, credentials) => (await readConstruction<{ sites: Site[] }>("view=sites", signal, credentials))?.sites ?? [], { every: minute });

/** Where the commander was last confirmed. Undefined if nobody knows, which is no reason to say anything. */
export function useCommanderPlace(): CommanderLocation | undefined {
	const { data } = usePlaceQuery(["position"], (signal, { token, commander }) => inTurn(signal, signal =>
		readJson<CommanderContext>(forCommander("/v1/dashboard/commander/context", commander), signal, token, new Set(["system_address"]))), { every: minute });
	return useMemo(() => commanderLocation(data), [data]);
}
export const distance = ({ x, y, z }: CommanderLocation["position"], place: Readonly<Place["position_ly"]>) => Math.hypot(x - place[0], y - place[1], z - place[2]);

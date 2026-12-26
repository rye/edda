/** The private reads as the pages use them: cached for all sections, polled, and renewed when the game writes something new. */
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useContext, useEffect } from "react";
import { sessionContext } from "../access";
import { commanderPaths, type CommanderReads } from "../commander-api";
import { journalContext } from "../events";
import { commanderRefetchMs } from "../explorer/commander";
import { FeedHttpError, forCommander, ReaderRefused, readJson, type Credentials } from "../feeds";

export type ReadName = keyof CommanderReads;

/** Identifiers, which stay text because they can be larger than a safe integer. */
const identifiers = new Set(["system_address", "body_id", "sequence", "source_sequence", "evidence_change_sequence", "received_through",
	"processed_through", "ship_id", "market_id", "mission_id", "cgid"]);

/** What makes a row of a paged list itself, because a list can change between two of its pages. */
const rowKeys: Partial<Record<ReadName, string>> = {
	ships: "ship_id", fittedModules: "slot", storedModules: "storage_slot", openMissions: "mission_id", endedMissions: "mission_id", factions: "faction",
};
type Paged = { page?: { next_offset: number | string | null; rows: Record<string, unknown>[] } };

/** Reads a list to its end, as one page. */
async function readAll<Name extends ReadName>(name: Name, extra: string, signal: AbortSignal, { token, commander }: Credentials) {
	const read = (offset?: number | string) => readJson<CommanderReads[Name]>(
		forCommander(`${commanderPaths[name]}${extra}${offset === undefined ? "" : `&offset=${offset}`}`, commander), signal, token, identifiers);
	const first = await read();
	const { page } = first as Paged;
	// The latest page of game starts is long enough for a chart.
	if (page?.next_offset == null || name === "wealth") return first;
	const rows = [...page.rows];
	for (let next: number | string | null = page.next_offset; next !== null;) {
		const more: NonNullable<Paged["page"]> = ((await read(next)) as Paged).page!;
		rows.push(...more.rows);
		// A server that repeats itself must not keep the page busy forever.
		next = more.next_offset !== null && Number(more.next_offset) > Number(next) ? more.next_offset : null;
	}
	const key = rowKeys[name];
	const unique = key ? [...new Map(rows.map((row, index) => [row[key] ?? `row ${index}`, row])).values()] : rows;
	return { ...first, page: { ...page, next_offset: null, rows: unique } };
}

export interface Read<Data> {
	data?: Data;
	/** The last attempt failed. `data` then has what an earlier one returned. */
	error: Error | null;
	/** When `data` arrived, in milliseconds. */
	at?: number;
	retry: () => void;
}

/** One private read. `extra` goes on its address, as `&ship_id=7`. */
export function useRead<Name extends ReadName>(name: Name, extra = "", enabled = true): Read<CommanderReads[Name]> {
	const session = useContext(sessionContext);
	const { revision, commander, onRefused } = session;
	const query = useQuery({
		queryKey: ["commander", revision, commander, name, extra], enabled,
		queryFn: ({ signal }) => readAll(name, extra, signal, session),
		// Going back to a section shows what it had, and asks again only after a while.
		staleTime: 20_000, gcTime: 10 * 60_000, retry: false,
		refetchInterval: ({ state }) => commanderRefetchMs(state.error),
		refetchOnWindowFocus: ({ state }) => !(state.error instanceof ReaderRefused),
		refetchOnReconnect: ({ state }) => !(state.error instanceof ReaderRefused),
	});
	const refused = query.error instanceof ReaderRefused;
	useEffect(() => { if (refused) onRefused?.(); }, [refused, onRefused]);
	return { data: query.data, error: query.error, at: query.dataUpdatedAt || undefined, retry: () => void query.refetch() };
}

/** The game writes these often, and no read has anything from them. */
const ignored = new Set(["Music", "ReceiveText", "SendText", "FSSSignalDiscovered", "Friends", "Shutdown", "Fileheader", "Commander", "ReservoirReplenished",
	"Status", "NavRoute", "Screenshot", "HeatWarning", "FighterRebuilt", "WingAdd", "WingInvite", "WingJoin", "WingLeave", "NpcCrewPaidWage", "CrewMemberRoleChange"]);

/** Renews the reads on screen a second after the journal grows, and the others when a section opens them again. */
export function useJournalRefresh() {
	const subscribe = useContext(journalContext);
	const client = useQueryClient();
	useEffect(() => {
		let timer: ReturnType<typeof setTimeout> | undefined;
		const filter = { queryKey: ["commander"] };
		const refresh = () => {
			timer = undefined;
			// A read that is under way may have missed the event.
			if (client.isFetching(filter)) timer = setTimeout(refresh, 1000);
			// A hidden page asks when someone looks at it again.
			else void client.invalidateQueries({ ...filter, refetchType: document.hidden ? "none" : "active" });
		};
		const stop = subscribe(message => {
			if (message.type === "ready" || message.type === "event" && ignored.has(message.event.kind)) return;
			timer ??= setTimeout(refresh, 1000);
		});
		return () => { stop(); clearTimeout(timer); };
	}, [subscribe, client]);
}

/** Why there is nothing, in one sentence. */
export function failure(error: Error, what: string) {
	if (error instanceof FeedHttpError && error.status === 404) return `This server is too old to know ${what}.`;
	if (error instanceof FeedHttpError && error.code?.startsWith("journal_index_")) return `Eddington is still reading your journal. ${what[0].toUpperCase()}${what.slice(1)} will appear here by itself.`;
	return `${what[0].toUpperCase()}${what.slice(1)} could not be loaded. The next try is in a few seconds.`;
}
export const isWaiting = (error: Error | null) => error instanceof FeedHttpError && Boolean(error.code?.startsWith("journal_index_"));
export const isMissing = (error: Error | null) => error instanceof FeedHttpError && error.status === 404;

/** The private reads as the pages use them: cached for all sections, polled, and renewed when the game writes something that changes them. */
import { useQuery, useQueryClient, type Query } from "@tanstack/react-query";
import { useContext, useEffect, useState } from "react";
import { sessionContext } from "../access";
import { commanderPaths, type CommanderReads } from "../commander-api";
import { journalContext } from "../events";
import { commanderRefetchMs } from "../explorer/commander";
import { FeedHttpError, forCommander, ReaderRefused, readJson, type Credentials } from "../feeds";
import { inTurnWhenBusy, urgency } from "../private-reads";
import { changedBy } from "./changes";

export type ReadName = keyof CommanderReads;

/** Identifiers, which stay text because they can be larger than a safe integer. */
const identifiers = new Set(["system_address", "body_id", "sequence", "source_sequence", "evidence_change_sequence", "received_through",
	"processed_through", "ship_id", "market_id", "mission_id", "cgid"]);

/** Lists that can be very long, or whose first page is enough. `useList` reads on when someone asks for it. */
type LongList = "factions" | "endedMissions";
const firstPageOnly: ReadonlySet<ReadName> = new Set(["wealth", "factions", "endedMissions", "routeCheck"]);

/** What makes a row of a paged list itself, because a list can change between two of its pages. */
const rowKeys: Partial<Record<ReadName, string>> = {
	ships: "ship_id", fittedModules: "slot", storedModules: "storage_slot", openMissions: "mission_id", endedMissions: "mission_id", factions: "faction",
};
type Paged = { page?: { total: number | string; next_offset: number | string | null; rows: Record<string, unknown>[] } };

const readPage = <Name extends ReadName>(name: Name, extra: string, signal: AbortSignal, { token, commander }: Credentials, urgent: number, offset?: number | string) =>
	inTurnWhenBusy(signal, signal => readJson<CommanderReads[Name]>(forCommander(`${commanderPaths[name]}${extra}${offset === undefined ? "" : `&offset=${offset}`}`, commander), signal, token, identifiers), urgent);

/** Reads a list to its end, as one page. */
async function readAll<Name extends ReadName>(name: Name, extra: string, signal: AbortSignal, session: Credentials, urgent: number) {
	const first = await readPage(name, extra, signal, session, urgent);
	const { page } = first as Paged;
	if (page?.next_offset == null || firstPageOnly.has(name)) return first;
	const rows = [...page.rows];
	for (let next: number | string | null = page.next_offset; next !== null;) {
		const more: NonNullable<Paged["page"]> = ((await readPage(name, extra, signal, session, Math.max(urgent, urgency.more), next)) as Paged).page!;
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

/**
 * One private read. `extra` goes on its address, as `&ship_id=7`. With `quiet`, a refusal only leaves this read without
 * an answer: something beside the page asked, and the page is not to give way to the sign-in for it.
 */
export function useRead<Name extends ReadName>(name: Name, extra = "", enabled = true, quiet = false): Read<CommanderReads[Name]> {
	const session = useContext(sessionContext);
	const { revision, commander, onRefused } = session;
	const query = useQuery({
		queryKey: ["commander", revision, commander, name, extra], enabled,
		queryFn: ({ signal, client, queryKey }) => readAll(name, extra, signal, session, client.getQueryData(queryKey) === undefined ? urgency.missing : urgency.refresh),
		// Going back to a section shows what it had, and asks again only after a while.
		staleTime: 20_000, gcTime: 10 * 60_000, retry: false,
		refetchInterval: ({ state }) => commanderRefetchMs(state.error),
		refetchOnWindowFocus: ({ state }) => !(state.error instanceof ReaderRefused),
		refetchOnReconnect: ({ state }) => !(state.error instanceof ReaderRefused),
	});
	const refused = query.error instanceof ReaderRefused;
	useEffect(() => { if (refused && !quiet) onRefused?.(); }, [refused, quiet, onRefused]);
	return { data: query.data, error: query.error, at: query.dataUpdatedAt || undefined, retry: () => void query.refetch() };
}

interface Held<Row> { page?: unknown; rows: readonly Row[]; /** Where the rows that are not here begin. Null if all are. */ next: number | null }

/**
 * A new first page in front of the rows from before. The latest change comes first in these lists, so a row only ever
 * moves to the front. If nothing on the page was here before, rows between them can be missing, and it starts over.
 */
export function withFirstPage<Row extends object>(held: Held<Row>, page: NonNullable<Paged["page"]>, key: keyof Row): Held<Row> {
	const first = page.rows as unknown as Row[], names = new Set(first.map(row => row[key]));
	const older = held.rows.filter(row => !names.has(row[key])), rows = [...first, ...older], total = Number(page.total);
	if (page.next_offset === null || older.length === held.rows.length || rows.length > total) return { page, rows: first, next: page.next_offset === null ? null : Number(page.next_offset) };
	return { page, rows, next: rows.length < total ? rows.length : null };
}

/** A long list: its first page, which stays new, and on request all the others behind it. */
export function useList<Name extends LongList>(name: Name) {
	type Row = CommanderReads[Name]["page"]["rows"][number];
	const { token, commander, revision } = useContext(sessionContext), key = rowKeys[name] as keyof Row;
	const read = useRead(name), page = read.data?.page as NonNullable<Paged["page"]> | undefined;
	const [stored, hold] = useState<Held<Row>>({ rows: [], next: null });
	const [all, setAll] = useState(false), [failed, setFailed] = useState(false);
	const held = page && stored.page !== page ? withFirstPage(stored, page, key) : stored;
	if (held !== stored) hold(held);
	const { next } = held;
	useEffect(() => {
		if (!all || failed || next === null) return;
		const controller = new AbortController(), { signal } = controller;
		readPage(name, "", signal, { token, commander, revision }, urgency.more, next).then(answer => {
			if (signal.aborted) return;
			const more = (answer as unknown as Paged).page!, after = Number(more.next_offset);
			hold(held => {
				const names = new Set(held.rows.map(row => row[key]));
				return { ...held, rows: [...held.rows, ...(more.rows as unknown as Row[]).filter(row => !names.has(row[key]))], next: more.next_offset !== null && after > next ? after : null };
			});
		}, () => { if (!signal.aborted) setFailed(true); });
		return () => controller.abort();
	}, [all, failed, next, name, key, token, commander, revision]);
	return { read, rows: held.rows, total: Number(page?.total ?? 0), complete: next === null, loading: all && !failed && next !== null, failed, readAll: () => { setAll(true); setFailed(false); } };
}

export const refreshLimits = {
	/** How long a read keeps its answer, whatever the game writes. */
	freshMs: 12_000,
	/** The server needs a moment for an event, and events come in groups. */
	settleMs: 1000,
};

/** Renews the reads that an event can change: those on screen now or as soon as they are old enough, the others when a section opens them. */
export function useJournalRefresh() {
	const subscribe = useContext(journalContext);
	const client = useQueryClient();
	useEffect(() => {
		const timers = new Map<ReadName, ReturnType<typeof setTimeout>>();
		const filter = (name: ReadName) => ({ predicate: ({ queryKey }: Query) => queryKey[0] === "commander" && queryKey[3] === name });
		/** How long the answer that is here still counts as new. */
		const rest = (name: ReadName) => Math.max(0, ...client.getQueryCache().findAll(filter(name)).map(({ state }) => Math.max(state.dataUpdatedAt, state.errorUpdatedAt))) + refreshLimits.freshMs - Date.now();
		const plan = (name: ReadName) => {
			if (timers.has(name)) return;
			timers.set(name, setTimeout(() => {
				timers.delete(name);
				// A read that is under way may have missed the event, so there is one more after it, and not at once.
				if (client.isFetching(filter(name)) || rest(name) > 0) plan(name);
				// A hidden page asks when someone looks at it again.
				else void client.invalidateQueries({ ...filter(name), refetchType: document.hidden ? "none" : "active" });
			}, Math.max(refreshLimits.settleMs, rest(name))));
		};
		const stop = subscribe(message => { if (message.type === "event") changedBy(message.event.kind).forEach(plan); });
		return () => { stop(); timers.forEach(clearTimeout); };
	}, [subscribe, client]);
}

export const isMissing = (error: Error | null) => error instanceof FeedHttpError && error.status === 404;

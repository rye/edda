// Whom the commander supports or opposes, for all parts of the page.
import { useMutation, useMutationState, useQuery, useQueryClient } from "@tanstack/react-query";
import { createContext, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { sessionContext } from "../access";
import { Said, type Saying } from "../bookmarks/said";
import { FeedHttpError, ReaderRefused } from "../feeds";
import { isBusy, whenBusy } from "../private-reads";
import { browserKey, changed, find, nameOf, readStances, save, type Change, type Kind, type List, type Named, type Side, type Stance } from "./api";

export interface Stances {
	/** Those with a side. */
	list: readonly Stance[];
	/** The side of one, also if it is that the commander wants to hear no more of it. */
	of: (one: Named) => Side | undefined;
	/** The names of those with this side. Of one kind, or of all. */
	names: (side: Side, kind?: Kind) => string[];
	/** Takes a side, or none. */
	set: (one: Named, side: Side) => void;
	/** Takes one off the list, and offers to undo that. */
	remove: (one: Named) => void;
}
interface Reading { stances?: Stances; failed: boolean; retry: () => void; want: () => void }
/** Whoever has no list gets no buttons either. */
const context = createContext<Reading>({ failed: false, retry: () => {}, want: () => {} });
export function useStanceReading() {
	const reading = useContext(context), { want } = reading;
	useEffect(want, [want]);
	return reading;
}
/** Undefined while they load, and for those who can't have any. */
export const useStances = () => useStanceReading().stances;

const key = "stances";

function why(error: unknown) {
	if (error instanceof ReaderRefused) return "You are signed out.";
	if (error instanceof FeedHttpError) {
		if (error.code === "too_many_stances") return "Your list is full. Take somebody off it first.";
		if (error.code === "changed_elsewhere") return "It was changed elsewhere meanwhile, and now shows that.";
		if (error.code === "other_account") return "Somebody else has signed in with this browser.";
		if (isBusy(error)) return "The server is busy. Try again in a few seconds.";
	}
	return "The server did not answer. Try again in a minute.";
}

export function StancesProvider({ children }: { children: ReactNode }) {
	const client = useQueryClient();
	const { token, account, commander, isWithoutCommander, revision, onRefused } = useContext(sessionContext);
	const [said, say] = useState<Saying>();
	const [wanted, setWanted] = useState(false);
	const queryKey = [key, revision], mutationKey = [key, account, commander];
	// The page follows whoever signed in with another tab.
	const isElse = () => void client.invalidateQueries({ queryKey: ["account"] });
	const query = useQuery({
		queryKey, enabled: wanted && !isWithoutCommander, ...whenBusy, staleTime: 60_000, networkMode: "always",
		queryFn: async ({ signal }) => {
			const list = await readStances(signal, token, commander);
			if (list?.kept !== "account" || !account || list.account === account) return list;
			isElse();
			throw new FeedHttpError(409, "other_account");
		},
	});
	const list = query.data;
	// They reach the server one after the other and in order.
	const { mutate } = useMutation({
		mutationKey, scope: { id: key }, networkMode: "always", ...whenBusy,
		mutationFn: ({ change, list }: { change: Change; list: List }) => save(list, change),
		onSuccess: async stances => {
			// A list that is on its way may be from before this.
			const isReading = client.isFetching({ queryKey }) > 0;
			await client.cancelQueries({ queryKey });
			client.setQueryData<List | null>(queryKey, list => list && { ...list, stances });
			if (isReading) void client.invalidateQueries({ queryKey });
		},
		onError: (error, { change }) => {
			say({ text: `Your choice about ${nameOf(change)} was not saved. ${why(error)}`, failed: true });
			if (error instanceof ReaderRefused) onRefused?.();
			else if (error instanceof FeedHttpError && error.code === "other_account") isElse();
			else void client.invalidateQueries({ queryKey });
		},
	});
	// The page shows each press at once. One that fails is no longer in this list, and so is taken back.
	const waiting = useMutationState({ filters: { mutationKey, status: "pending" }, select: ({ state }) => (state.variables as { change: Change }).change });
	const refused = query.error instanceof ReaderRefused;
	useEffect(() => { if (refused) onRefused?.(); }, [refused, onRefused]);
	const inBrowser = list?.kept === "browser" ? browserKey(list.commander) : undefined;
	useEffect(() => {
		if (!inBrowser) return;
		const changed = ({ key: name }: StorageEvent) => { if (name === inBrowser || name === null) void client.invalidateQueries({ queryKey: [key] }); };
		window.addEventListener("storage", changed);
		return () => window.removeEventListener("storage", changed);
	}, [inBrowser, client]);
	const stances = useMemo((): Stances | undefined => {
		if (!list) return undefined;
		const all = waiting.reduce<Stance[]>(changed, list.stances);
		const set = (one: Named, side?: Side) => {
			const before = find(all, one), was = before?.side;
			if (was !== side) mutate({ list, change: { kind: one.kind, name: before?.name ?? one.name, was, side } });
		};
		return {
			list: all.filter(({ side }) => side !== "neither"),
			of: one => find(all, one)?.side,
			names: (side, kind) => all.filter(one => one.side === side && (kind === undefined || one.kind === kind)).map(({ name }) => name),
			set,
			remove: one => {
				const before = find(all, one);
				if (!before || before.side === "neither") return;
				// Taking a power off is an answer to the journal's pledge too, so nobody suggests it again.
				set(before, before.kind === "power" ? "neither" : undefined);
				say({ text: `${nameOf(before)} is off your list.`, action: { icon: "undo", label: "Undo", run: async () => {
					const { stances, commander, account } = now.current;
					if (!stances || commander !== list.commander || account !== list.account) return say({ text: "Another list is open now, so nothing was put back.", failed: true });
					say({ text: `${nameOf(before)} is back on your list.` });
					stances.set(before, before.side);
				} } });
			},
		};
	}, [list, waiting, mutate]);
	/** An Undo is pressed later, when the list may be another one. */
	const now = useRef({ stances, commander: list?.commander, account: list?.account });
	now.current = { stances, commander: list?.commander, account: list?.account };
	const latest = useRef(query.refetch);
	latest.current = query.refetch;
	const reading = useMemo((): Reading => ({ stances, failed: query.isError && !list, retry: () => void latest.current(), want: () => setWanted(true) }), [stances, query.isError, list]);
	return <context.Provider value={reading}>
		{children}
		{createPortal(<Said said={said} isBrief close={() => say(undefined)} />, document.fullscreenElement ?? document.body)}
	</context.Provider>;
}

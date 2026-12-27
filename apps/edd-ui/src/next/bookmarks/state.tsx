// The bookmarks for all parts of the page, and what it says after a change.
import { useMutation, useMutationState, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { createContext, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { sessionContext } from "../access";
import { FeedHttpError, ReaderRefused } from "../feeds";
import { isBusy, whenBusy } from "../private-reads";
import { Button, Icon, type IconName } from "../ui";
import { answered, browserKey, edited, limits, readLibrary, save, type Bookmark, type Change, type Edit, type Library, type Place } from "./api";
import styles from "./bookmarks.module.css";

export interface Bookmarks extends Library {
	/** By their place. */
	byPlace: ReadonlyMap<string, Bookmark>;
	add: (place: Place) => void;
	/** Adds one with what its owner wrote. Like `change`, it answers with the bookmarks as they are now, or with nothing if it failed and the page said why. */
	put: (bookmark: Bookmark) => Promise<Bookmark[] | undefined>;
	change: (change: Change) => Promise<Bookmark[] | undefined>;
	remove: (bookmarks: readonly Bookmark[]) => void;
}
interface Reading {
	/** Undefined while they load, if they can't be read, and if the server has none. */
	bookmarks?: Bookmarks;
	failed: boolean;
	/** The server is older than this page. */
	absent: boolean;
	retry: () => void;
	/** The first part of a page that needs them has them loaded. */
	want: () => void;
}
/** Those who are not signed in have no provider, and so no buttons either. */
const context = createContext<Reading>({ failed: false, absent: true, retry: () => {}, want: () => {} });
export function useBookmarkReading() {
	const reading = useContext(context), { want } = reading;
	useEffect(want, [want]);
	return reading;
}
export const useBookmarks = () => useBookmarkReading().bookmarks;

const key = "bookmarks";
/** How long a message stays that nobody points at. */
const sayingMs = 10_000;

interface Saying { text: ReactNode; action?: { icon: IconName; label: string; run: () => Promise<void> }; edit?: string; failed?: boolean }

interface Unsaved { bookmarks: readonly Bookmark[]; why: string }
/** Removed bookmarks that could not be put back yet, by account. They outlast the sign-in page, and only their owner sees them. */
const unsaved = new Map<string | undefined, Unsaved>();

function why(error: unknown) {
	if (error instanceof ReaderRefused) return "You are signed out.";
	if (error instanceof FeedHttpError) {
		if (error.code === "too_many_bookmarks") return "You have as many bookmarks as fit. Remove some first.";
		if (error.code === "changed_elsewhere") return "It was changed elsewhere meanwhile.";
		if (error.code === "other_account") return "Somebody else has signed in with this browser.";
		if (error.status === 400) return "A title, note or tag is too long or can’t be kept, or there are too many tags.";
		if (isBusy(error)) return "The server is busy. Try again in a few seconds.";
	}
	return "The server did not answer. Try again in a minute.";
}
const quoted = (list: readonly Bookmark[]) => list.length === 1 ? `“${list[0]!.title}”` : `${list.length} bookmarks`;
const are = (list: readonly Bookmark[]) => list.length === 1 ? "is" : "are";

export function BookmarksProvider({ children }: { children: ReactNode }) {
	const client = useQueryClient();
	const { token, account, revision, onRefused } = useContext(sessionContext);
	const [said, say] = useState<Saying>();
	const [left, setLeft] = useState(unsaved.get(account));
	const isLeft = left !== undefined;
	const [wanted, setWanted] = useState(false);
	const queryKey = [key, revision], mutationKey = [key, account];
	// The page follows whoever signed in with another tab.
	const isElse = () => void client.invalidateQueries({ queryKey: ["account"] });
	const query = useQuery({
		queryKey, enabled: wanted || isLeft, ...whenBusy, staleTime: 60_000, networkMode: "always",
		queryFn: async ({ signal }) => {
			const library = await readLibrary(signal, token);
			if (library?.kept !== "account" || !account || library.account === account) return library;
			isElse();
			throw new FeedHttpError(409, "other_account");
		},
	});
	const library = query.data;
	// They reach the server one after the other and in order.
	const { mutateAsync } = useMutation({
		mutationKey, scope: { id: key }, networkMode: "always", ...whenBusy,
		mutationFn: ({ edit, library }: { edit: Edit; library: Library }) => save(library, edit),
		onSuccess: async (answer, { edit }) => {
			// A list that is on its way may be from before this.
			const isReading = client.isFetching({ queryKey }) > 0;
			await client.cancelQueries({ queryKey });
			client.setQueryData<Library | null>(queryKey, library => library && { ...library, bookmarks: answered(library.bookmarks, edit, answer) });
			if (isReading) void client.invalidateQueries({ queryKey });
		},
		onError: error => {
			if (error instanceof ReaderRefused) onRefused?.();
			else if (error instanceof FeedHttpError && error.code === "other_account") isElse();
			// Some of it may have been saved, or another device knows more.
			else void client.invalidateQueries({ queryKey });
		},
	});
	// The page shows each edit at once. One that fails is no longer in this list, and so is taken back.
	const waiting = useMutationState({ filters: { mutationKey, status: "pending" }, select: ({ state }) => (state.variables as { edit: Edit }).edit });
	const refused = query.error instanceof ReaderRefused;
	useEffect(() => { if (refused) onRefused?.(); }, [refused, onRefused]);
	const inBrowser = library?.kept === "browser";
	useEffect(() => {
		if (!inBrowser) return;
		const changed = ({ key: name }: StorageEvent) => { if (name === browserKey || name === null) void client.invalidateQueries({ queryKey: [key] }); };
		window.addEventListener("storage", changed);
		return () => window.removeEventListener("storage", changed);
	}, [inBrowser, client]);
	const latest = useRef(library);
	latest.current = library;
	const { actions, putBack, keep } = useMemo(() => {
		const save = (edit: Edit) => mutateAsync({ library: latest.current!, edit });
		const attempt = async (edit: Edit) => {
			try { return await save(edit); } catch (error) { say({ text: `That was not saved. ${why(error)}`, failed: true }); }
		};
		const keep = (left?: Unsaved) => {
			if (left?.bookmarks.length) unsaved.set(account, left);
			else unsaved.delete(account);
			setLeft(unsaved.get(account));
		};
		const putBack = async (gone: readonly Bookmark[]) => {
			say({ text: `Putting ${quoted(gone)} back…` });
			try {
				await save({ add: [...gone] });
				say({ text: `${quoted(gone)} ${are(gone)} back.` });
			} catch (error) {
				const others = unsaved.get(account)?.bookmarks.filter(({ place }) => !gone.some(one => one.place === place)) ?? [];
				keep({ bookmarks: [...gone, ...others], why: why(error) });
				say(undefined);
			}
		};
		const actions: Pick<Bookmarks, "add" | "put" | "change" | "remove"> = {
			add: place => {
				void attempt({ add: [{ ...place, title: [...place.name].slice(0, limits.title).join(""), note: "", color: "blue", tags: [], added_at_unix: Math.floor(Date.now() / 1000) }] });
				say({ text: `“${place.name}” is in your bookmarks.`, edit: place.place });
			},
			put: bookmark => attempt({ add: [bookmark] }),
			change: change => attempt({ change }),
			remove: gone => {
				const removal = attempt({ remove: gone.map(({ place }) => place) });
				const undo = async () => {
					// As the server had them, because another device may have written more than this page knew.
					const removed = await removal;
					if (removed?.length) await putBack(removed);
					else if (removed) say({ text: "There is nothing to put back. It was removed elsewhere before." });
				};
				say({ text: `Removed ${quoted(gone)}.`, action: { icon: "undo", label: "Undo", run: undo } });
			},
		};
		return { actions, putBack, keep };
	}, [mutateAsync, account]);
	// A part of them may have arrived, or another device put them back.
	useEffect(() => {
		if (!left || !library) return;
		const there = new Set(library.bookmarks.map(({ place }) => place)), missing = left.bookmarks.filter(({ place }) => !there.has(place));
		if (missing.length < left.bookmarks.length) keep({ ...left, bookmarks: missing });
	}, [left, library, keep]);
	const bookmarks = useMemo((): Bookmarks | undefined => {
		if (!library) return undefined;
		const list = waiting.reduce<Bookmark[]>(edited, library.bookmarks);
		return { ...library, ...actions, bookmarks: list, byPlace: new Map(list.map(bookmark => [bookmark.place, bookmark])) };
	}, [library, waiting, actions]);
	const { refetch } = query;
	const reading = useMemo((): Reading => ({ bookmarks, failed: query.isError && !library, absent: library === null, retry: () => void refetch(), want: () => setWanted(true) }),
		[bookmarks, query.isError, library, refetch]);
	// This stays until it is done or closed, and gives way to what just happened.
	const missing = left && library ? left.bookmarks : [];
	const reminder: Saying | undefined = missing.length ? {
		text: `${quoted(missing)} ${are(missing)} not back yet. ${left!.why}`, failed: true, action: { icon: "refresh-cw", label: "Try again", run: () => putBack(missing) },
	} : undefined;
	return <context.Provider value={reading}>
		{children}
		{createPortal(<Said said={said ?? reminder} isBrief={said !== undefined} close={() => said ? say(undefined) : keep()} />, document.fullscreenElement ?? document.body)}
	</context.Provider>;
}

/** What just happened, in a corner. The live region is always there, so that a screen reader follows it. */
function Said({ said, isBrief, close }: { said?: Saying; isBrief: boolean; close: () => void }) {
	const box = useRef<HTMLDivElement>(null);
	const latest = useRef(close);
	latest.current = close;
	useEffect(() => {
		if (!isBrief) return;
		// Not under the pointer or the focus of somebody who is about to press something in it.
		const timer = setInterval(() => { if (!box.current?.matches(":hover, :focus-within")) latest.current(); }, sayingMs);
		return () => clearInterval(timer);
	}, [said, isBrief]);
	return <div ref={box} className={styles.said} role="status" data-failed={said?.failed || undefined}>{said && <>
		<span>{said.text}</span>
		{said.action && <Button icon={said.action.icon} onClick={() => void said.action!.run()}>{said.action.label}</Button>}
		{said.edit && <Link to="/bookmarks" search={{ edit: said.edit } as never} onClick={close}>Add a note or tags</Link>}
		<button type="button" className={styles.close} aria-label="Close" onClick={close}><Icon name="x" /></button>
	</>}</div>;
}

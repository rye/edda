// The bookmarks for all parts of the page, and what it says after a change.
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { createContext, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { sessionContext } from "../access";
import { FeedHttpError, ReaderRefused } from "../feeds";
import { isBusy, whenBusy } from "../private-reads";
import { Button, Icon } from "../ui";
import { browserKey, edited, readLibrary, save, type Bookmark, type Change, type Edit, type Library, type Place } from "./api";
import styles from "./bookmarks.module.css";

export interface Bookmarks extends Library {
	/** By their place. */
	byPlace: ReadonlyMap<string, Bookmark>;
	add: (place: Place) => void;
	change: (change: Change) => void;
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

const key = ["bookmarks"];
/** How long a message stays that nobody points at. */
const sayingMs = 10_000;

interface Saying { text: ReactNode; undo?: Bookmark[]; edit?: string; failed?: boolean }

function why(error: unknown) {
	if (error instanceof ReaderRefused) return "You are signed out.";
	if (error instanceof FeedHttpError) {
		if (error.code === "too_many_bookmarks") return "You have as many bookmarks as fit. Remove some first.";
		if (error.status === 400) return "A title, note or tag is too long, or there are too many tags.";
		if (isBusy(error)) return "The server is busy. Try again in a few seconds.";
	}
	return "The server did not answer. Try again in a minute.";
}
const quoted = (list: readonly Bookmark[]) => list.length === 1 ? `“${list[0]!.title}”` : `${list.length} bookmarks`;

export function BookmarksProvider({ children }: { children: ReactNode }) {
	const client = useQueryClient();
	const { token, revision, onRefused } = useContext(sessionContext);
	const [said, say] = useState<Saying>();
	const [wanted, setWanted] = useState(false);
	const queryKey = [...key, revision];
	const query = useQuery({
		queryKey, enabled: wanted, ...whenBusy, staleTime: 60_000, networkMode: "always",
		queryFn: ({ signal }) => readLibrary(signal, token),
	});
	const library = query.data;
	// They reach the server one after the other and in order. The page shows each at once.
	const { mutate } = useMutation({
		mutationKey: key, scope: { id: "bookmarks" }, networkMode: "always", ...whenBusy,
		mutationFn: ({ edit, library }: { edit: Edit; library: Library }) => save(library, edit),
		onMutate: async ({ edit }) => {
			await client.cancelQueries({ queryKey });
			client.setQueryData<Library | null>(queryKey, library => library && { ...library, bookmarks: edited(library.bookmarks, edit) });
		},
		onError: error => {
			say({ text: `That was not saved. ${why(error)}`, failed: true });
			if (error instanceof ReaderRefused) onRefused?.();
		},
		// Only after the last one, or the list would lose what is still on its way.
		onSettled: () => client.isMutating({ mutationKey: key }) === 1 ? client.invalidateQueries({ queryKey: key }) : undefined,
	});
	const refused = query.error instanceof ReaderRefused;
	useEffect(() => { if (refused) onRefused?.(); }, [refused, onRefused]);
	const inBrowser = library?.kept === "browser";
	useEffect(() => {
		if (!inBrowser) return;
		const changed = ({ key: name }: StorageEvent) => { if (name === browserKey || name === null) void client.invalidateQueries({ queryKey: key }); };
		window.addEventListener("storage", changed);
		return () => window.removeEventListener("storage", changed);
	}, [inBrowser, client]);
	const bookmarks = useMemo((): Bookmarks | undefined => library ? {
		...library,
		byPlace: new Map(library.bookmarks.map(bookmark => [bookmark.place, bookmark])),
		add: place => {
			mutate({ library, edit: { add: [{ ...place, title: [...place.name].slice(0, 100).join(""), note: "", color: "blue", tags: [], added_at_unix: Math.floor(Date.now() / 1000) }] } });
			say({ text: `“${place.name}” is in your bookmarks.`, edit: place.place });
		},
		change: change => mutate({ library, edit: { change } }),
		remove: gone => {
			mutate({ library, edit: { remove: gone.map(({ place }) => place) } });
			say({ text: `Removed ${quoted(gone)}.`, undo: [...gone] });
		},
	} : undefined, [library, mutate]);
	const { refetch } = query;
	const reading = useMemo((): Reading => ({ bookmarks, failed: query.isError && !library, absent: library === null, retry: () => void refetch(), want: () => setWanted(true) }),
		[bookmarks, query.isError, library, refetch]);
	return <context.Provider value={reading}>
		{children}
		{createPortal(<Said said={said} close={() => say(undefined)} undo={undo => {
			if (library) mutate({ library, edit: { add: undo } });
			say({ text: `${quoted(undo)} ${undo.length === 1 ? "is" : "are"} back.` });
		}} />, document.fullscreenElement ?? document.body)}
	</context.Provider>;
}

/** What just happened, in a corner. The live region is always there, so that a screen reader follows it. */
function Said({ said, close, undo }: { said?: Saying; close: () => void; undo: (bookmarks: Bookmark[]) => void }) {
	const box = useRef<HTMLDivElement>(null);
	const latest = useRef(close);
	latest.current = close;
	useEffect(() => {
		if (!said) return;
		// Not under the pointer or the focus of somebody who is about to press something in it.
		const timer = setInterval(() => { if (!box.current?.matches(":hover, :focus-within")) latest.current(); }, sayingMs);
		return () => clearInterval(timer);
	}, [said]);
	return <div ref={box} className={styles.said} role="status" data-failed={said?.failed || undefined}>{said && <>
		<span>{said.text}</span>
		{said.undo && <Button icon="undo" onClick={() => undo(said.undo!)}>Undo</Button>}
		{said.edit && <Link to="/bookmarks" search={{ edit: said.edit } as never} onClick={close}>Add a note or tags</Link>}
		<button type="button" className={styles.close} aria-label="Close" onClick={close}><Icon name="x" /></button>
	</>}</div>;
}

// The map without its toolbar and the page's header: the switch, the keys for it, and the search over the map.
// The options button stays, and the rest is in its menu (toolbar.tsx).
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { asksForSearch, FindBar } from "../find/find-bar";
import { useRemembered, type Toggle } from "./toolbar";

type FocusMap = (visible: boolean) => void;
const noticeMs = 15_000;
const noticeKey = "eddington.explorer.toolbarNotice";

/** Whether this browser has not yet said how the toolbar comes back. One that keeps nothing says it again. */
function firstTime() {
	try {
		if (window.localStorage.getItem(noticeKey)) return false;
		window.localStorage.setItem(noticeKey, "true");
	} catch { /* Say it. */ }
	return true;
}

export function useClearView({ searches, away, options, focusMap }: {
	/** Whether there is something to search. */
	searches: boolean;
	/** While a system covers the map, or on the way there or back. */
	away: boolean;
	/** The button that stays. */
	options: RefObject<HTMLButtonElement | null>;
	/** Gives the focus to the map, or to the system that covers it. */
	focusMap: FocusMap;
}) {
	const { on, toggle } = useRemembered("toolbar", true);
	const [notice, setNotice] = useState(false);
	const [finding, setFinding] = useState(false);
	const focused = useRef<Element | null>(null), said = useRef(false);
	const bar: Toggle = { on, toggle: () => {
		focused.current = document.activeElement;
		toggle();
	} };
	useLayoutEffect(() => {
		const { current } = focused;
		focused.current = null;
		// What had the focus may have gone with the toolbar, or be hidden with the header.
		if (!current || (current.checkVisibility?.() ?? current.isConnected)) return;
		if (options.current?.closest("[inert]")) focusMap(true);
		else options.current?.focus();
	}, [on]);
	useEffect(() => {
		if (on) setNotice(false);
		// Nobody would see it behind a system. It waits until the map is back.
		else if (!away && !said.current) {
			said.current = true;
			setNotice(firstTime());
		}
	}, [on, away]);
	const dismiss = () => {
		const held = document.activeElement;
		if (held?.closest(".explorer-toolbar-notice")) focusMap(held.matches(":focus-visible"));
		setNotice(false);
	};
	useEffect(() => {
		if (!notice) return;
		const timer = window.setTimeout(dismiss, noticeMs);
		return () => window.clearTimeout(timer);
	}, [notice]);
	const canFind = searches && !away;
	const find = useCallback(() => setFinding(true), []);
	const close = useCallback(() => setFinding(false), []);

	// These work wherever the focus is, so that nobody has to find the map first.
	const press = useRef<(event: KeyboardEvent) => void>(undefined);
	press.current = event => {
		// The search box of the toolbar, or of the popup, takes this key itself.
		if (!on && canFind && !finding && asksForSearch(event)) {
			event.preventDefault();
			find();
		} else if (event.shiftKey && event.key.toLowerCase() === "h" && !event.repeat && !event.defaultPrevented && !event.altKey && !event.ctrlKey && !event.metaKey
			&& !(event.target instanceof window.Element && event.target.closest("input:not([type=range]), textarea, select, dialog"))) {
			event.preventDefault();
			bar.toggle();
		}
	};
	useEffect(() => {
		const listen = (event: KeyboardEvent) => press.current!(event);
		window.addEventListener("keydown", listen);
		return () => window.removeEventListener("keydown", listen);
	}, []);
	return { bar, notice: notice ? dismiss : undefined, find: canFind ? find : undefined, popup: finding && <SearchPopup close={close} focusMap={focusMap} /> };
}

/** A choice, Escape and a press outside close it, and the map gets the focus. */
function SearchPopup({ close, focusMap }: { close: () => void; focusMap: FocusMap }) {
	const root = useRef<HTMLDialogElement>(null);
	/** Whether the keyboard was used last. It then needs to see where the focus is. */
	const keys = useRef(false);
	/** Whether the press began outside. One that selects text can end there. */
	const outside = useRef(false);
	useLayoutEffect(() => {
		const dialog = root.current!;
		// The rest of the page can't be reached then. It also shows above a map in full screen.
		dialog.showModal();
		dialog.querySelector("input")?.focus();
		return () => {
			dialog.close();
			focusMap(keys.current);
		};
	}, [focusMap]);
	return <dialog ref={root} className="explorer-search" aria-label="Quick search"
		onPointerDownCapture={event => {
			keys.current = false;
			outside.current = event.target === event.currentTarget;
		}}
		onKeyDownCapture={() => { keys.current = true; }}
		onCancel={event => { event.preventDefault(); close(); }}
		onClick={event => { if (outside.current && event.target === event.currentTarget) close(); }}>
		<FindBar leave={close} />
	</dialog>;
}

// The map without its toolbar and the page's header: the switch, the keys for it, and the search over the map.
// The options button stays, and the rest is in its menu (toolbar.tsx).
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { asksForSearch, SystemSearch, useSystemSelection } from "../system-directory";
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

export function useClearView({ searches, options, focusMap }: {
	/** Whether a system can be searched for now. */
	searches: boolean;
	/** The button that stays. */
	options: RefObject<HTMLButtonElement | null>;
	focusMap: FocusMap;
}) {
	const { on, toggle } = useRemembered("toolbar", true);
	const [notice, setNotice] = useState(false);
	const [finding, setFinding] = useState(false);
	const focused = useRef<Element | null>(null);
	const bar: Toggle = { on, toggle: () => {
		focused.current = document.activeElement;
		setNotice(on && firstTime());
		toggle();
	} };
	useLayoutEffect(() => {
		// What had the focus may have gone with the toolbar.
		if (focused.current && !focused.current.isConnected) options.current?.focus();
		focused.current = null;
	}, [on]);
	useEffect(() => {
		if (!notice) return;
		const timer = window.setTimeout(() => setNotice(false), noticeMs);
		return () => window.clearTimeout(timer);
	}, [notice]);
	const find = useCallback(() => setFinding(true), []);
	const close = useCallback(() => setFinding(false), []);

	// These work wherever the focus is, so that nobody has to find the map first.
	const press = useRef<(event: KeyboardEvent) => void>(undefined);
	press.current = event => {
		// With the toolbar, its own search box takes this key.
		if (!on && searches && asksForSearch(event)) {
			event.preventDefault();
			find();
		} else if (event.shiftKey && event.key.toLowerCase() === "h" && !event.defaultPrevented && !event.altKey && !event.ctrlKey && !event.metaKey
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
	return { bar, notice: notice ? () => setNotice(false) : undefined, find: searches ? find : undefined, popup: finding && <SearchPopup close={close} focusMap={focusMap} /> };
}

/** Choosing a system, Escape and a press outside close it, and the map gets the focus. */
function SearchPopup({ close, focusMap }: { close: () => void; focusMap: FocusMap }) {
	const { select } = useSystemSelection();
	const root = useRef<HTMLDialogElement>(null);
	/** Whether the keyboard was used last. It then needs to see where the focus is. */
	const keys = useRef(false);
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
	return <dialog ref={root} className="explorer-search" aria-label="Find a system"
		onPointerDownCapture={() => { keys.current = false; }}
		onKeyDownCapture={event => {
			keys.current = true;
			if (event.key !== "Escape") return;
			// Elsewhere the first Escape closes only the results.
			event.preventDefault();
			event.stopPropagation();
			close();
		}}
		onCancel={event => { event.preventDefault(); close(); }}
		onClick={event => { if (event.target === event.currentTarget) close(); }}>
		<SystemSearch onSelect={row => { select(row); close(); }} />
	</dialog>;
}

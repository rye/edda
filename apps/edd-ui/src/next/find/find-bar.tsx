// The search bar in the header and above the galaxy map. Everything below the box loads when somebody first uses it.
import { CatchBoundary } from "@tanstack/react-router";
import { lazy, Suspense, useCallback, useEffect, useRef, useState, type RefObject } from "react";
import { useDirectory } from "../system-directory";
import { Icon } from "../ui/icon";
import { categoryOf, chosen, nothing, type Find } from "./categories";

const load = () => import("./find-panel");
const FindPanel = lazy(() => load().then(({ FindPanel }) => ({ default: FindPanel })));

/** What the box asks of the list below it. */
export interface FindKeys { move: (step: number) => void; enter: () => void }
/** What the box says about that list. */
export interface FindList { list?: string; active?: string }

/** Whether a key asks for the search. */
export function asksForSearch(event: KeyboardEvent) {
	if (event.defaultPrevented || event.isComposing || event.altKey) return false;
	const { target, ctrlKey, metaKey } = event;
	const editing = target instanceof window.Element && target.closest("input, textarea, select, [contenteditable]:not([contenteditable=false])");
	return event.key === "/" && !editing && !ctrlKey && !metaKey || event.key.toLowerCase() === "k" && (ctrlKey || metaKey);
}

/** `leave` closes what the bar is in, if it opens by itself: after a choice, or with Escape. */
export function FindBar({ leave }: { leave?: () => void }) {
	const { available } = useDirectory();
	const input = useRef<HTMLInputElement>(null), keys = useRef<FindKeys>(null);
	const [find, setFind] = useState<Find>(nothing);
	const [open, setOpen] = useState(false);
	const [filtering, setFiltering] = useState(false);
	const [{ list, active }, setList] = useState<FindList>({});
	const count = chosen(find);
	const close = useCallback(() => { setOpen(false); setFiltering(false); }, []);
	useEffect(() => {
		if (!available) return;
		function shortcut(event: KeyboardEvent) {
			if (!asksForSearch(event)) return;
			event.preventDefault();
			input.current?.focus();
			setOpen(true);
		}
		window.addEventListener("keydown", shortcut);
		return () => window.removeEventListener("keydown", shortcut);
	}, [available]);
	if (!available) return null;
	const label = find.category === "all" ? "Search" : `Search ${categoryOf(find.category).label.toLowerCase()}`;
	// A press on something that takes no focus, such as a heading, or a button in Safari, gives it to the bar or its panel.
	return <div className="system-search find" tabIndex={-1}
		onBlur={event => { if (!event.currentTarget.contains(event.relatedTarget)) close(); }}
		onKeyDown={event => {
			// The list of the center picker closes first.
			if (event.key !== "Escape" || event.defaultPrevented || !open && !leave) return;
			event.preventDefault();
			if (leave) return leave();
			input.current?.focus();
			close();
		}}>
		<div className="system-search-field">
			<input ref={input} type="search" role="combobox" aria-label={label} aria-autocomplete="list"
				aria-expanded={open && list !== undefined} aria-controls={open ? list : undefined} aria-activedescendant={open ? active : undefined}
				placeholder={label} value={find.text} autoComplete="off" maxLength={256}
				onPointerEnter={() => void load().catch(() => {})}
				onFocus={() => setOpen(true)} onClick={() => setOpen(true)}
				onChange={event => { setFind({ ...find, text: event.target.value }); setOpen(true); }}
				onKeyDown={event => {
					if (event.key === "ArrowDown" || event.key === "ArrowUp") {
						event.preventDefault();
						setOpen(true);
						keys.current?.move(event.key === "ArrowDown" ? 1 : -1);
					} else if (event.key === "Enter" && !event.nativeEvent.isComposing) {
						event.preventDefault();
						if (open) keys.current?.enter();
					}
				}} />
			<kbd aria-hidden="true">/</kbd>
		</div>
		<button type="button" className="find-filters" aria-label={count ? `Search filters, ${count} set` : "Search filters"} title="Search filters"
			aria-expanded={open && filtering} onClick={() => { setOpen(!(open && filtering)); setFiltering(!(open && filtering)); }}>
			<Icon name="sliders-horizontal" />{count > 0 && <span aria-hidden="true">{count}</span>}</button>
		{open && <CatchBoundary getResetKey={() => "find"} errorComponent={() => <div className="system-search-popover"><p role="alert">The search bar could not load. Reload the page, or use the Search page.</p></div>}>
			<Suspense fallback={(find.text || filtering) && <div className="system-search-popover"><p className="caption" role="status">Loading…</p></div>}>
				<FindPanel find={find} change={setFind} filtering={filtering} keys={keys as RefObject<FindKeys | null>} input={input} onList={setList} close={leave ?? close} />
			</Suspense>
		</CatchBoundary>}
	</div>;
}

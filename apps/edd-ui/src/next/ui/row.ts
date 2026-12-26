import { useEffect, useRef, type FocusEvent } from "react";

/** For a row of links that scrolls sideways when it has no room. It keeps the open link in view, and whichever has the focus. */
export function useScrollingRow(open: unknown) {
	const ref = useRef<HTMLElement>(null);
	useEffect(() => {
		const row = ref.current;
		const current = row?.querySelector<HTMLElement>("[aria-current]");
		if (row && current) row.scrollLeft = current.offsetLeft - row.offsetLeft - 16;
	}, [open]);
	// A browser leaves a link where it is if a sliver of it shows.
	return { ref, onFocus: ({ target }: FocusEvent<HTMLElement>) => target.scrollIntoView({ block: "nearest", inline: "nearest" }) };
}

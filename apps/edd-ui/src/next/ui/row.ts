import { useEffect, useRef, type FocusEvent } from "react";

/**
 * For a row of links that scrolls sideways when it has no room. The open link goes to the middle, so that those beside
 * it show that there are more. Whichever has the focus stays in view.
 */
export function useScrollingRow(open: unknown) {
	const ref = useRef<HTMLElement>(null);
	useEffect(() => {
		const row = ref.current;
		const current = row?.querySelector<HTMLElement>("[aria-current]");
		if (row && current) row.scrollLeft = current.offsetLeft - row.offsetLeft - (row.clientWidth - current.offsetWidth) / 2;
	}, [open]);
	// A browser leaves a link where it is if a sliver of it shows.
	return { ref, onFocus: ({ target }: FocusEvent<HTMLElement>) => target.scrollIntoView({ block: "nearest", inline: "nearest" }) };
}

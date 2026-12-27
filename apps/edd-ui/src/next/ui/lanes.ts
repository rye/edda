// Cards of different heights in columns, in the order in which they are read.
import { useLayoutEffect, useRef } from "react";

/**
 * How far each card has to move up to begin below the one above it, and not below the tallest of that row. `spare` is
 * what then stays empty below all of them. Each card keeps its column, so the order from left to right stays.
 */
export function lifts(heights: readonly number[], columns: number) {
	const lift: number[] = [];
	const tallest = (row: number) => Math.max(...heights.slice(row * columns, (row + 1) * columns));
	const rows = Math.ceil(heights.length / columns);
	// The row after the last one is not there, and says how much is left over.
	for (let index = 0; index < (rows + 1) * columns; index++) {
		const above = index - columns;
		lift.push(above < 0 ? 0 : lift[above]! + tallest(Math.floor(above / columns)) - (heights[above] ?? 0));
	}
	return { lift: lift.slice(0, heights.length), spare: heights.length ? Math.min(...lift.slice(rows * columns)) : 0 };
}

/** Closes the gaps in a grid of cards that are as high as they need to be, also after one was opened. The cards need `position: relative`. */
export function useLanes<List extends HTMLElement>() {
	const list = useRef<List>(null);
	// Every time, because each new order puts other cards below each other.
	useLayoutEffect(() => {
		const grid = list.current;
		if (!grid || typeof ResizeObserver === "undefined") return;
		const cards = [...grid.children] as HTMLElement[];
		const observer = new ResizeObserver(() => {
			const { lift, spare } = lifts(cards.map(card => card.getBoundingClientRect().height), getComputedStyle(grid).gridTemplateColumns.split(" ").length);
			// Neither changes a size, so this doesn't call itself.
			cards.forEach((card, index) => { card.style.top = `${-lift[index]!}px`; });
			grid.style.marginBottom = `${-spare}px`;
		});
		for (const one of [grid, ...cards]) observer.observe(one);
		return () => observer.disconnect();
	});
	return list;
}

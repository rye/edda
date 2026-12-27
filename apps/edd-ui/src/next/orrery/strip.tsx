/** All bodies in order from the middle outward, with a pair of stars before the two. The moons of the selected planet unfold after it. */
import { memo, useCallback, useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { Disc, PairDisc } from "./disc";
import { kindName } from "./facts";
import { isOnGround, portCount } from "../places/whereabouts";
import { stillMotion } from "./settings";
import { hostOf, inPair, type SystemModel } from "./system";

type Beyond = { /** The star that comes next that way. */ name?: string; at: number };
/** What the buttons at the ends cover. */
const edge = 56;

export const BodyStrip = memo(function BodyStrip({ model, selected, select }: { model: SystemModel; selected: number; select: (index: number) => void }) {
	const { entries, order, tour } = model;
	const open = selected >= 0 ? hostOf(model, selected) : -1;
	const list = useRef<HTMLOListElement>(null);
	useEffect(() => {
		const box = list.current;
		const item = box?.querySelector<HTMLElement>("[aria-current=true]");
		if (!box || !item) return;
		// Not scrollIntoView, which also moves the page.
		const { offsetLeft, offsetWidth } = item.closest("li")!;
		const [from, to] = [offsetLeft - 48, offsetLeft + offsetWidth + 48];
		if (from < box.scrollLeft) box.scrollTo?.({ left: from });
		else if (to > box.scrollLeft + box.clientWidth) box.scrollTo?.({ left: to - box.clientWidth });
	}, [selected, model]);
	const moons = new Map<number, number>();
	for (const index of order) if (entries[index]!.moon) moons.set(hostOf(model, index), (moons.get(hostOf(model, index)) ?? 0) + 1);
	const shown = tour.filter(index => !entries[index]!.moon || hostOf(model, index) === open);
	// A line over each pair of stars and what orbits one of them, over those of the pairs in it.
	const within = shown.map(index => shown.filter(pair => entries[pair]!.pair && (pair === index || inPair(model, pair, index))));
	const levels = Math.max(0, ...within.map(pairs => pairs.length));
	// Where the list goes on: to the next star out of view if there is one, or else by a page.
	const [beyond, setBeyond] = useState<{ left?: Beyond; right?: Beyond }>({});
	const look = useCallback(() => {
		const box = list.current;
		if (!box) return;
		const [from, to] = [box.scrollLeft, box.scrollLeft + box.clientWidth];
		const stars = [...box.querySelectorAll<HTMLElement>("[data-kind=star]")];
		// A star that is half in view already has its name there.
		const past = (star?: HTMLElement): Beyond | undefined => star && {
			name: star.offsetLeft + star.offsetWidth < from + edge || star.offsetLeft > to - edge ? star.querySelector(".orr-strip-name")?.textContent ?? "" : undefined, at: star.offsetLeft - edge,
		};
		const next: { left?: Beyond; right?: Beyond } = {
			left: from > 4 ? past(stars.findLast(star => star.offsetLeft < from)) ?? { at: from - box.clientWidth * 0.8 } : undefined,
			right: to < box.scrollWidth - 4 ? past(stars.find(star => star.offsetLeft + star.offsetWidth > to)) ?? { at: from + box.clientWidth * 0.8 } : undefined,
		};
		setBeyond(before => before.left?.name === next.left?.name && before.right?.name === next.right?.name && !before.left === !next.left && !before.right === !next.right
			&& before.left?.at === next.left?.at && before.right?.at === next.right?.at ? before : next);
	}, []);
	useLayoutEffect(() => {
		look();
		const observer = new window.ResizeObserver(look);
		observer.observe(list.current!);
		return () => observer.disconnect();
	}, [look, model, open]);
	return <nav className="orr-strip" aria-label="Bodies in order">
		{(["left", "right"] as const).map(side => beyond[side] && <button key={side} type="button" className="orr-strip-on" data-side={side} tabIndex={-1} aria-hidden="true"
			onClick={() => list.current?.scrollTo?.({ left: beyond[side]!.at, behavior: stillMotion() ? "auto" : "smooth" })}>
			<svg viewBox="0 0 10 10"><path d="M3 1l4 4-4 4" /></svg>{beyond[side]!.name && <span>{beyond[side]!.name}</span>}
		</button>)}
		<ol ref={list} style={{ "--levels": levels } as CSSProperties} onScroll={look} onWheel={event => {
			// Where the page scrolls, the wheel is for that.
			if (!event.deltaX && list.current && !event.currentTarget.closest("[data-embedded]")) list.current.scrollLeft += event.deltaY;
		}}>
			{shown.map((index, place) => {
				const entry = entries[index]!;
				const more = index === open ? 0 : moons.get(index) ?? 0;
				return <li key={index} data-kind={entry.moon ? "moon" : entry.pair ? "pair" : entry.kind}>
					{within[place]!.map((pair, level) => <span key={pair} className="orr-strip-pair" data-first={pair === index || undefined} data-last={!within[place + 1]?.includes(pair) || undefined} style={{ "--level": level } as CSSProperties} />)}
					<button type="button" data-index={index} aria-current={index === selected || undefined} title={`${entry.fullName}: ${kindName(model, index)}${entry.stations.length ? `. ${portCount(entry.stations)}` : ""}`} onClick={() => select(index)}>
						{entry.pair ? <PairDisc model={model} index={index} /> : <Disc entry={entry} />}
						<span className="orr-strip-name">{entry.name}</span>
						{more > 0 && <small>{more} {more === 1 ? "moon" : "moons"}</small>}
						{entry.stations.length > 0 && <span className="orr-strip-station" data-ground={entry.stations.every(isOnGround) || undefined} title={portCount(entry.stations)}><span className="visually-hidden">{portCount(entry.stations)}</span></span>}
					</button>
				</li>;
			})}
		</ol>
	</nav>;
});

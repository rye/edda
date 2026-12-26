/** All bodies in order from the middle outward. The moons of the selected planet unfold after it. */
import { memo, useEffect, useRef } from "react";
import { Disc } from "./disc";
import { className } from "./facts";
import { hostOf, type SystemModel } from "./system";

export const BodyStrip = memo(function BodyStrip({ model, selected, select }: { model: SystemModel; selected: number; select: (index: number) => void }) {
	const { entries, order } = model;
	const open = selected >= 0 ? hostOf(model, selected) : -1;
	const list = useRef<HTMLOListElement>(null);
	useEffect(() => {
		const box = list.current;
		const item = box?.querySelector<HTMLElement>("[aria-current=true]");
		if (!box || !item) return;
		// Not scrollIntoView, which also moves the page.
		const [from, to] = [item.offsetLeft - 48, item.offsetLeft + item.offsetWidth + 48];
		if (from < box.scrollLeft) box.scrollTo?.({ left: from });
		else if (to > box.scrollLeft + box.clientWidth) box.scrollTo?.({ left: to - box.clientWidth });
	}, [selected, model]);
	const moons = new Map<number, number>();
	for (const index of order) if (entries[index]!.moon) moons.set(hostOf(model, index), (moons.get(hostOf(model, index)) ?? 0) + 1);
	const shown = order.filter(index => !entries[index]!.moon || hostOf(model, index) === open);
	return <nav className="orr-strip" aria-label="Bodies in order">
		<ol ref={list} onWheel={event => {
			if (!event.deltaX && list.current) list.current.scrollLeft += event.deltaY;
		}}>
			{shown.map(index => {
				const entry = entries[index]!;
				const more = index === open ? 0 : moons.get(index) ?? 0;
				return <li key={index} data-kind={entry.moon ? "moon" : entry.kind}>
					<button type="button" aria-current={index === selected || undefined} title={`${entry.fullName}: ${className(entry.body)}`} onClick={() => select(index)}>
						<Disc entry={entry} />
						<span className="orr-strip-name">{entry.name}</span>
						{more > 0 && <small>{more} {more === 1 ? "moon" : "moons"}</small>}
						{entry.stations.length > 0 && <span className="orr-strip-station"><span className="visually-hidden">Has a station</span></span>}
					</button>
				</li>;
			})}
		</ol>
	</nav>;
});

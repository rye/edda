/**
 * The flat map of a system. `map-layout.ts` says where everything is. The engine draws
 * the bodies if the browser can, between the lines and marks below and the buttons and
 * names above, so that the same bodies can move on from here onto their orbits.
 */
import {
	memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState,
	type CSSProperties, type KeyboardEvent, type PointerEvent, type RefObject,
} from "react";
import { ease } from "../explorer/camera";
import { StarField } from "../ui/art";
import { BodyArt } from "./disc";
import type { Engine, MapView } from "./engine";
import { bodyFacts, kindName, landable, landingText, lifeSigns, ringClass, surfacePorts } from "./facts";
import { css, ringColors } from "./looks";
import { chartOf, groundText, moreText, namesOn, spotAt, stepOn, type Chart, type MapBelt, type MapKey, type MapStation, type Named } from "./map-layout";
import { beyond, bringIn, closest, farthest, firstView, inArea, zoomAt, type Area, type Side } from "./map-view";
import { keyZoom, lightSeconds, stillMotion } from "./settings";
import { MapButtons } from "../explorer/toolbar";
import { useSystemTouch } from "./use-system-touch";
import { portKind, stationName } from "../places/names";
import { guessText, whereIs } from "../places/whereabouts";
import { StationIcon } from "./station-icon";
import type { Entry, SystemModel } from "./system";

/** The size of the canvas, and what panels cover of it. */
export type Frame = { width: number; height: number; above: number; below: number; right: number; /** The part of `below` that is there without a panel. */ low: number };
type Props = {
	moving?: boolean;
	buttons?: Parameters<typeof MapButtons>[0]["system"];
	model: SystemModel;
	selected: number;
	select: (index: number) => void;
	engine: RefObject<Engine | undefined>;
	/** Whether the engine draws the bodies. Undefined as long as nobody knows. */
	drawn?: boolean;
	frame: Frame;
	names: boolean;
	/** Zooming out of the system, as the logarithm of the factor. */
	zoomOut: (amount: number) => void;
	/** Whether the focus came without a key, so that nothing marks it. */
	quiet?: () => boolean;
};
type Pointed = { body: number } | { station: number } | { belt: number };

const glideMs = 420;
const panPixels = 60;
/** Half of the name of a pair on the screen, about. */
const pairHalf = { x: 20, y: 10 };
/** How far beside a body a finger still means it. */
const fingerReach = 22;
const margin = { side: 26, end: 18 };
const areaOf = ({ width, height, above, below, right, low }: Frame, covered = true): Area => ({
	left: margin.side, top: above + margin.end, right: width - margin.side - (covered ? right : 0), bottom: height - (covered ? below : low) - margin.end,
});

/** Rocks in no order, but always the same ones for a belt. */
function Rocks({ belt: { ring, x, y, wide, high, star }, down }: { belt: MapBelt; down: boolean }) {
	const paths = useMemo(() => {
		let seed = 7_919 * (ring.ordinal + 1) + 104_729 * (star + 1);
		const roll = () => (seed = seed * 16_807 % 2_147_483_647) / 2_147_483_647;
		return Array.from({ length: 3 }, (_, shade) => Array.from({ length: [46, 30, 16][shade]! }, () => {
			const along = roll() + roll() - 1, across = (roll() + roll() + roll() - 1.5) * (1 - 0.75 * along * along);
			const [px, py] = down ? [along * high, across * wide] : [across * wide, along * high];
			const size = 0.6 + (0.7 + shade * 0.55) * roll() * 1.5;
			const corners = Array.from({ length: 5 }, (_, corner) => {
				const angle = (corner + 0.7 * roll()) / 5 * 2 * Math.PI, reach = size * (0.65 + 0.6 * roll());
				return `${(px + reach * Math.cos(angle)).toFixed(1)} ${(py + reach * Math.sin(angle)).toFixed(1)}`;
			});
			return `M${corners.join("L")}Z`;
		}).join(""));
	}, [ring, star, wide, high, down]);
	const [dark, light] = ringColors(ring.class);
	return <g transform={`translate(${x} ${y})`}>
		<path d={paths[0]} fill={css(dark, 0.45)} /><path d={paths[1]} fill={css(dark, 0.85)} /><path d={paths[2]} fill={css(light, 0.95)} />
	</g>;
}

const leaf = "M0 9C-.5 3.5 3 .3 9 0 9.5 6 6 9.5 0 9ZM0 9 5.2 3.8";
/** An arc over a body of radius `r`. */
const arcOf = (r: number) => {
	const reach = r + 3.4, [dx, dy] = [reach * Math.sin(Math.PI * 0.3), reach * Math.cos(Math.PI * 0.3)];
	return `M${-dx} ${-dy}A${reach} ${reach} 0 0 1 ${dx} ${-dy}`;
};
/** Three towers with the middle one tallest. */
const towers = "M-3.6 1V-5M0 0V-7.8M3.6 1V-3.6";
/** A thin arc beside a body on which ships can land, with towers on it if there is a port. A leaf is for life. */
function Marks({ entry, x, y, r }: { entry: Entry; x: number; y: number; r: number }) {
	const lands = landable(entry), lives = lifeSigns(entry);
	const reach = r + 3.4;
	return <>
		{lands && <g transform={`translate(${x} ${y})`}>
			<path className="orr-lands" d={arcOf(r)} />
			{surfacePorts(entry).length > 0 && <path className="orr-lands orr-ports" d={towers} style={{ "--at": `${-reach}px`, "--least": Math.min(3, r / 14) } as CSSProperties} />}
		</g>}
		{lives && <path className="orr-lives" d={leaf} transform={`translate(${x - reach * 0.72 - 9} ${y + reach * 0.66})`} />}
	</>;
}

/** What is below the bodies. */
const Under = memo(function Under({ chart, model, art }: { chart: Chart; model: SystemModel; art: boolean }) {
	return <>
		{chart.links.map(({ kind, points }, index) => <path key={index} className={kind === "pair" ? "orr-map-pair" : "orr-map-line"} d={`M${points.map(({ x, y }) => `${x.toFixed(1)} ${y.toFixed(1)}`).join("L")}`} />)}
		{chart.belts.map(belt => <Rocks key={`${belt.star} ${belt.ring.ordinal}`} belt={belt} down={chart.down} />)}
		{chart.stations.map(({ station, rest, ground, x, y, r }) => <StationIcon key={station.id} station={station} more={ground ? 0 : rest.length && rest.length + 1} x={x - r} y={y - r} width={r * 2} height={r * 2} />)}
		{[...chart.bodies.values()].map(({ index, x, y, r }) => <Marks key={index} entry={model.entries[index]!} x={x} y={y} r={r} />)}
		{art && [...chart.bodies.values()].sort((a, b) => b.r - a.r).map(({ index, x, y, r }) => <BodyArt key={index} entry={model.entries[index]!} x={x} y={y} r={r} glow={2.2} />)}
	</>;
});

/** What a body is, for those who can't see where it is. */
function described(model: SystemModel, index: number) {
	const entry = model.entries[index]!;
	const { parent } = model.orrery.nodes[index]!;
	const host = parent >= 0 ? model.entries[parent]! : undefined;
	const partner = host?.pair?.find(one => one !== index);
	return [
		entry.fullName, kindName(model, index),
		host?.pair?.includes(index) ? `circles a barycenter with ${model.entries[partner!]!.name}` : host?.kind === "barycenter" && !host.pair ? "circles others with its partner" : host ? `orbits ${host.name}` : entry.kind === "star" || entry.pair ? undefined : "nobody has reported what it orbits",
		landingText(entry)?.toLowerCase(), lifeSigns(entry) && "signs of life",
		...([["space", "in space"], ["ground", "on the surface"], [undefined, "ports"]] as const).map(([where, title]) => {
			const some = entry.stations.filter(station => whereIs(station) === where);
			return some.length > 0 && `${title}: ${listed(some.map(station => `${stationName(station)}${station.guess === "at" ? " (worked out)" : station.guess ? " (worked out, here or at a moon)" : ""}`), 7).join(", ")}`;
		}),
	].filter(Boolean).join(", ");
}

const Buttons = memo(function Buttons({ chart, model, selected, tab, all }: { chart: Chart; model: SystemModel; selected: number; tab: number; all: boolean }) {
	return <>{model.order.map(index => {
		const body = chart.bodies.get(index);
		if (!body) return null;
		const { x, y, r, halfX, halfY, level } = body;
		return <button key={index} type="button" className="orr-spot" data-index={index} data-level={level} data-kind={model.entries[index]!.kind} aria-pressed={index === selected} aria-label={described(model, index)}
			tabIndex={index === tab ? 0 : -1} style={{ left: x, top: y, "--r": `${r}px`, "--hx": `${halfX}px`, "--hy": `${halfY}px` } as CSSProperties}>
			<span className="orr-spot-name" aria-hidden="true">{model.entries[index]!.name}</span>
		</button>;
	})}
		{[...chart.pairs.values()].map(({ index, x, y }) => <button key={index} type="button" className="orr-spot-pair" data-index={index} aria-pressed={index === selected} aria-label={described(model, index)}
			tabIndex={index === tab ? 0 : -1} style={{ left: x, top: y }}><span aria-hidden="true">{model.entries[index]!.name}</span></button>)}
		{chart.stations.map(({ station, rest, ground, side, x, y, r }, place) => <span key={station.id} className="orr-spot orr-spot-station" data-station={place} style={{ left: x, top: y, "--r": `${r}px`, "--hx": `${r}px`, "--hy": `${r}px` } as CSSProperties}>
			{(all || ground) && <span className="orr-spot-name" data-side={side}>{ground ? groundText(rest.length + 1) : rest.length ? moreText([station, ...rest]) : stationName(station)}</span>}
		</span>)}
		{chart.belts.map(({ x, y, wide, high }, place) => <span key={place} className="orr-spot-belt" data-belt={place} style={{ left: x, top: y, width: chart.down ? high * 2 : wide, height: chart.down ? wide : high * 2 }} />)}
		{chart.notes.map(({ text, x, y }) => <span key={text} className="orr-map-note" data-down={chart.down || undefined} style={{ left: x, top: y }}>{text}</span>)}
	</>;
});

const quick = (entry: Entry) => [
	entry.body.arrival_ls ? lightSeconds(entry.body.arrival_ls) : undefined, entry.body.gravity_g ? `${entry.body.gravity_g.toFixed(2)} g` : undefined,
	landingText(entry), lifeSigns(entry) ? "Signs of life" : undefined,
].filter(Boolean).join(" · ");
const listed = (names: readonly string[], most = 5) => names.length > most + 1 ? [...names.slice(0, most), `and ${names.length - most} more`] : names;

function Card({ model, chart, pointed }: { model: SystemModel; chart: Chart; pointed: Pointed }) {
	if ("station" in pointed) {
		const { station, rest }: MapStation = chart.stations[pointed.station]!;
		if (rest.length) return <>{listed([station, ...rest].map(stationName), 9).map((name, place) => <span key={place}>{name}</span>)}</>;
		return <><strong>{stationName(station)}</strong><span>{portKind(station)}</span>{station.guess && <small>{guessText(station.guess)}</small>}</>;
	}
	if ("belt" in pointed) return <strong>{ringClass(chart.belts[pointed.belt]!.ring)} belt</strong>;
	const entry = model.entries[pointed.body]!;
	const facts = entry.pair ? bodyFacts(model, pointed.body).filter(({ label }) => label === "Average distance" || label === "Period").map(({ label, value }) => `${label}: ${value}`).join(" · ") : quick(entry);
	return <><strong>{entry.fullName}</strong><span>{kindName(model, pointed.body)}</span>{facts && <small>{facts}</small>}
		{entry.stations.slice(0, entry.stations.length > 6 ? 5 : 6).map(station => <small key={station.id} className="orr-card-station"><StationIcon station={station} />{stationName(station)}</small>)}
		{entry.stations.length > 6 && <small className="orr-card-station">and {entry.stations.length - 5} more</small>}</>;
}

export function SystemMap({ moving, buttons, model, selected, select, engine, drawn, frame, names, zoomOut, quiet }: Props) {
	const { width, height, above, below, low } = frame;
	const chart = useMemo(() => {
		const area = areaOf({ width, height, above, below: low, right: 0, low });
		return chartOf(model, Math.max(200, area.right - area.left), Math.max(200, area.bottom - area.top), names);
	}, [model, width, height, above, low, names]);
	const under = useRef<SVGGElement>(null);
	const over = useRef<HTMLDivElement>(null);
	const card = useRef<HTMLDivElement>(null);
	const box = useRef<HTMLDivElement>(null);
	const [pointed, setPointed] = useState<Pointed>();
	const [focused, setFocused] = useState(-1);
	const [limit, setLimit] = useState(0);
	const [edges, setEdges] = useState<Record<Side, number>>({ left: 0, right: 0, top: 0, bottom: 0 });
	const at = useRef({ view: { x: 0, y: 0, zoom: 1 } as MapView, frame: 0, named: NaN, chart: undefined as Chart | undefined, names: [] as (Named & { button: HTMLElement })[] });
	const latest = useRef({ chart, frame, zoomOut });
	latest.current = { chart, frame, zoomOut };

	/** Shows a view everywhere at once. */
	const show = useCallback((view: MapView, now?: number) => {
		const { current } = at;
		const { chart, frame } = latest.current;
		current.view = view;
		setLimit(view.zoom >= closest ? 1 : view.zoom <= farthest(chart, areaOf(frame)) * 1.001 ? -1 : 0);
		const { x, y, zoom } = view;
		under.current?.setAttribute("transform", `translate(${x} ${y}) scale(${zoom})`);
		under.current?.style.setProperty("--zoom", String(zoom));
		const layer = over.current;
		if (layer) {
			layer.style.transform = `translate(${x}px, ${y}px) scale(${zoom})`;
			layer.style.setProperty("--zoom", String(zoom));
			if (current.named !== zoom || current.chart !== chart) {
				const found = namesOn(chart, zoom, index => model.entries[index]!.name === model.name ? "" : model.entries[index]!.name);
				current.names = [];
				for (const button of layer.querySelectorAll<HTMLElement>(".orr-spot[data-index]")) {
					const { index, level } = button.dataset;
					const named = found.get(Number(index)), side = named?.side;
					button.toggleAttribute("data-named", !!named);
					if (named) current.names.push({ ...named, button });
					(button.firstElementChild as HTMLElement).dataset.side = side ?? ((Number(level) % 2 === 0) !== chart.down ? "above" : level === "0" ? "left" : "right");
				}
				[current.named, current.chart] = [zoom, chart];
			}
			// A name that the edge of the screen cuts could be read as another one.
			for (const { button, from, to } of current.names) button.toggleAttribute("data-cut", from + x < 0 || to + x > frame.width);
		}
		engine.current?.setMap(chart, view, now);
		const next = beyond(chart, areaOf(frame), view);
		setEdges(before => (Object.keys(next) as Side[]).every(side => next[side] === before[side]) ? before : next);
	}, [engine, model]);
	const zoomGoal = useRef<MapView | undefined>(undefined);
	const halt = () => {
		zoomGoal.current = undefined;
		window.cancelAnimationFrame(at.current.frame);
		at.current.frame = 0;
	};
	const glide = useCallback((to: MapView) => {
		touch.stop();
		halt();
		if (stillMotion()) return show(to);
		const from = at.current.view, start = performance.now();
		const by = Math.log(to.zoom / from.zoom);
		const step = (now: number) => {
			const share = Math.min(1, Math.max(0, now - start) / glideMs), eased = ease(share);
			at.current.frame = share < 1 ? window.requestAnimationFrame(step) : 0;
			if (share >= 1) zoomGoal.current = undefined;
			show(share >= 1 ? to : { x: from.x + (to.x - from.x) * eased, y: from.y + (to.y - from.y) * eased, zoom: from.zoom * Math.exp(by * eased) }, now);
		};
		at.current.frame = window.requestAnimationFrame(step);
	}, [show]);
	useEffect(() => halt, []);

	useLayoutEffect(() => {
		halt();
		show(firstView(chart, areaOf(latest.current.frame, false)));
	}, [chart, show, drawn]);
	// The selected body stays clear of the panel that tells about it.
	const { right } = frame;
	useEffect(() => {
		const body = spotAt(chart, selected);
		if (body) glide(bringIn(chart, areaOf(latest.current.frame), at.current.view, body));
		else show(inArea(chart, areaOf(latest.current.frame), at.current.view));
	}, [chart, selected, right, below, drawn, glide, show]);

	const zoomBy = useCallback((amount: number, pixel?: { x: number; y: number }, smooth = false) => {
		const { chart, frame, zoomOut } = latest.current;
		const area = areaOf(frame);
		const view = smooth && zoomGoal.current ? zoomGoal.current : at.current.view;
		if (amount < 0 && view.zoom <= farthest(chart, area) * 1.001) return zoomOut(amount);
		const next = zoomAt(chart, area, view, Math.exp(amount), pixel ?? { x: (area.left + area.right) / 2, y: (area.top + area.bottom) / 2 });
		if (smooth) {
			glide(next);
			if (at.current.frame) zoomGoal.current = next;
		}
		else halt(), show(next);
	}, [glide, show]);
	const panBy = (x: number, y: number, smooth = false) => {
		const { chart, frame } = latest.current;
		const { view } = at.current;
		const next = inArea(chart, areaOf(frame), { ...view, x: view.x + x, y: view.y + y });
		if (smooth) glide(next);
		else halt(), show(next);
	};
	const touch = useSystemTouch(true, ({ from, to, factor }) => {
		if (moving) return zoomOut(Math.log(factor));
		panBy(to.x - from.x, to.y - from.y);
		if (factor !== 1) zoomBy(Math.log(factor), to);
	});
	const pixelOf = (event: { clientX: number; clientY: number }) => {
		const rect = box.current!.getBoundingClientRect();
		return { x: event.clientX - rect.left, y: event.clientY - rect.top };
	};
	useEffect(() => {
		const element = box.current!;
		const wheel = (event: WheelEvent) => {
			touch.stop();
			event.preventDefault();
			const scale = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? 400 : 1;
			if (event.shiftKey || Math.abs(event.deltaX) > Math.abs(event.deltaY)) panBy(-(event.deltaX || event.deltaY) * scale, 0);
			else zoomBy(-event.deltaY * scale * 0.0015, pixelOf(event));
		};
		element.addEventListener("wheel", wheel, { passive: false });
		return () => element.removeEventListener("wheel", wheel);
	}, [zoomBy]);

	const pointers = useRef(new Map<number, { x: number; y: number }>());
	const drag = useRef({ moved: false, x: 0, y: 0 });
	const onPointerMove = (event: PointerEvent<HTMLDivElement>) => {
		if (touch.input.has(event.pointerId)) return touch.move(event);
		const before = pointers.current.get(event.pointerId);
		if (!before) return;
		const now = pixelOf(event);
		if (!drag.current.moved) {
			if (Math.hypot(now.x - drag.current.x, now.y - drag.current.y) <= 5) return;
			drag.current.moved = true;
			setPointed(undefined);
			event.currentTarget.setPointerCapture?.(event.pointerId);
		}
		pointers.current.set(event.pointerId, now);
		panBy(now.x - before.x, now.y - before.y);
	};
	const pointerEnd = (event: PointerEvent) => {
		if (touch.input.has(event.pointerId)) {
			if (!touch.end(event)) drag.current.moved = true;
		} else pointers.current.delete(event.pointerId);
	};
	const spotOf = (target: EventTarget | null): Pointed | undefined => {
		const { index, station, belt } = (target as HTMLElement | null)?.closest<HTMLElement>("[data-index], [data-station], [data-belt]")?.dataset ?? {};
		return index !== undefined ? { body: Number(index) } : station !== undefined ? { station: Number(station) } : belt !== undefined ? { belt: Number(belt) } : undefined;
	};
	/** The press that a focus and a click belong to. The browser may send both long after the finger is gone. */
	const press = useRef<{ /** What a finger meant when it went down. */ body?: Pointed }>(undefined);
	useEffect(() => {
		const key = () => { press.current = undefined; };
		window.addEventListener("keydown", key, true);
		return () => window.removeEventListener("keydown", key, true);
	}, []);
	/** What had the focus when the window lost it. The window gives it back just before the press that brings it to the front. */
	const kept = useRef<EventTarget>(undefined);
	// The buttons are as small as what they are for, and a finger is not that exact.
	const closeTo = (pixel: { x: number; y: number }): Pointed | undefined => {
		const { x, y, zoom } = at.current.view;
		const [nearest] = [...chart.bodies.values()].map(body => ({ body: body.index, away: Math.hypot(body.x * zoom + x - pixel.x, body.y * zoom + y - pixel.y) - body.r * zoom })).sort((a, b) => a.away - b.away);
		const [pair] = [...chart.pairs.values()].map(one => ({
			body: one.index, away: Math.hypot(Math.max(0, Math.abs(one.x * zoom + x - pixel.x) - pairHalf.x), Math.max(0, Math.abs(one.y * zoom + y - pixel.y) - pairHalf.y)),
		})).sort((a, b) => a.away - b.away);
		const meant = pair && (!nearest || pair.away < nearest.away) ? pair : nearest;
		return meant && meant.away <= fingerReach ? { body: meant.body } : undefined;
	};
	const pointAt = (next: Pointed | undefined) => setPointed(before => JSON.stringify(before) === JSON.stringify(next) ? before : next);
	const onKeyDown = (event: KeyboardEvent) => {
		touch.stop();
		if (event.altKey || event.ctrlKey || event.metaKey) return;
		const { key } = event;
		const zoom = key === "+" || key === "=" ? keyZoom : key === "-" || key === "−" || key === "_" ? -keyZoom : 0;
		if (zoom) zoomBy(zoom, undefined, at.current.view.zoom > farthest(chart, areaOf(frame)) * 1.001);
		else if (key === "0") glide(firstView(chart, areaOf(frame, false)));
		else if (key.startsWith("Arrow")) {
			const from = spotOf(event.target);
			if (event.shiftKey || !from || !("body" in from)) {
				panBy(key === "ArrowLeft" ? panPixels : key === "ArrowRight" ? -panPixels : 0, key === "ArrowUp" ? panPixels : key === "ArrowDown" ? -panPixels : 0, true);
			} else {
				const next = stepOn(chart, from.body, key as MapKey);
				if (next >= 0) over.current?.querySelector<HTMLElement>(`[data-index="${next}"]`)?.focus({ preventScroll: true });
			}
		} else return;
		event.preventDefault();
		event.stopPropagation();
	};

	// The card goes where there is room for it.
	useLayoutEffect(() => {
		const element = card.current;
		if (!element || !pointed) return;
		const spot = "body" in pointed ? spotAt(chart, pointed.body) : "station" in pointed ? chart.stations[pointed.station] : chart.belts[pointed.belt];
		if (!spot) return;
		const { view } = at.current;
		const area = areaOf(frame);
		const [halfX, halfY] = "halfX" in spot ? [spot.halfX, spot.halfY] : "r" in spot ? [spot.r, spot.r] : chart.down ? [spot.high, spot.wide] : [spot.wide, 0];
		const [x, y] = [spot.x * view.zoom + view.x, spot.y * view.zoom + view.y];
		const [reachX, reachY] = [Math.min(halfX * view.zoom, area.right / 3) + 14, Math.min(halfY * view.zoom, area.bottom / 3) + 14];
		const { offsetWidth, offsetHeight } = element;
		const right = x + reachX + offsetWidth <= area.right;
		element.style.left = `${right ? x + reachX : Math.max(area.left, x - reachX - offsetWidth)}px`;
		element.style.top = `${Math.min(area.bottom - offsetHeight, Math.max(area.top, right || x - reachX - offsetWidth >= area.left ? y - offsetHeight / 2 : y + reachY))}px`;
	});

	const tab = spotAt(chart, focused) ? focused : spotAt(chart, selected) ? selected : model.order[0]!;
	const page = (side: Side) => panBy(side === "left" ? width * 0.7 : side === "right" ? -width * 0.7 : 0, side === "top" ? height * 0.55 : side === "bottom" ? -height * 0.55 : 0, true);
	return <>
		<div className="orr-map-ground" aria-hidden="true">
			<StarField className="orr-map-sky" seed={model.name} />
			<svg className="orr-map-under"><g ref={under}><Under chart={chart} model={model} art={drawn === false} /></g></svg>
		</div>
		<div ref={box} className="orr-map" role="group" aria-label="Flat map" aria-describedby="orr-map-help" onKeyDown={onKeyDown}
			onPointerDown={event => {
				// A mouse that comes down was up. The window may have missed that, such as behind the menu of the browser.
				if (event.pointerType === "mouse") pointers.current.clear();
				if (!pointers.current.size && !touch.input.active) {
					press.current = undefined;
					drag.current.moved = false;
				}
				if (event.button !== 0 || (event.target as HTMLElement).closest(".orr-map-more")) return;
				const pixel = pixelOf(event);
				if (!pointers.current.size && !touch.input.active) {
					drag.current = { moved: false, ...pixel };
					press.current = { body: event.pointerType === "touch" || event.pointerType === "pen" ? closeTo(pixel) : undefined };
				}
				if (event.pointerType === "touch" || event.pointerType === "pen") {
					halt();
					setPointed(undefined);
					// Preserve the original click target and capture owner for the return pinch.
					(event.target as Element).setPointerCapture?.(event.pointerId);
					return touch.down(event);
				}
				touch.stop();
				pointers.current.set(event.pointerId, pixel);
			}}
			onPointerMove={onPointerMove} onPointerUp={pointerEnd} onPointerCancel={pointerEnd} onLostPointerCapture={pointerEnd}
			onPointerOver={event => { if (event.pointerType === "mouse" && !pointers.current.size) pointAt(spotOf(event.target)); }}
			onPointerLeave={event => { if (event.pointerType === "mouse") pointAt(undefined); }}
			onFocus={event => {
				const spot = spotOf(event.target);
				if (!spot || !("body" in spot)) return;
				setFocused(spot.body);
				if (event.target.matches(":focus-visible") && !quiet?.()) pointAt(spot);
				// A press goes to what is already in sight, which must not move away before the click.
				if (press.current || kept.current === event.target) return void (kept.current = undefined);
				// At once, so that what has the focus is never out of sight.
				halt();
				show(bringIn(chart, areaOf(frame), at.current.view, spotAt(chart, spot.body)!));
				// The map can be a part of a page, which scrolled to where the body was before.
				event.target.scrollIntoView?.({ block: "nearest", inline: "nearest" });
			}}
			onBlur={event => {
				kept.current = document.activeElement === event.target ? event.target : undefined;
				pointAt(undefined);
			}}
			onClickCapture={event => { if (drag.current.moved && event.detail) event.stopPropagation(); }}
			onClick={event => {
				const spot = press.current?.body ?? spotOf(event.target);
				press.current = undefined;
				const index = !spot ? -1 : "body" in spot ? spot.body : "station" in spot ? chart.stations[spot.station]!.host : chart.belts[spot.belt]!.star;
				if (index >= 0 && (model.entries[index]!.kind !== "barycenter" || model.entries[index]!.pair)) select(index);
			}}
			onDoubleClick={event => { if (!spotOf(event.target)) glide(firstView(chart, areaOf(frame, false))); }}>
			<p id="orr-map-help" className="visually-hidden">Drag to pan, flick to glide and pinch to zoom. Arrow keys go along the lines from body to body. Enter tells more about one. Plus and minus zoom, 0 shows the whole system.</p>
			<div ref={over} className="orr-map-over"><Buttons chart={chart} model={model} selected={selected} tab={tab} all={names} /></div>
			{(["left", "right", "top", "bottom"] as const).map(side => edges[side] > 0 && <button key={side} type="button" className="orr-map-more" data-side={side} style={side === "top" ? { top: above } : side === "bottom" ? { bottom: below } : side === "right" ? { right: frame.right, bottom: buttons ? Math.max(height * 0.2, buttons.below + 70) : undefined } : undefined}
				aria-label={`${edges[side]} more ${side === "left" || side === "right" ? `to the ${side}` : side === "top" ? "above" : "below"}`} onClick={() => page(side)}>
				<svg viewBox="0 0 10 10" aria-hidden="true"><path d="M3 1l4 4-4 4" /></svg><span>{edges[side]} more</span>
			</button>)}
		</div>
		{pointed && <div ref={card} className="orr-card" aria-hidden="true"><Card model={model} chart={chart} pointed={pointed} /></div>}
		{buttons && <MapButtons system={{ ...buttons, limits: { "+": limit === 1, "-": buttons.embedded && limit === -1 } }} step={key => {
			touch.stop();
			zoomBy(key === "+" ? keyZoom : -keyZoom, undefined, limit !== -1);
		}} />}
	</>;
}

/** What the marks on the map mean. */
export function MapLegend() {
	const station = (type: string, guess?: "at") => <StationIcon station={{ id: type, type, guess }} />;
	const drawing = (content: React.ReactNode) => <svg viewBox="0 0 32 20" aria-hidden="true">{content}</svg>;
	const root = useRef<HTMLElement>(null);
	// On a phone the end of a page can be below the screen.
	useEffect(() => root.current?.scrollIntoView?.({ block: "nearest" }), []);
	return <section ref={root} className="orr-legend" aria-label="What the marks mean">
		<ul>
			<li>{drawing(<g transform="translate(18 12)"><circle r="4.5" className="orr-legend-body" /><path className="orr-lands" d={arcOf(4.5)} /></g>)}Ships can land</li>
			<li>{drawing(<g transform="translate(18 13)"><circle r="4.5" className="orr-legend-body" /><path className="orr-lands" d={arcOf(4.5)} /><path className="orr-lands" d={towers} transform="translate(0 -7.9)" /></g>)}Ships can land, with a port or settlement</li>
			<li>{drawing(<path className="orr-lives" d={leaf} transform="translate(11 5)" />)}Signs of life</li>
			<li>{drawing(<><path className="orr-map-pair" d="M8 14V5H24V14" /><circle cx="8" cy="15" r="3" className="orr-legend-body" /><circle cx="24" cy="15" r="3" className="orr-legend-body" /></>)}Circle the same barycenter</li>
			<li>{station("coriolis")}Starport</li><li>{station("outpost")}Outpost</li><li>{station("settlement")}On the surface</li><li>{station("mega_ship")}Ship or carrier</li><li>{station("")}Kind unknown</li>
			<li>{station("coriolis", "at")}Place worked out, not reported</li>
		</ul>
		<p>Planets are in order of distance, and larger ones are drawn larger. Nothing is to scale. Where a mark is missing, it can also be that nobody has reported it.</p>
	</section>;
}

import { useEffect, useRef, useState, type Dispatch, type SetStateAction } from "react";
import type { Toggle } from "../explorer/toolbar";
import { Menu, MenuItem } from "../ui";
import type { Engine, Report } from "./engine";
import { exactTime, fromNow, howLong } from "./facts";
import { lightSeconds, speeds, type Clock, type Options, type Scale, type View } from "./settings";
import { oldPlaces, type SystemModel } from "./system";

/** Takes the reports of the engine without drawing anything else again. */
export type Listen = (listener: (report: Report) => void) => () => void;

export function ViewSwitch({ view, setView, noOrrery }: { view: View; setView: (view: View) => void; noOrrery?: string }) {
	return <div className="orr-segments" role="group" aria-label="View">
		<button type="button" aria-pressed={view === "orrery"} disabled={!!noOrrery} title={noOrrery ?? "Orbits in three dimensions"} onClick={() => setView("orrery")}>Orrery</button>
		<button type="button" aria-pressed={view === "map"} title="What orbits what, in a flat map" onClick={() => setView("map")}>Map</button>
	</div>;
}

const scales = [
	["true", "To scale", "Real distances and real sizes. Dots mark bodies too small to see."],
	["larger", "Larger bodies", "Real distances. Bodies are drawn larger until you are close."],
	["compressed", "Compressed", "Moves everything closer together, so that you can see all of it."],
] as const;
const marks = [
	["names", "Names", "Names of the bodies."], ["grid", "Grid", "The plane of reference."], ["stalks", "Height lines", "How far above or below the plane each body is."],
] as const;

/** The options in a line, and in a menu where there is no room for that. */
export function ViewOptions({ options, setOptions, mapButtons }: { mapButtons: Toggle; options: Options; setOptions: Dispatch<SetStateAction<Options>> }) {
	const set = (change: Partial<Options>) => setOptions(before => ({ ...before, ...change }));
	return <>
		<div className="orr-options">
			<div className="orr-segments" role="group" aria-label="Scale">
				{scales.map(([scale, label, title]) =>
					<button key={scale} type="button" aria-pressed={options.scale === scale} title={title} onClick={() => set({ scale })}>{label}</button>)}
			</div>
			<div className="orr-toggles" role="group" aria-label="Show">
				<button type="button" aria-pressed={mapButtons.on} onClick={mapButtons.toggle}>Map buttons</button>
				{marks.map(([key, label, title]) => <button key={key} type="button" aria-pressed={options[key]} title={title} onClick={() => set({ [key]: !options[key] })}>{label}</button>)}
			</div>
		</div>
		<Menu className="orr-more" icon="sliders-horizontal" label="Options">
			<div role="group" aria-label="Scale">
				{scales.map(([scale, label, note]) => <MenuItem key={scale} pressed={options.scale === scale} note={note} onClick={() => set({ scale })}>{label}</MenuItem>)}
			</div>
			<h3>Show</h3>
			<MenuItem pressed={mapButtons.on} stay onClick={mapButtons.toggle}>Map buttons</MenuItem>
			{marks.map(([key, label, note]) => <MenuItem key={key} pressed={options[key]} note={key === "names" ? undefined : note} stay onClick={() => set({ [key]: !options[key] })}>{label}</MenuItem>)}
		</Menu>
	</>;
}

const dated = new Intl.DateTimeFormat("en-US", { day: "numeric", month: "short", year: "numeric" });
/** Closer than this to the real time, it is the real time. */
const nowMs = 3_000;

export function TimeBar({ engine, listen }: { engine: Engine; listen: Listen }) {
	const [clock, setClock] = useState<Clock>(() => ({ time: Date.now(), rate: 1, playing: true }));
	const [estimated, setEstimated] = useState(false);
	useEffect(() => listen(({ clock: next, estimated }) => {
		setEstimated(estimated);
		setClock(before => before.playing === next.playing && before.rate === next.rate && Math.abs(before.time - next.time) < 500 ? before : next);
	}), [listen]);
	const live = clock.playing && clock.rate === 1 && Math.abs(clock.time - Date.now()) < nowMs;
	const change = (next: Partial<Clock>) => {
		engine.setClock(next);
		setClock(before => ({ ...before, ...next }));
	};
	return <div className="orr-time" role="group" aria-label="Time">
		<button type="button" aria-pressed={live} onClick={() => change({ time: Date.now(), rate: 1, playing: true })}>Now</button>
		<button type="button" className="orr-play" aria-label={clock.playing ? "Pause" : "Play"} onClick={() => change({ playing: !clock.playing })}>
			<svg viewBox="0 0 12 12" aria-hidden="true">{clock.playing ? <path d="M2 1h3v10H2zM7 1h3v10H7z" /> : <path d="M2.5 1 11 6l-8.5 5z" />}</svg>
		</button>
		<select aria-label="Speed" value={clock.rate} onChange={event => change({ rate: Number(event.target.value), playing: true })}>
			{speeds.map(({ rate, name }) => <option key={rate} value={rate}>{name}</option>)}
		</select>
		<span className="orr-date" data-live={live || undefined} title={exactTime(clock.time)}>
			{live ? "Where everything is now" : <>{dated.format(clock.time)} <small>{fromNow(clock.time)}</small></>}
		</span>
		{estimated && <span className="orr-estimated"><span aria-hidden="true">≈</span><span className="visually-hidden">The sign for approximately</span> marks places estimated from older scans</span>}
	</div>;
}

/** What the picture leaves out: how distances and sizes are drawn, and how old the places are. */
export function ScaleNote({ model, engine, scale, grid, listen }: { model: SystemModel; engine: Engine; scale: Scale; grid: boolean; listen: Listen }) {
	const [cell, setCell] = useState(0);
	const [real, setReal] = useState(false);
	const [outside, setOutside] = useState(0);
	const [old, setOld] = useState<string>();
	useEffect(() => listen(report => {
		setCell(report.cell);
		setReal(report.real);
		setOutside(report.outside);
		const days = oldPlaces(model, report.clock.time);
		setOld(days === undefined ? undefined : howLong(days));
	}), [listen, model]);
	return <div className="orr-scale">
		<button type="button" hidden={!outside} className="orr-outside" onClick={() => engine.visit(-1)}>{outside} farther out <span aria-hidden="true">·</span> Show all</button>
		<p>
			{scale === "compressed" ? "Distances and sizes are compressed." : real ? "To scale." : scale === "true" ? "To scale. Dots mark bodies too small to see." : "Distances are to scale. Bodies are drawn larger."}
			{scale !== "compressed" && grid && cell > 0 && <span className="orr-cell"> Bright grid lines are {lightSeconds(cell)} apart.</span>}
			{old && <span className="orr-old"> The scans are up to {old} away from this time.</span>}
		</p>
	</div>;
}

const lightYears = new Intl.NumberFormat("en-US", { maximumSignificantDigits: 2 });
/** The bar that says how long something in the middle is. It changes with every picture, so React stays out of it. */
export function ScaleBar({ listen }: { listen: Listen }) {
	const root = useRef<HTMLParagraphElement>(null);
	useEffect(() => listen(({ bar }) => {
		const { current } = root;
		if (!current) return;
		current.hidden = !bar;
		if (!bar) return;
		const words = bar.unit === "ly" ? `${lightYears.format(bar.value)} ly` : lightSeconds(bar.value);
		if (current.lastChild!.textContent !== words) current.lastChild!.textContent = words;
		(current.firstChild as HTMLElement).style.width = `${bar.pixels.toFixed(1)}px`;
	}), [listen]);
	return <p ref={root} className="orr-measure" hidden><span aria-hidden="true" /><b /></p>;
}

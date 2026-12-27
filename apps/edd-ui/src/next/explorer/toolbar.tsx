// The bar above the galaxy map. What people use all the time is in view, and the
// rest is in three menus, which a finger and the Tab key reach alike.
import { useEffect, useRef, useState, type RefObject } from "react";
import { FindBar } from "../find/find-bar";
import { Button, Icon, Menu, MenuFold, MenuItem, MenuLink, type IconName } from "../ui";
import { minPitch, maxPitch, minDistance, maxDistance, type Camera, type Mode, type Vec3 } from "./camera";
import { commanderPlace, unavailableText, type CommanderLocation } from "./commander";
import type { MapAudio } from "./audio/controls";
import { landmarks } from "./overlay";
import type { AgeStep } from "./region";
import type { FrameMode } from "./splat";
import styles from "./toolbar.module.css";

/** What the hue can show, with what each one means. */
const colorModes: readonly (readonly [FrameMode, string, string])[] = [
	["realistic", "Realistic", "Systems as points on a dark ground, with a faint haze where they are too many to tell apart."],
	["density", "Density", "One hue. Brightness shows how many systems are known per square light year."],
	["age", "Last seen", "Hue shows how long ago systems were last seen, from yellow for recently to purple for long ago. Brightness shows how many there are."],
	["stale", "Stale share", "Hue shows the share of systems not seen within the chosen time, from yellow for none to purple for all. Brightness shows how many there are."],
	["potential", "Exploration potential", "Stars that nobody has shared a scan of. Brightness shows how many there are, and yellow that most of the known stars there have none."],
];

export interface Toggle { on: boolean; toggle: () => void }

const stepsByKey = [
	["+", "Zoom in", "plus"], ["-", "Zoom out", "minus"],
	["q", "Turn left", "left"], ["e", "Turn right", "right"],
	["r", "Toward overhead", "chevron-up"], ["v", "Toward horizon", "chevron-down"],
] as const;

/** A choice that this browser keeps. */
export function useRemembered(name: string, first: boolean): Toggle {
	const key = `eddington.explorer.${name}`;
	const [on, set] = useState(() => {
		try { return (window.localStorage.getItem(key) ?? String(first)) === "true"; } catch { return first; }
	});
	return { on, toggle: () => {
		set(!on);
		try { window.localStorage.setItem(key, String(!on)); } catch { /* Keep the in-memory choice. */ }
	} };
}

export const useMapButtons = () => useRemembered("mapButtons", false);
/** `shown` is the switch for all that explains the map: the legend, the scale, the position and the date. */
export const useLegendParts = () => ({ shown: useRemembered("legend", true), folded: useRemembered("legendFolded", false) });

export type ButtonLimits = { "+"?: boolean; "-"?: boolean; r?: boolean; v?: boolean };
type ButtonView = { camera: Camera; enter?: boolean; system?: never } | {
	camera?: never; enter?: never;
	system: { flat: boolean; right: number; below: number; compact: boolean; embedded: boolean; limits?: ButtonLimits };
};

export function MapButtons({ camera, system, step, enter }: ButtonView & { step: (key: string) => void }) {
	const pitch = Math.abs(camera?.pitch ?? 0);
	const limits: ButtonLimits = camera ? { "+": !enter && camera.distance <= minDistance, "-": camera.distance >= maxDistance,
		r: pitch >= maxPitch, v: pitch <= minPitch } : system.limits ?? {};
	const flat = system ? system.flat : camera.mode === "2d";
	return <div className={styles.camera} data-map-controls="" role="group" aria-label="Move the map" data-compact={system?.compact || undefined}
		style={system && { right: system.right + 12, bottom: system.below + 10, zIndex: 2 }}>
		{stepsByKey.slice(0, flat ? 2 : 6).map(([key, label, icon]) => {
			const under = camera && camera.pitch < 0;
			const action = under && key === "r" ? "v" : under && key === "v" ? "r" : key;
			return <CameraButton key={key} label={label} icon={icon} disabled={key !== "q" && key !== "e" && !!limits[key]} step={() => step(action)} />;
		})}
	</div>;
}

function CameraButton({ label, icon, step, disabled }: {
	label: string; icon: IconName | "left" | "right"; step: () => void; disabled: boolean;
}) {
	const timer = useRef(0);
	const suppress = useRef<number | null>(null);
	const stop = () => window.clearTimeout(timer.current);
	useEffect(() => {
		window.addEventListener("blur", stop);
		return () => {
			stop();
			window.removeEventListener("blur", stop);
		};
	}, []);
	return <Button aria-disabled={disabled} aria-label={label} title={label} onPointerDown={event => {
		if (disabled || event.button !== 0 || !event.isPrimary) return;
		stop();
		suppress.current = null;
		const button = event.currentTarget;
		button.setPointerCapture?.(event.pointerId);
		const repeat = () => {
			if (!button.isConnected || button.getAttribute("aria-disabled") === "true") return;
			suppress.current = event.pointerId;
			step();
			timer.current = window.setTimeout(repeat, 160);
		};
		timer.current = window.setTimeout(repeat, 380);
	}} onPointerMove={event => {
		if (!event.buttons) return;
		const rect = event.currentTarget.getBoundingClientRect();
		if (event.clientX < rect.left || event.clientX >= rect.right || event.clientY < rect.top || event.clientY >= rect.bottom) {
			stop();
			suppress.current = event.pointerId;
		}
	}} onPointerUp={stop} onPointerCancel={stop} onLostPointerCapture={stop} onBlur={stop}
		onContextMenu={event => event.preventDefault()} onClick={event => {
			// A keyboard or assistive click may have detail 1 without a pointer.
			const id = suppress.current;
			suppress.current = null;
			if (!disabled && (id === null || (event.nativeEvent as PointerEvent).pointerId !== id)) step();
		}}>
		{icon === "left" || icon === "right"
			? <svg aria-hidden="true" width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor"
				strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
				<path transform={icon === "right" ? "translate(24 0) scale(-1 1)" : undefined}
					d="M3 10a9 6 0 1 1 6 7.66 M3 5v5h5" />
			</svg>
			: <Icon name={icon} size={22} />}
	</Button>;
}

export function ExplorerToolbar({ mapButtons, mode, setMode, color, setColor, steps, step, setAge, commander, flyToCommander, flyTo, reset, targets, trip, tour, bookmarks, orbit, fullscreen, performance, help, legend, explain, bar, find, options, inert }: {
	mapButtons: Toggle;
	mode: Mode;
	setMode: (mode: Mode) => void;
	color: FrameMode;
	setColor: (mode: FrameMode) => void;
	/** The ages that the map can compare with, and the chosen one. */
	steps: readonly AgeStep[];
	step?: AgeStep;
	setAge: (months: number | null) => void;
	commander: { location?: CommanderLocation; error: unknown };
	flyToCommander: () => void;
	flyTo: (position: Vec3) => void;
	reset: () => void;
	targets: Toggle;
	/** The expedition that the commander follows. Undefined if the server keeps none. */
	trip?: Toggle;
	/** The planner of a Grand Tour. */
	tour: Toggle;
	/** The marks of the player's bookmarks. Undefined for those who can't keep any. */
	bookmarks?: Toggle;
	orbit: Toggle;
	fullscreen: Toggle;
	performance: Toggle & { busy: boolean };
	help: Toggle;
	/** The legend, the scale and the position on the map. */
	legend: Toggle;
	/** The part of the help that explains the legend. */
	explain: Toggle;
	/** This bar itself. */
	bar: Toggle;
	/** Opens the search over the map, where there is one. */
	find?: () => void;
	options: {
		/** Give focus back to this button when help or tuning closes. */
		button: RefObject<HTMLButtonElement | null>;
		audio: MapAudio;
		tuning?: Toggle;
		/** How the map is stored, for the people who maintain it. */
		about?: string;
	};
	/** While something else covers the map. */
	inert?: boolean;
}) {
	const { audio, tuning, about } = options;
	const colorLabel = colorModes.find(([id]) => id === color)![1];
	/** One that fits beside the other menus. */
	const shortColor = color === "potential" ? "Potential" : colorLabel;
	const projection = <div className={styles.projection} role="group" aria-label="Projection">
		{(["2d", "3d"] as const).map(one => <button key={one} type="button" aria-pressed={mode === one} onClick={() => setMode(one)}>{one.toUpperCase()}</button>)}
	</div>;
	const colors = <>
		<div className={styles.group} role="group" aria-label="Color by">
			{colorModes.map(([id, label, note]) => <MenuItem key={id} pressed={color === id} note={note} stay={id === "stale"}
				disabled={(id === "age" || id === "stale") && !steps.length} onClick={() => setColor(id)}>{label}</MenuItem>)}
		</div>
		<label className={`explorer-age ${styles.age}`}>Not seen in
			<input type="range" min={0} max={steps.length} step={1} value={step ? steps.indexOf(step) + 1 : 0} disabled={!steps.length}
				aria-valuetext={step ? step.label : "Off"}
				onChange={event => {
					const index = Number(event.target.value);
					setAge(index > 0 ? steps[index - 1].months : null);
				}} />
			<output>{steps.length ? step?.label ?? "Off" : "No ages"}</output>
		</label>
	</>;
	const places = <>
		<MenuItem icon="rocket" hotkey="C" disabled={!commander.location} onClick={flyToCommander}
			note={commander.location ? `Last confirmed position: ${commanderPlace(commander.location)}${commander.error ? ". The last refresh failed" : ""}`
				: unavailableText(commander.error)}>Commander</MenuItem>
		<MenuItem icon="crosshair" hotkey="T" pressed={targets.on} onClick={targets.toggle} note="Find the nearest places to explore, trade, repair, farm or mine.">Targets</MenuItem>
		{trip && <MenuItem icon="flag" pressed={trip.on} onClick={trip.toggle} note="Your trip: the next stop, your trail and what you found.">Expedition</MenuItem>}
		<MenuItem icon="route" pressed={tour.on} onClick={tour.toggle} note="Say how long you have, and get the stops that are worth it.">Grand Tour</MenuItem>
		<MenuItem icon="globe" hotkey="0" onClick={reset}>Whole galaxy</MenuItem>
		<h3>Landmarks</h3>
		{landmarks.map(({ name, position }) => <MenuItem key={name} icon="map-pin" onClick={() => flyTo(position)}>{name}</MenuItem>)}
	</>;
	// Hidden, the bar is only its options button, which stays the same one and keeps the focus.
	return <div className={`explorer-toolbar ${styles.toolbar}`} role="group" aria-label="Explorer controls" data-hidden={!bar.on || undefined} inert={inert}>
		{bar.on && projection}
		{bar.on && <Menu className={`${styles.menu} ${styles.color}`} icon="layers" label={shortColor} name={`Color by: ${colorLabel}`}>{colors}</Menu>}
		{bar.on && <Menu className={styles.menu} icon="compass" label="Fly to">{places}</Menu>}
		<Menu className={`${styles.menu} ${styles.options}`} icon="sliders-horizontal" label="Options" name={bar.on ? undefined : "Map options"} button={options.button}>
			<MenuItem icon={bar.on ? "eye-off" : "eye"} hotkey="Shift+H" onClick={bar.toggle}
				note={bar.on ? "Give the map the whole window. A small button stays." : undefined}>{bar.on ? "Hide toolbar" : "Show toolbar"}</MenuItem>
			{!bar.on && <>
				{find && <MenuItem icon="search" hotkey="/" onClick={find}>Quick search</MenuItem>}
				{projection}
				<MenuFold icon="layers" label="Color by" value={shortColor}>{colors}</MenuFold>
				<MenuFold icon="compass" label="Fly to">{places}</MenuFold>
				<h3>Other pages</h3>
				<div className={styles.pages}><MenuLink icon="search" to="/search">Search</MenuLink><MenuLink icon="bookmark" to="/bookmarks">Bookmarks</MenuLink><MenuLink icon="rocket" to="/commander">Commander</MenuLink></div>
				<h3>Map</h3>
				<div className={styles.wide}><MenuItem pressed={legend.on} hotkey="H" onClick={legend.toggle}>Legend and scale</MenuItem></div>
			</>}
			<MenuItem pressed={mapButtons.on} onClick={mapButtons.toggle}
				note="Show zoom, turn and tilt controls on the galaxy map and inside systems.">Map buttons</MenuItem>
			{bookmarks && <MenuItem icon="bookmark" pressed={bookmarks.on} onClick={bookmarks.toggle} note="Show them on the map.">Bookmarks</MenuItem>}
			{/* Narrow windows have no room for the button beside this menu, nor for the legend. */}
			<div className={styles.narrow}><MenuItem pressed={legend.on} onClick={legend.toggle} note="Show them at the bottom of the map.">Scale and position</MenuItem>
				<MenuItem icon="layers" pressed={explain.on} onClick={explain.toggle} note="What the colors and points mean.">Legend</MenuItem></div>
			<MenuItem icon="orbit" pressed={orbit.on} disabled={mode !== "3d"} onClick={orbit.toggle}
				note={`Zoom in and slowly orbit each selected system. ${mode === "3d" ? "Move the camera to stop." : "Only in 3D."}`}>Orbit selection</MenuItem>
			<MenuItem icon="maximize" hotkey="F" pressed={fullscreen.on} onClick={fullscreen.toggle}>Full screen</MenuItem>
			<MenuItem pressed={audio.state === "on" || audio.state === "loading"} stay onClick={audio.toggle}
				note={audio.error ?? (audio.state === "loading" ? "Loading…" : "Ambient sound and navigation cues.")}>
				{audio.state === "reload" ? audio.label : "Map sound"}
			</MenuItem>
			{audio.state === "on" && <label className={styles.age}>Volume
				<input aria-label="Map sound volume" type="range" value={audio.volume} onChange={e => audio.changeVolume(e.currentTarget.valueAsNumber)} />
				<output>{audio.volume}%</output>
			</label>}
			{tuning && <MenuItem pressed={tuning.on} onClick={tuning.toggle}>Tune map sound</MenuItem>}
			<MenuItem icon="gauge" pressed={performance.on} disabled={performance.busy} onClick={performance.toggle} note="Choose the renderer and measure it.">Performance</MenuItem>
			<MenuItem icon="info" hotkey="?" pressed={help.on} onClick={help.toggle} note="The map's controls and legend.">Help</MenuItem>
			{about && <><h3>About this map</h3><p className={`explorer-about ${styles.about}`}>{about}</p></>}
		</Menu>
		{bar.on && trip && <button type="button" className={styles.trip} title="Your trip: the next stop, your trail and what you found" aria-label="Expedition" aria-pressed={trip.on} onClick={trip.toggle}>
			<Icon name="flag" /><span>Expedition</span></button>}
		{bar.on && <button type="button" className={styles.legend} title={`${legend.on ? "Hide" : "Show"} the legend, scale and position (H)`} onClick={legend.toggle}>
			<Icon name={legend.on ? "eye-off" : "eye"} />
			{/* In a narrow window an open panel has the legend's place, and only the scale is left to hide. */}
			<span>{legend.on ? "Hide " : "Show "}<span className={styles.whole}>legend</span><span className={styles.part}>scale</span></span></button>}
		{bar.on && <FindBar />}
	</div>;
}

// The bar above the galaxy map. What people use all the time is in view, and the
// rest is in three menus, which a finger and the Tab key reach alike.
import type { RefObject } from "react";
import { SystemSearch } from "../system-directory";
import { Menu, MenuItem } from "../ui";
import type { Mode, Vec3 } from "./camera";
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
	["age", "Last seen", "Hue shows how long ago systems were last seen. Brightness shows how many there are."],
	["stale", "Stale share", "Hue shows the share of systems not seen within the chosen time. Brightness shows how many there are."],
];

interface Toggle { on: boolean; toggle: () => void }

export function ExplorerToolbar({ mode, setMode, color, setColor, steps, step, setAge, commander, flyToCommander, flyTo, reset, targets, orbit, fullscreen, performance, help, options, inert }: {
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
	orbit: Toggle;
	fullscreen: Toggle;
	performance: Toggle & { busy: boolean };
	help: Toggle;
	options: {
		/** Give focus back to this button when help or tuning closes. */
		button: RefObject<HTMLButtonElement | null>;
		audio: MapAudio;
		tuning?: Toggle;
	};
	/** While something else covers the map. */
	inert?: boolean;
}) {
	const { audio, tuning } = options;
	const colorLabel = colorModes.find(([id]) => id === color)![1];
	return <div className={`explorer-toolbar ${styles.toolbar}`} role="group" aria-label="Explorer controls" inert={inert}>
		<div className={styles.projection} role="group" aria-label="Projection">
			{(["2d", "3d"] as const).map(one => <button key={one} type="button" aria-pressed={mode === one} onClick={() => setMode(one)}>{one.toUpperCase()}</button>)}
		</div>
		<Menu className={`${styles.menu} ${styles.color}`} icon="layers" label={colorLabel} name={`Color by: ${colorLabel}`}>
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
		</Menu>
		<Menu className={styles.menu} icon="compass" label="Fly to">
			<MenuItem icon="rocket" hotkey="C" disabled={!commander.location} onClick={flyToCommander}
				note={commander.location ? `Last confirmed position: ${commanderPlace(commander.location)}${commander.error ? ". The last refresh failed" : ""}`
					: unavailableText(commander.error)}>Commander</MenuItem>
			<MenuItem icon="crosshair" hotkey="T" pressed={targets.on} onClick={targets.toggle} note="Find the nearest places to explore.">Targets</MenuItem>
			<MenuItem icon="globe" hotkey="0" onClick={reset}>Whole galaxy</MenuItem>
			<h3>Landmarks</h3>
			{landmarks.map(({ name, position }) => <MenuItem key={name} icon="map-pin" onClick={() => flyTo(position)}>{name}</MenuItem>)}
		</Menu>
		<Menu className={`${styles.menu} ${styles.options}`} icon="sliders-horizontal" label="Options" button={options.button}>
			<MenuItem icon="orbit" pressed={orbit.on} disabled={mode !== "3d"} onClick={orbit.toggle}
				note={`Zoom in and slowly orbit each selected system. ${mode === "3d" ? "Move the camera to stop." : "Only in 3D."}`}>Orbit selection</MenuItem>
			<MenuItem icon="maximize" hotkey="F" pressed={fullscreen.on} onClick={fullscreen.toggle}>Full screen</MenuItem>
			<MenuItem pressed={audio.state === "on" || audio.state === "loading"} stay onClick={audio.toggle}
				note={audio.state === "failed" ? "Sound unavailable. Select again to retry." : audio.state === "loading" ? "Loading…" : "Ambient sound and navigation cues."}>Map sound</MenuItem>
			{audio.state === "on" && <label className={styles.age}>Volume
				<input aria-label="Map sound volume" type="range" value={audio.volume} onChange={e => audio.changeVolume(e.currentTarget.valueAsNumber)} />
				<output>{audio.volume}%</output>
			</label>}
			{tuning && <MenuItem pressed={tuning.on} onClick={tuning.toggle}>Tune map sound</MenuItem>}
			<MenuItem icon="gauge" pressed={performance.on} disabled={performance.busy} onClick={performance.toggle} note="Choose the renderer and measure it.">Performance</MenuItem>
			<MenuItem icon="info" hotkey="?" pressed={help.on} onClick={help.toggle} note="The map's controls and legend.">Help</MenuItem>
		</Menu>
		<SystemSearch />
	</div>;
}

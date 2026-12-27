import { useEffect, useState } from "react";
import { maxDistance, minDistance } from "../camera";
import type { MapAudio } from "./controls";
import { channels, parameters, parallax, tidalControls, tidalKeys, type Parameter, type Tuning } from "./mix";
import { smoothStep, soundPosition } from "./motion";
import styles from "./tuning.module.css";

const storageKey = "eddington.mapSound.v1";
const levels = ["Wide", "Regional", "Local", "System"];
const chords = ["Open fifth", "Suspended second", "Suspended fourth"];

export function readTuning(text: string): Tuning {
	let value = JSON.parse(text);
	// Early four-row Parallax exports used a separate shape number on each row.
	if (Array.isArray(value)) {
		if (value.length !== 4 || value.some(row => row?.linked !== 0)) throw new Error("Expected four independent mixes");
		const rows = value;
		const mix = structuredClone(parallax);
		mix.chords = rows.map(row => [0, 1, 4].indexOf(row.shape));
		for (const key of parameters) {
			if (key !== "flightWind") mix.curves[key] = rows.map(row => row[key]);
		}
		value = mix;
	}
	const row = (values: unknown, min: number, max: number) =>
		Array.isArray(values) && values.length === 4 && values.every(v => Number.isInteger(v) && v >= min && v <= max);
	if (!row(value?.distances, minDistance, maxDistance) ||
		value.distances.some((v: number, i: number) => i > 0 && v >= value.distances[i - 1]) ||
		!row(value.chords, 0, chords.length - 1) || !parameters.every(key => row(value.curves?.[key], 0, 100))) {
		throw new Error("Invalid map mix");
	}
	const tuning = structuredClone(parallax);
	// Older exports may omit some or all of the Tidal controls.
	if (value.tidal !== undefined) {
		if (!value.tidal || typeof value.tidal !== "object" || Array.isArray(value.tidal)) throw new Error("Invalid Tidal mix");
		for (const key of tidalKeys) {
			if (!Object.hasOwn(value.tidal, key)) continue;
			const [, , min = 0, max = 100] = tidalControls[key];
			const level = value.tidal[key];
			if (!Number.isInteger(level) || level < min || level > max) throw new Error("Invalid Tidal mix");
			tuning.tidal[key] = level;
		}
	}
	tuning.distances = value.distances;
	tuning.chords = value.chords;
	for (const key of parameters) tuning.curves[key] = value.curves[key];
	return tuning;
}

function load() {
	try {
		const saved = localStorage.getItem(storageKey);
		if (saved) return readTuning(saved);
	} catch { /* Storage is optional. */ }
	return parallax;
}

export function useTuning(allowed = true) {
	const [tuning, setTuning] = useState(() => allowed ? load() : parallax);
	const [saved, setSaved] = useState(true);
	useEffect(() => {
		if (!allowed) return;
		const refresh = () => setTuning(load());
		refresh();
		const changed = (event: StorageEvent) => {
			if (event.key === storageKey || event.key === null) refresh();
		};
		window.addEventListener("storage", changed);
		return () => window.removeEventListener("storage", changed);
	}, [allowed]);
	function save(next: Tuning) {
		setTuning(next);
		try {
			localStorage.setItem(storageKey, JSON.stringify(next));
			setSaved(true);
		} catch { setSaved(false); }
	}
	return { tuning: allowed ? tuning : parallax, saved, save };
}

const groups: Record<string, Partial<Record<Parameter, string>>> = {
	Drone: { drone: "Bass drone", sub: "Low air", cloud: "Cloudiness", spread: "Detuned pair", pulse: "Drift", width: "Stereo width" },
	Harmony: { chords: "Chords", fifth: "Fifth", octave: "Octave", color: "Chord color", bloom: "Overtones", jitter: "Jitter" },
	Instruments: { focus: "System tone", haze: "Mist", glass: "Shimmer", rumble: "Rumble", bow: "Cello", pad: "Vocal pad", radio: "Radio" },
	Translation: { motion: "Wind", pitch: "Pitch rise", tail: "Release", slide: "Stereo travel", friction: "Wind edge" },
	Rotation: { spin: "Turning air", spinPitch: "Pitch rise", spinTail: "Release", swirl: "Stereo sweep", spinGrain: "Bow texture" },
	Zoom: { zoomAir: "Zoom air", zoomPitch: "Pitch rise", zoomTail: "Release" },
	Flight: { launch: "Departure", swell: "In flight", flightWind: "Flight wind", arrival: "Arrival", glow: "Afterglow" },
	"Motion response": { droneTurn: "Turn · drone", rumbleTurn: "Turn · rumble", bowTurn: "Turn · cello", padTurn: "Turn · pad",
		glassTurn: "Turn · shimmer", bowTravel: "Pan · cello", hazeTravel: "Pan · mist", radioTravel: "Pan · radio",
		bowZoom: "Zoom · cello", hazeZoom: "Zoom · mist", radioZoom: "Zoom · radio" },
};
const names = Object.assign({}, ...Object.values(groups)) as Record<Parameter, string>;
for (const channel of channels) {
	groups[names[channel] + " mix"] = { [channel + "Pan"]: "Pan", [channel + "Tone"]: "Brightness", [channel + "Room"]: "Reverb" };
}

function scaleLabel(position: number) {
	const i = Math.floor(position);
	const percent = Math.round(smoothStep(position - i) * 100);
	if (!percent) return levels[i];
	if (percent === 100) return levels[i + 1];
	return `${levels[i]} ${100 - percent}% · ${levels[i + 1]} ${percent}%`;
}

type Live = { distance: number; fly: (distance: number) => void; close: () => void; audio: MapAudio };

export function TuningPanel({ settings, live, inert }: { inert?: boolean; settings: ReturnType<typeof useTuning>; live?: Live }) {
	const { tuning, save, saved } = settings;
	const position = live ? soundPosition(live.distance, tuning.distances) : 0;
	const [index, choose] = useState(Math.round(position));
	const [group, setGroup] = useState("Drone");
	const [text, setText] = useState("");
	const [message, setMessage] = useState("");
	const [undo, setUndo] = useState<Tuning>();
	const distance = tuning.distances[index];
	const min = index === 3 ? minDistance : tuning.distances[index + 1] + 1;
	const max = index === 0 ? maxDistance : tuning.distances[index - 1] - 1;
	function change(edit: (next: Tuning) => void) {
		const next = structuredClone(tuning);
		edit(next);
		save(next);
	}
	function replace(next: Tuning) {
		setUndo(tuning);
		save(next);
	}
	return <section className={styles.panel} inert={inert} data-live={!!live} aria-label="Map sound tuning">
		{live && <div className={styles.row}>
			<h2>Map sound</h2>
			<span>{Math.round(live.distance).toLocaleString()} ly · {scaleLabel(position)}</span>
			<button type="button" onClick={live.audio.toggle}>{({ on: "Mute", loading: "Cancel", failed: "Retry sound", reload: "Reload page", off: "Listen" })[live.audio.state]}</button>
			{live.audio.state === "on" && <label>Volume <input aria-label="Tuning volume" type="range" value={live.audio.volume}
				onChange={e => live.audio.changeVolume(e.currentTarget.valueAsNumber)} /></label>}
			<button type="button" onClick={live.close}>Close</button>
		</div>}
		<div className={styles.row}>
			<label>Scale <select value={index} onChange={e => choose(Number(e.target.value))}>
				{levels.map((level, i) => <option key={level} value={i}>{level}</option>)}
			</select></label>
			<label>Anchor (ly) <input key={index + "-" + distance} type="number" min={min} max={max} defaultValue={distance}
				onKeyDown={e => { if (e.key === "Enter") e.currentTarget.blur(); }}
				onBlur={e => {
					const input = e.currentTarget, value = input.valueAsNumber;
					if (input.validity.valid && Number.isInteger(value)) {
						setMessage("");
						change(next => { next.distances[index] = value; });
					} else { input.value = String(distance); setMessage(`Choose a distance from ${min} to ${max} ly.`); }
				}} /></label>
			{live && <button type="button" onClick={() => live.fly(distance)}>Fly to scale</button>}
			<label>Layer <select value={group} onChange={e => setGroup(e.target.value)}>
				{Object.keys(groups).map(key => <option key={key}>{key}</option>)}
			</select></label>
			{group === "Harmony" && <label>Voicing <select value={tuning.chords[index]}
				onChange={e => change(next => { next.chords[index] = Number(e.target.value); })}>
				{chords.map((name, i) => <option key={name} value={i}>{name}</option>)}
			</select></label>}
		</div>
		{group === "Motion response" && <p>50 leaves the instrument unchanged. Lower values soften it during movement, higher values bring it forward.</p>}
		<div className={styles.sliders}>
			{(Object.keys(groups[group]) as Parameter[]).map(key => <label key={key}>
				{groups[group][key]} <output>{tuning.curves[key][index]}</output>
				<input type="range" min="0" max="100" aria-label={groups[group][key]} value={tuning.curves[key][index]}
					onChange={e => change(next => { next.curves[key][index] = e.currentTarget.valueAsNumber; })} />
			</label>)}
		</div>
		<div className={styles.row}>
			<button type="button" onClick={() => {
				const next = structuredClone(tuning);
				for (const key of parameters) next.curves[key][index] = parallax.curves[key][index];
				next.chords[index] = parallax.chords[index];
				replace(next);
			}}>Reset {levels[index]} mix</button>
			<button type="button" onClick={() => replace(parallax)}>Restore Parallax</button>
			{undo && <button type="button" onClick={() => { save(undo); setUndo(undefined); }}>Undo replacement</button>}
			<span>{saved ? "Saved in this browser only" : "Storage unavailable. Changes last until you leave."}</span>
		</div>
		<details>
			<summary>Tidal · In-system sound</summary>
			<p>The system harmony follows the map into the orrery. Move close to a star or planet to hear its chord.
				Focus fade controls how long voices take to blend.</p>
			<TidalSliders settings={settings} />
			<button type="button" onClick={() => replace({ ...tuning, tidal: parallax.tidal })}>Reset Tidal</button>
		</details>
		<details><summary>Save or load a mix</summary>
			<textarea rows={3} aria-label="Mix JSON" value={text} onChange={e => setText(e.target.value)} />
			<div className={styles.row}>
				<button type="button" onClick={() => { setText(JSON.stringify(tuning)); setMessage("Copy the mix above to keep it."); }}>Export mix</button>
				<button type="button" onClick={() => {
					try { replace(readTuning(text)); setMessage("Mix loaded."); }
					catch { setMessage("Invalid mix. Check all four scales and their distances."); }
				}}>Load mix</button>
			</div>
		</details>
		{message && <p role="status">{message}</p>}
	</section>;
}

function TidalSliders({ settings }: { settings: ReturnType<typeof useTuning> }) {
	const { tuning, save } = settings;
	return <div className={styles.sliders}>
		{tidalKeys.map(key => {
			const [label, , min = 0, max = 100] = tidalControls[key];
			return <label key={key}>{label} <output>{tuning.tidal[key]}</output>
				<input type="range" min={min} max={max} aria-label={label} value={tuning.tidal[key]}
					onChange={e => save({ ...tuning, tidal: { ...tuning.tidal, [key]: e.currentTarget.valueAsNumber } })} />
			</label>;
		})}
	</div>;
}

export function SystemTuning({ settings }: { settings: ReturnType<typeof useTuning> }) {
	return <details className={styles.system}>
		<summary>Tidal · In-system sound</summary>
		<TidalSliders settings={settings} />
	</details>;
}

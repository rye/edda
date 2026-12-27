import { createContext, useContext, useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import type { Camera, Vec3 } from "../camera";
import type { Chosen } from "./chime";
import type { Tuning } from "./mix";
import { cameraMotion } from "./motion";
import type { createSoundscape, Samples, sampleNames } from "./soundscape";
import type { Engine } from "../../orrery/engine";

export interface MapCues {
	depart(): void;
	arrive(chosen?: Chosen): void;
	cancel(): void;
	select(chosen?: Chosen): void;
}

type Instrument = ReturnType<typeof createSoundscape>;

// A canceled approach must never chime. After landing, continuous orbit
// is ordinary rotation, even while the camera's animation is still running.
export function navigation(sound: Pick<Instrument, "depart" | "chime" | "silence">) {
	let flying = false;
	return {
		get flying() { return flying; },
		depart() {
			sound.silence();
			flying = true;
			sound.depart();
		},
		cancel() {
			if (flying) sound.silence();
			flying = false;
		},
		arrive(chosen?: Chosen) {
			if (flying) {
				sound.silence();
				sound.chime(chosen);
			}
			flying = false;
		},
		select(chosen?: Chosen) {
			sound.silence();
			flying = false;
			sound.chime(chosen);
		},
	};
}

async function loadSamples(context: AudioContext, signal: AbortSignal, names: typeof sampleNames) {
	const samples = {} as Samples;
	await Promise.all(names.map(async name => {
		const response = await fetch(`/next/audio/${name}.mp3`, { signal });
		if (!response.ok) throw new Error("Map sound unavailable");
		samples[name] = await context.decodeAudioData(await response.arrayBuffer());
	}));
	return samples;
}

type Props = {
	camera: RefObject<Camera>;
	systemShare: RefObject<number>;
	engine: RefObject<Engine | undefined>;
	selected?: Vec3;
	tuning: Tuning;
	cues: RefObject<MapCues | null>;
};

// The dashboard owns the graph. Only the mounted explorer can steer it.
export const Listening = createContext<ReturnType<typeof useListening> | null>(null);

export function useMapAudio(props: Props) {
	const { live, audio, flight } = useContext(Listening)!;
	useLayoutEffect(() => {
		live.current = props;
		props.cues.current = flight.current;
	});
	useLayoutEffect(() => () => {
		flight.current?.cancel();
		props.cues.current = null;
		live.current = null;
	}, [live, flight, props.cues]);
	return audio;
}

function snapshot(map: Props) {
	const share = map.systemShare.current;
	return {
		camera: map.camera.current, share, selected: map.selected, tuning: map.tuning,
		focus: share === 1 ? map.engine.current?.listeningFocus() : undefined,
	};
}

const labels = {
	off: "Play map sound", on: "Mute map sound", loading: "Cancel map sound",
	failed: "Retry map sound", reload: "Reload page for map sound",
};

export function useListening() {
	// Keep just the listening position across mute and retry, including a
	// canceled first load that never reached its first audio update.
	const saved = useRef<ReturnType<typeof snapshot> | undefined>(undefined);
	const live = useRef<Props | null>(null);
	const flight = useRef<MapCues | null>(null);
	function connect(next: MapCues | null) {
		flight.current = next;
		if (live.current) live.current.cues.current = next;
	}
	const [state, setState] = useState<keyof typeof labels>("off");
	const [volume, setVolume] = useState(68);
	const session = useRef<{ close(): void; sound?: Instrument } | null>(null);
	useEffect(() => () => session.current?.close(), []);

	async function toggle() {
		if (session.current) {
			session.current.close();
			setState("off");
			return;
		}
		if (state === "reload") return window.location.reload();
		const start = live.current ? snapshot(live.current) : saved.current;
		if (!start) return;
		saved.current = start;
		let frame = start;
		setState("loading");
		const abort = new AbortController();
		let context: AudioContext;
		try {
			context = new window.AudioContext();
		} catch {
			setState("failed");
			return;
		}
		let interval: number | undefined;
		let sound: Instrument | undefined;
		function close() {
			if (abort.signal.aborted) return;
			abort.abort();
			window.clearInterval(interval);
			connect(null);
			session.current = null;
			sound?.fade(false);
			window.setTimeout(() => void context.close().catch(() => {}), sound ? 120 : 0);
		}
		function failed() {
			if (abort.signal.aborted) return;
			close();
			setState("failed");
		}
		session.current = { close };
		try {
			// Resume in the button gesture, before waiting for any network IO.
			// A removed script URL can remain a failed import for this document.
			const [, module] = await Promise.all([context.resume(), import("./soundscape").catch(() => null)]);
			if (abort.signal.aborted) return;
			if (!module) {
				close();
				setState("reload");
				return;
			}
			const samples = await loadSamples(context, abort.signal, module.sampleNames);
			if (abort.signal.aborted) return;
			const instrument = module.createSoundscape(context, samples);
			sound = instrument;
			session.current = { close, sound };
			instrument.volume(volume / 100);
			const cues = navigation(instrument);
			let last = context.currentTime, attached: Props["camera"] | undefined;
			function update() {
				if (document.hidden || context.state !== "running") return;
				// Off the map, let the last harmony evolve in place. Don't retain
				// an engine, a DOM node or the unmounted map's camera ref.
				const map = live.current, now = context.currentTime;
				const previous = frame;
				if (map) saved.current = frame = snapshot(map);
				const { camera, share, focus, selected, tuning } = frame;
				const elapsed = attached && attached === map?.camera ? now - last : 0;
				const motion = cameraMotion(previous.camera, camera, elapsed, previous.share, share);
				if (previous.focus && focus && elapsed > 0 && elapsed < .25) {
					const turn = 155 * Math.max(.008, elapsed);
					motion.yaw = ((focus.yaw - previous.focus.yaw + 540) % 360 - 180) / turn;
					motion.spin = Math.hypot(motion.yaw, (focus.pitch - previous.focus.pitch) / turn);
				}
				instrument.mix(camera, motion, cues.flying, selected, now, tuning, focus);
				attached = map?.camera;
				last = now;
			}
			function visibility() {
				if (document.hidden) {
					connect(null);
					cues.cancel();
					instrument.silence();
					void context.suspend().catch(failed);
				} else {
					attached = undefined;
					connect(cues);
					if (context.state !== "running") void context.resume().catch(failed);
					update();
				}
			}
			document.addEventListener("visibilitychange", visibility, { signal: abort.signal });
			visibility();
			instrument.fade(true);
			// Keep modulation and wind release running after the map stops drawing.
			interval = window.setInterval(update, 33);
			setState("on");
		} catch {
			failed();
		}
	}

	const audio = {
		state, toggle, volume, label: labels[state],
		error: state === "reload" ? "Map sound failed to load. Reload the page to try again."
			: state === "failed" ? "Map sound unavailable. Try again or reload the page." : undefined,
		changeVolume(level: number) {
			setVolume(level);
			session.current?.sound?.volume(level / 100);
		},
	};
	return { live, flight, audio };
}

export type MapAudio = ReturnType<typeof useMapAudio>;

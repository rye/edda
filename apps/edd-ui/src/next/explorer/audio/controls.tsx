import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import type { Camera, Vec3 } from "../camera";
import type { Tuning } from "./mix";
import { cameraMotion } from "./motion";
import { createSoundscape, sampleNames, type Samples } from "./soundscape";

export interface MapCues {
	depart(): void;
	arrive(): void;
	cancel(): void;
	select(): void;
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
		arrive() {
			if (flying) {
				sound.silence();
				sound.chime();
			}
			flying = false;
		},
		select() {
			sound.silence();
			flying = false;
			sound.chime();
		},
	};
}

async function loadSamples(context: AudioContext, signal: AbortSignal) {
	const samples = {} as Samples;
	await Promise.all(sampleNames.map(async name => {
		const response = await fetch(`/next/audio/${name}.mp3`, { signal });
		if (!response.ok) throw new Error("Map sound unavailable");
		samples[name] = await context.decodeAudioData(await response.arrayBuffer());
	}));
	return samples;
}

type Props = {
	camera: RefObject<Camera>;
	systemShare: RefObject<number>;
	selected?: Vec3;
	tuning: Tuning;
	cues: RefObject<MapCues | null>;
};

export function useMapAudio({ camera, selected, cues, tuning, systemShare }: Props) {
	const settings = useRef(tuning);
	useLayoutEffect(() => { settings.current = tuning; }, [tuning]);
	const target = useRef(selected);
	useLayoutEffect(() => { target.current = selected; }, [selected]);
	const [state, setState] = useState<"off" | "loading" | "on" | "failed">("off");
	const [volume, setVolume] = useState(68);
	const session = useRef<{ close(): void; sound?: Instrument } | null>(null);
	useEffect(() => () => session.current?.close(), []);

	async function toggle() {
		if (session.current) {
			session.current.close();
			setState("off");
			return;
		}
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
			cues.current = null;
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
			const [, samples] = await Promise.all([context.resume(), loadSamples(context, abort.signal)]);
			if (abort.signal.aborted) return;
			const instrument = createSoundscape(context, samples);
			sound = instrument;
			session.current = { close, sound };
			instrument.volume(volume / 100);
			const flight = navigation(instrument);
			let previous = camera.current, previousShare = systemShare.current, last = context.currentTime;
			function update() {
				if (document.hidden || context.state !== "running") return;
				const current = camera.current, now = context.currentTime;
				const motion = cameraMotion(previous, current, now - last, previousShare, systemShare.current);
				instrument.mix(current, motion, flight.flying, target.current, now, settings.current);
				previousShare = systemShare.current;
				previous = current;
				last = now;
			}
			function visibility() {
				if (document.hidden) {
					cues.current = null;
					flight.cancel();
					instrument.silence();
					void context.suspend().catch(failed);
				} else {
					previous = camera.current;
					previousShare = systemShare.current;
					cues.current = flight;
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

	return {
		state, toggle, volume,
		changeVolume(level: number) {
			setVolume(level);
			session.current?.sound?.volume(level / 100);
		},
	};
}

export type MapAudio = ReturnType<typeof useMapAudio>;

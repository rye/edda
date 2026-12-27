import type { Entry } from "../../orrery/system";
import { parallax, type Parameter, type Tuning } from "./mix";
import { smoothStep } from "./motion";
import { stars, voice, orbit, type Notes } from "./voices";

export type Focus = { entry?: Entry; amount: number; yaw: number; pitch: number };

const clamp = (v: number) => Math.max(0, Math.min(1, v));
const hz = (n: number) => 73.41619 * 2 ** (n / 12);
function stream(seed: number) {
	return () => (seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0) / 4294967296;
}
type Motion = (t: number, x: number) => void;
type Bank = { gain: GainNode; sources: OscillatorNode[]; motion: Motion[]; target: number; lag: number; silent: number };
type Channel = "pulse" | "tide" | "resolve" | "life";

// The room is the same on every visit. Keep its impulse for the lifetime
// of the listening context, even when the system voices have been released.
const impulses = new WeakMap<BaseAudioContext, AudioBuffer>();
function impulse(c: BaseAudioContext) {
	const cached = impulses.get(c);
	if (cached) return cached;
	const noise = stream(3191);
	const ir = c.createBuffer(2, c.sampleRate * 3.8, c.sampleRate);
	for (let i = 0; i < 2; i++) {
		const data = ir.getChannelData(i);
		let last = 0;
		for (let j = 0; j < data.length; j++) {
			const t = j / c.sampleRate;
			last = 0.61 * last + 0.39 * (noise() * 2 - 1);
			data[j] = last * Math.exp(-1.7 * t) * clamp((t - 0.029) * 84);
		}
	}
	impulses.set(c, ir);
	return ir;
}

// Only instantiate a bank when its voice enters the mix. Its oscillator
// phases survive a change of focus until the release is inaudible.
export function createTidal(c: BaseAudioContext, destination: AudioNode) {
	const r = stream(69331);
	function route(dest: AudioNode | AudioParam, value = 1) {
		const g = c.createGain();
		g.gain.value = value;
		// Web Audio exposes separate connect overloads for nodes and parameters.
		if ("setValueAtTime" in dest) g.connect(dest);
		else g.connect(dest);
		return g;
	}
	const output = route(destination, 0);
	const room = route(output),
		verb = c.createConvolver(),
		send = c.createBiquadFilter();
	send.type = "highpass";
	send.frequency.value = 170;
	send.connect(verb).connect(room);
	verb.buffer = impulse(c);

	const channels = { pulse: route(output, 0), tide: route(output, 0), resolve: route(output, 0), life: route(output, 0) };
	for (const bus of [channels.tide, channels.resolve, channels.life]) bus.connect(send);
	const onset = c.currentTime;
	const active = new Map<string, Bank>();
	const parts = new Map<string, () => Bank>();
	const continuous: OscillatorNode[] = [];
	let sources = continuous,
		motion: Motion[] = [];
	function oscillator() {
		const osc = c.createOscillator();
		sources.push(osc);
		return osc;
	}
	function register(name: string, channel: Channel, build: (gain: GainNode, onset: number) => void) {
		parts.set(name, () => {
			const gain = route(channels[channel], 0);
			sources = [];
			motion = [];
			build(gain, c.currentTime);
			return { gain, sources, motion, target: 0, lag: 0, silent: 0 };
		});
	}
	// One free-running bass voice underneath the entire system. The only
	// periodic gain in the score lives here, independent of camera and harmony.
	const power = route(channels.pulse);
	for (const [ratio, level] of [
		[1, 0.058],
		[1.5, 0.032],
		[2, 0.021],
		[3, 0.017],
		[4, 0.009],
	]) {
		const osc = oscillator();
		osc.frequency.value = hz(0) * 0.75 * ratio;
		osc.connect(route(power, level));
		osc.start(onset);
	}
	const wave = oscillator(),
		depthGain = route(power.gain, 0);
	wave.frequency.value = 1 / 4;
	wave.connect(depthGain);
	wave.start(onset);

	function breathe(param: AudioParam, center: number, depth: number, period: number) {
		const a = r() * 6.283,
			b = r() * 6.283;
		param.value = center;
		motion.push((t, x) => {
			const w = (x * 2 * Math.PI) / period;
			const drift = 0.66 * Math.sin(w + a) + 0.34 * Math.sin(w * 0.553 + b);
			param.setTargetAtTime(center + depth * drift, t, 0.48);
		});
	}
	function place(bus: AudioNode, pan: number) {
		const p = c.createStereoPanner();
		p.pan.value = pan;
		p.connect(bus);
		return p;
	}
	const colors = {
		silk: [1, 0.16, 0.07, 0.035, 0.024, 0.01],
		reed: [1, 0.19, 0.13, 0.055, 0.035, 0.013, 0.019],
		hollow: [1, 0.035, 0.18, 0.01, 0.047, 0.012, 0.021],
		glass: [1, 0.06, 0.015, 0.063, 0.007],
		bronze: [1, 0.26, 0.15, 0.076, 0.069, 0.045, 0.034, 0.023, 0.016, 0.008, 0.005],
	};
	const waves = {} as Record<keyof typeof colors, PeriodicWave>;
	for (const [name, harmonics] of Object.entries(colors)) {
		const im = Float32Array.from([0, ...harmonics]);
		waves[name as keyof typeof colors] = c.createPeriodicWave(new Float32Array(im.length), im, { disableNormalization: true });
	}
	function choir(name: string, bus: Channel, color: keyof typeof colors, notes: Notes, amount: number, width = 0.55, spread = 3) {
		register(name, bus, (group, onset) => {
			notes.forEach(([pitch, weight], i) => {
				const pan = width * (i % 2 ? 1 : -1) * (0.42 + 0.57 * r());
				const swell = route(place(group, pan));
				const level = weight * amount;
				breathe(swell.gain, level, level * 0.64, 18 + r() * 27);
				for (const [sign, gain] of [
					[1, 0.85],
					[-1, 0.41],
				]) {
					const o = oscillator();
					o.setPeriodicWave(waves[color]);
					o.frequency.value = hz(pitch);
					breathe(o.detune, sign * spread * (0.3 + r() * 0.6), spread * 0.85, 23 + r() * 32);
					o.connect(route(swell, gain));
					o.start(onset);
				}
			});
		});
	}
	choir("core", "tide", "silk", [[7, 1], [14, 0.68], [19, 0.61], [26, 0.25]], 0.038, 0.34, 1.6);
	choir("halo", "tide", "glass", [[24, 1], [31, 0.64], [38, 0.37], [43, 0.15]], 0.023, 0.74, 2.2);
	choir("sun", "resolve", "bronze", [[19, 0.53], [28, 1], [33, 0.69], [40, 0.41]], 0.024);
	choir("depth", "resolve", "hollow", [[-5, 1], [7, 0.52], [17, 0.21]], 0.046, 0.21, 1.4);
	choir("stone", "resolve", "reed", [[0, 0.78], [12, 0.57], [17, 0.54], [24, 0.2]], 0.034, 0.33, 1.9);
	choir("iron", "resolve", "bronze", [[10, 1], [22, 0.51], [29, 0.27]], 0.032, 0.47, 2.5);
	choir("frost", "resolve", "glass", [[26, 0.82], [33, 0.66], [38, 0.52], [45, 0.32]], 0.022, 0.69, 1.7);
	choir("green", "resolve", "silk", [[16, 0.7], [21, 0.7], [28, 0.72], [33, 0.42]], 0.026, 0.45, 2.1);
	// Simultaneous living formants. Each registered genus adds its own color.
	choir("root", "life", "hollow", [[12, 1], [19, 0.54]], 0.024, 0.26, 4);
	choir("leaf", "life", "reed", [[31, 1], [38, 0.51]], 0.016, 0.69, 5);
	choir("stem", "life", "silk", [[15, 0.75], [22, 0.65], [34, 0.23]], 0.017, 0.45, 3);
	choir("bloom", "life", "glass", [[26, 1], [36, 0.71], [43, 0.46]], 0.019, 0.73, 4.6);
	// A pair of slowly moving vocal resonances lives inside the blended chorus.
	// The two filters share the same pitch field, without a repeating call.
	for (const [name, pitch, formant, pan] of [
		["tall", 12, 830, -0.5],
		["low", 0, 470, 0.48],
	] as const) {
		register(name, "life", (group, onset) => {
			const o = oscillator(),
				b = c.createBiquadFilter(),
				g = route(place(group, pan));
			o.setPeriodicWave(waves.bronze);
			o.frequency.value = hz(pitch);
			b.type = "bandpass";
			b.Q.value = 7;
			breathe(b.frequency, formant, formant * 0.52, 25 + r() * 14);
			breathe(o.detune, 0, 14, 19 + r() * 7);
			breathe(g.gain, 0.23, 0.21, 18 + r() * 14);
			o.connect(b).connect(g);
			o.start(onset);
		});
	}
	choir("principal", "resolve", "reed", [[12, 1], [19, 0.72], [24, 0.88], [31, 0.45]], 0.029, 0.72, 1.65);
	choir("mixture", "resolve", "silk", [[36, 0.85], [40, 0.68], [43, 0.64], [48, 0.31], [52, 0.14]], 0.021, 0.98, 2.3);
	// Keep the bass and room common. Each warm class adds a different set
	// of sustained intervals with its own overtone structure.

	for (const [key, [, color, notes, gain]] of Object.entries(stars)) {
		if (color && notes && gain) choir("class" + key, "resolve", color, notes, gain, 0.73, key === "TTS" ? 5 : 2.3);
	}
	// Bowed-glass modes have non-integer partials. Opposing slow sweeps
	// exchange their stereo positions without chopping the sustained tone.
	function crystal(key: string, notes: Notes, ratios: Notes, period: number) {
		register("class" + key, "resolve", (dest, onset) => {
			for (const [i, [pitch, amp]] of notes.entries()) {
				const pan = place(dest, 0),
					swell = route(pan);
				const side = i % 2 ? 1 : -1;
				const sweep = oscillator();
				sweep.frequency.value = 1 / period;
				sweep.connect(route(pan.pan, side * 0.73));
				sweep.connect(route(swell.gain, side * 0.22));
				sweep.start(onset);
				for (const [j, [ratio, weight]] of ratios.entries()) {
					const o = oscillator(),
						g = route(swell);
					o.frequency.value = hz(pitch) * ratio;
					breathe(g.gain, amp * weight, amp * weight * 0.49, 17 + r() * 27);
					breathe(o.detune, side * (j + 1) * 0.8, 3 + j * 2, 18 + r() * 18);
					o.connect(g);
					o.start(onset);
				}
			}
		});
	}
	crystal("DA", [[24, 0.037], [31, 0.034], [35, 0.025], [42, 0.018]], [[1, 1], [2.04, 0.21], [3.81, 0.092], [5.33, 0.034]], 19);
	crystal("N", [[19, 0.018], [26, 0.031], [33, 0.026], [38.043, 0.021], [45, 0.012]], [[1, 1], [1.49, 0.22], [2.62, 0.115], [4.13, 0.052]], 7.6);
	// Additional glass registers are part of the stops. A slowly sweeping
	// resonance passes between fixed partials, so it survives mono playback.
	function rim(name: string, pitches: Notes, frequency: number, excursion: number, period: number) {
		register(name, "resolve", (group, onset) => {
			const b = c.createBiquadFilter();
			b.type = "bandpass";
			b.Q.value = 4;
			b.frequency.value = frequency;
			b.connect(group);
			const move = oscillator();
			move.frequency.value = 1 / period;
			move.connect(route(b.frequency, excursion));
			move.start(onset);
			for (const [pitch, level] of pitches) {
				const osc = oscillator(),
					g = route(b);
				osc.frequency.value = hz(pitch);
				breathe(osc.detune, 0, 4, 13 + r() * 11);
				breathe(g.gain, level, level * 0.44, 14 + r() * 22);
				osc.connect(g);
				osc.start(onset);
			}
		});
	}
	rim("rimN", [[33, 0.018], [38, 0.018], [45, 0.021], [50, 0.013], [57, 0.007]], 978, 506, 7.6);
	rim("rimDA", [[31, 0.018], [43.06, 0.023], [47, 0.014], [54.03, 0.008]], 948, 130, 23);

	let last = onset,
		clock = 0,
		updated = -1,
		pace = 1;
	let current: Entry | undefined, character: ReturnType<typeof voice> | undefined;
	let source: Tuning | undefined,
		mixed = structuredClone(parallax);
	function tick(t: number, tuning: Tuning, open: number, focus?: Focus) {
		const s = tuning.tidal;
		const dt = Math.max(0, t - last);
		last = t;
		const lock = focus?.entry ? smoothStep((focus.amount - 0.03) / 0.93) : 0;
		if (current !== focus?.entry) {
			current = focus?.entry;
			character = current ? voice(current) : undefined;
		}
		const star = character?.stellar ? lock : 0;
		const stops = (star * s.stops) / 100;
		const blend = 1 - Math.exp((-dt * 3) / s.fade);
		pace += ((current?.kind === "planet" ? 1 + 0.16 * lock : 1) - pace) * blend;
		clock += ((dt * s.drift) / 36) * pace;
		// The original rack supplies texture, cello and air. Change only its
		// innermost row, keeping user adjustments and muted channels intact.
		if (source !== tuning) {
			source = tuning;
			const next = structuredClone(source);
			// Editing one slider should not restart a settled body chord.
			for (const key of rack) next.curves[key][3] = mixed.curves[key][3];
			mixed = next;
		}
		for (const key of rack) {
			const row = mixed.curves[key],
				base = tuning.curves[key][3];
			const original = parallax.curves[key][3];
			const preset = character?.preset[key] ?? original;
			const full = character?.stops[key] ?? preset;
			const value = preset + ((full - preset) * s.stops) / 100;
			const adjusted = base === 0 ? 0 : Math.min(100, Math.max(0, value + base - original));
			row[3] += (base + lock * (adjusted - base) - row[3]) * blend;
		}
		const adjust = (g: GainNode, x: number, lag = 0.14) => g.gain.setTargetAtTime(x, t, lag);
		adjust(output, open, 0.14);
		adjust(room, s.room * 0.015);
		const lift = s.swell * 0.004;
		adjust(power, 1 + lift, 0.16);
		adjust(depthGain, lift, 0.16);
		wave.frequency.setTargetAtTime(1 / s.period, t, 0.25);
		adjust(channels.pulse, s.pulse / 100);
		adjust(channels.tide, s.harmony * 0.008);
		adjust(channels.resolve, s.chord * 0.0072);
		adjust(channels.life, s.chorus * 0.0075);
		const move = t - updated >= 0.16;
		if (move) updated = t;
		for (const [name, make] of parts) {
			let bank = active.get(name);
			const rank = name.startsWith("rim") ? stops ** 1.2 : name.startsWith("class") ? 0.64 + 0.53 * stops : 1;
			const level = character?.levels[name] ?? 0;
			const pipe = name === "principal" || name === "mixture";
			const glass = character?.compact && (name.startsWith("class") || name.startsWith("rim")) ? s.glass / 100 : 1;
			const target = pipe
				? level * stops ** (name === "principal" ? 1 : 1.4)
				: (orbit[name] ?? 0) * (1 - lock) + level * lock * rank * glass;
			if (!bank) {
				if (target <= 0 || !open) continue;
				bank = make();
				active.set(name, bank);
			}
			// Give the first update a shorter attack. Subsequent updates retarget
			// the same gain with the chosen fade, even if the level hasn't changed.
			const lag = (t - onset < 0.02 ? 0.6 : s.fade / 3) * (pipe && stops ? (name === "principal" ? 0.69 : 1.36) : 1);
			if (target !== bank.target || lag !== bank.lag) {
				adjust(bank.gain, target, lag);
				bank.target = target;
				bank.lag = lag;
				bank.silent = t;
			}
			if (!target && t - bank.silent > lag * 8) {
				for (const o of bank.sources) o.stop(t);
				bank.gain.disconnect();
				active.delete(name);
			} else if (move) for (const modulate of bank.motion) modulate(t, clock);
		}
		return { mixed, star };
	}
	function dispose() {
		output.disconnect();
		for (const o of continuous) o.stop();
		for (const bank of active.values()) for (const o of bank.sources) o.stop();
		active.clear();
	}
	return { tick, dispose };
}
const rack: Parameter[] = ["drone", "focus", "chords", "color", "bow", "pad", "rumble", "sub", "cloud", "glass", "haze", "width"];

import { createTidal, type Focus } from "./tidal";
import type { Camera, Vec3 } from "../camera";
import { chimeOf, type Chosen } from "./chime";
import { channels, mixAt, respond, parallax } from "./mix";
import { cameraMotion, smoothStep as ease, soundPosition, systemFocus } from "./motion";

type Channel = (typeof channels)[number];
type Strip = { input: GainNode; hz: AudioParam; pan: AudioParam; send: AudioParam };
export const sampleNames = ["bed", "spark", "flight", "cello", "pad", "radio"] as const;
export type Samples = Record<(typeof sampleNames)[number], AudioBuffer>;

/** Where the flight sample has little but a glassy tone left, and its pitch. */
const ring = { start: 1.6, hz: 2101.6 };

const fadeIn = Float32Array.from({ length: 65 }, (_, i) => ease(i / 64));

// One graph per listening session. All continuous voices start together and
// follow the camera through gain and filter automation, even across stops.
export function createSoundscape(c: BaseAudioContext, { bed, spark, flight, cello, pad, radio }: Samples) {
	const bus = c.createGain(),
		master = c.createGain();
	function loop(b: AudioBuffer, seconds: number) {
		const n = Math.floor(seconds * b.sampleRate),
			len = b.length - n,
			copy = c.createBuffer(b.numberOfChannels, len, b.sampleRate);
		for (let ch = 0; ch < b.numberOfChannels; ch++) {
			const a = b.getChannelData(ch),
				d = copy.getChannelData(ch);
			d.set(a.subarray(n));
			for (let i = 0; i < n; i++) {
				const k = ease(i / n) * Math.PI * 0.5;
				d[len - n + i] = d[len - n + i] * Math.cos(k) + a[i] * Math.sin(k);
			}
		}
		return copy;
	}
	// Mid channel stays fixed. Only the stereo difference changes with scale.
	const narrow = c.createGain(),
		mono = c.createGain(),
		stereoOut = c.createGain();
	mono.channelCount = 1;
	mono.channelCountMode = "explicit";
	bus.connect(mono).connect(narrow).connect(master);
	bus.connect(stereoOut).connect(master);
	const hum = loop(bed, 2.2),
		glints = loop(spark, 1.25);
	// Parallel, dark stereo reflections. The direct signal keeps the low end centered.
	const dry = c.createGain(),
		wet = c.createGain(),
		space = c.createConvolver(),
		tone = c.createBiquadFilter();
	const mixIn = c.createGain(),
		arrive = c.createGain(),
		move = c.createGain();
	const impulse = c.createBuffer(2, Math.floor(c.sampleRate * 2.9), c.sampleRate);
	let seed = 4891;
	function random() {
		seed = (Math.imul(1664525, seed) + 1013904223) >>> 0;
		return seed / 2147483648 - 1;
	}
	for (let ch = 0; ch < 2; ch++) {
		const r = impulse.getChannelData(ch);
		for (let i = 0; i < r.length; i++) {
			const t = i / c.sampleRate;
			r[i] = random() * ease(t / 0.09) * Math.exp(-t * 2.3);
		}
	}
	space.buffer = impulse;
	const diffuse = c.createBiquadFilter();
	diffuse.type = "highpass";
	diffuse.frequency.value = 125;
	mixIn.connect(dry).connect(tone);
	diffuse.connect(space).connect(wet).connect(tone);
	tone.type = "lowpass";
	tone.Q.value = -3;
	tone.connect(bus);
	const rack = {} as Record<Channel, Strip>;
	for (const key of channels) {
		const input = c.createGain(),
			eq = c.createBiquadFilter(),
			stereo = c.createStereoPanner(),
			send = c.createGain();
		eq.type = "lowpass";
		eq.Q.value = -4;

		input.connect(eq).connect(stereo);
		stereo.connect(["motion", "spin", "zoomAir"].includes(key) ? bus : mixIn);
		stereo.connect(send).connect(diffuse);
		rack[key] = { input, hz: eq.frequency, pan: stereo.pan, send: send.gain };
	}
	const strip = (k: Channel) => rack[k].input;
	// The ring of the chime begins in the last rumble of the sample.
	// Only one side of it, because the other is weaker and out of phase.
	const from = Math.floor(ring.start * flight.sampleRate), glass = c.createBuffer(1, flight.length - from, flight.sampleRate);
	glass.copyToChannel(flight.getChannelData(0).subarray(from), 0);
	const clear = c.createBiquadFilter();
	clear.type = "highpass";
	clear.frequency.value = 170;
	arrive.connect(clear).connect(strip("arrival"));
	move.connect(strip("launch"));
	const limiter = c.createDynamicsCompressor();
	limiter.threshold.value = -8;
	limiter.knee.value = 6;
	limiter.ratio.value = 10;
	limiter.attack.value = 0.003;
	limiter.release.value = 0.27;
	const output = c.createGain(), interior = c.createGain(), start = c.createGain();
	start.gain.value = 0;
	interior.gain.value = .41 / .68;
	output.gain.value = .68;
	master.connect(output);
	interior.connect(output);
	output.connect(start).connect(limiter).connect(c.destination);
	let tidal: ReturnType<typeof createTidal> | undefined;
	let heard = 0;
	function layer(buf: AudioBuffer, rate: number, offset: number, lo: number, hi: number, pan = 0, dest: AudioNode = strip("chords")) {
		const s = c.createBufferSource(),
			f = c.createBiquadFilter(),
			hp = c.createBiquadFilter(),
			gain = c.createGain(),
			p = c.createStereoPanner();
		s.buffer = buf;
		s.loop = true;
		s.playbackRate.value = rate;
		f.type = "lowpass";
		hp.type = "highpass";
		f.Q.value = hp.Q.value = -4;
		f.frequency.value = hi;
		hp.frequency.value = lo;
		p.pan.value = pan;
		gain.gain.value = 0;
		s.connect(hp).connect(f).connect(p).connect(gain).connect(dest);
		s.start(0, offset);
		return { gain: gain.gain, detune: s.detune, cut: f.frequency };
	}
	const root = layer(hum, 1, 0, 24, 425, 0, strip("drone"));
	const fifth = layer(hum, 1.5, 5.3, 77, 365, -0.18);
	const octave = layer(hum, 2, 8.7, 98, 410, 0.17);
	// Open fifth, suspended second, suspended fourth, open fifth.
	const intervals = [
		{ rate: 3, index: 0 },
		{ rate: 2.25, index: 1 },
		{ rate: 8 / 3, index: 4 },
	];
	const colors = intervals.map(({ rate, index }) => layer(hum, rate, 2.1 + index * 2, 123, 520, 0.29));
	// A centered upper register keeps the harmony intact when the bass rolls off.
	const center = layer(hum, 4, 3.1, 205, 490, 0, strip("drone"));
	const highFifth = layer(hum, 6, 8.6, 303, 590);
	const highColors = intervals.map(({ rate, index }) => layer(hum, rate * 2, 4 + index * 1.5, 183, 720));
	const mist = [layer(glints, 0.18, 1, 90, 790, -0.64, strip("haze")), layer(glints, 0.251, 4, 138, 890, 0.62, strip("haze"))];
	const shine = layer(glints, 0.75, 2, 370, 4800, 0, strip("glass"));
	const focus = layer(hum, 4, 0, 208, 550, 0, strip("focus"));
	// A continuous stream with two moving bands avoids a repeated attack on long pans.
	const air = c.createBuffer(2, c.sampleRate * 5, c.sampleRate);
	for (let ch = 0; ch < 2; ch++) {
		const d = air.getChannelData(ch);
		for (let i = 0; i < d.length; i++) d[i] = random();
	}
	const flow = c.createBufferSource(),
		lo = c.createBiquadFilter(),
		hi = c.createBiquadFilter();
	const body = c.createGain(),
		edge = c.createGain(),
		wind = c.createGain();
	lo.type = hi.type = "bandpass";
	lo.Q.value = 0.81;
	hi.Q.value = 1.45;
	body.gain.value = edge.gain.value = 0;
	flow.buffer = air;
	flow.loop = true;
	flow.start();
	flow.connect(lo).connect(body).connect(wind);
	flow.connect(hi).connect(edge).connect(wind);
	const windPan = c.createStereoPanner();
	wind.connect(windPan).connect(strip("motion"));
	const breath = layer(glints, 0.37, 3, 120, 1200, -0.14, wind);
	let prevWind = 0,
		prevTime = 0,
		turn = 0,
		zoom = 0,
		prevGlow = 0.5,
		flightLevel = 0;
	const splitLow = [layer(hum, 0.993, 1.2, 34, 195, -0.22, strip("drone")), layer(hum, 1.009, 8.4, 33, 198, 0.22, strip("drone"))];
	const overtone = layer(hum, 3.36, 6, 178, 480, 0.16, strip("chords"));
	const subBus = c.createBiquadFilter();
	subBus.type = "lowpass";
	subBus.frequency.value = 96;
	subBus.Q.value = -2;
	subBus.connect(strip("sub"));
	const subLo = layer(air, 0.66, 0.9, 26, 84, 0, subBus);
	const subHi = layer(air, 0.88, 2.7, 40, 96, 0, subBus);
	const turning = c.createStereoPanner();
	turning.connect(strip("spin"));
	const turnAir = layer(air, 0.49, 3, 105, 550, 0, turning);
	const turnBow = layer(loop(cello, 1.4), 1.5, 1.9, 185, 1000, 0, turning);
	const turnHalo = layer(glints, 0.32, 2, 280, 1450, 0, turning);
	const zoomBed = layer(air, 0.87, 4, 350, 1450, 0, strip("zoomAir"));
	const zoomVeil = layer(glints, 0.59, 3, 240, 1460, 0.2, strip("zoomAir"));
	const sail = layer(glints, 1.4, 3.1, 1030, 5070, -0.04, strip("launch"));
	const cruise = layer(loop(pad, 1.45), 1.5, 5, 310, 1800, 0.2, strip("launch"));
	const wash = layer(glints, 0.34, 0, 120, 1580, 0, strip("haze"));
	const bow = layer(loop(cello, 1.6), 1.003, 1, 80, 3300, 0, strip("bow"));
	const vowel = layer(loop(pad, 2.1), 0.75, 3, 120, 1900, 0, strip("pad"));
	const receiver = layer(loop(radio, 1.2), 0.82, 6.1, 290, 3700, 0, strip("radio"));
	const rumble = layer(air, 0.78, 3.3, 32, 144, 0, strip("rumble"));
	const wobble = (t: number, n: number) =>
		0.53 * Math.sin(t * 1.71 + n) + 0.3 * Math.sin(t * 4.71 + n * 3) + 0.17 * Math.sin(t * 9.13 + n * 7);
	let lastPosition = -1, lastShare = 0, lastTuning = parallax;
	function mix(camera: Camera, v: ReturnType<typeof cameraMotion>, auto: boolean, selected?: Vec3, t = c.currentTime, tuning = parallax, bodyFocus?: Focus) {
		const open = ease((v.share - .09) / .85);
		if (open) {
			tidal ??= createTidal(c, interior);
			heard = t;
		}
		if (tidal) {
			const { mixed, star } = tidal.tick(t, tuning, open, bodyFocus);
			// Match the in-system mix at normal map volume. Both paths still
			// go through the same volume control, mute and limiter.
			master.gain.setTargetAtTime(1 + open * (tuning.tidal.bed * .41 / 52 - 1), t, .32);
			if (open) {
				tuning = mixed;
				const air = 1 - open * (.45 + .484 * star);
				v = { ...v, spin: v.spin * air, yaw: v.yaw * air };
			} else if (t - heard > 2) {
				tidal.dispose();
				tidal = undefined;
			}
		}
		const position = soundPosition(camera.distance, tuning.distances);
		const p = mixAt(position, tuning, v.share);
		const { shape } = p;
		const set = (param: AudioParam, value: number, lag = 0.09) => param.setTargetAtTime(value, t, lag);
		const dt = Math.min(0.25, Math.max(0.001, t - prevTime));
		prevTime = t;

		const smooth = (x: number, y: number, lag: number) => x + (y - x) * (1 - Math.exp(-dt / (y > x ? 0.08 : 0.09 + 0.79 * lag)));
		const amplitude = Math.tanh(Math.hypot(v.pan, v.spin * (p.spin * 2), v.zoom * 0.83) * 1.11);
		// Short automatic approaches can cross many view widths in a frame.
		// Leave room for the cue without softening manual pans.
		prevWind = smooth(prevWind, Math.tanh(v.pan * 1.18) * (auto ? p.flightWind : 1), p.tail);
		turn = smooth(turn, Math.tanh(v.spin * 1.27), p.spinTail);
		zoom = smooth(zoom, Math.tanh(v.zoom * 1.3), p.zoomTail);
		respond(p, prevWind, turn, zoom);
		flightLevel = smooth(flightLevel, auto ? Math.min(1, amplitude * 2) : 0, 0.32);
		prevGlow = p.glow;
		const width = Math.min(1.75, p.width * 2);
		set(narrow.gain, 1 - width, 0.22);
		set(stereoOut.gain, width, 0.22);
		const ns = Math.sqrt(c.sampleRate / 24000);
		set(subLo.gain, ns * 3.5 * p.sub * (1 + 0.28 * p.pulse * wobble(t * 0.31, 1)));
		set(subHi.gain, ns * 1.74 * p.sub * (1 + 0.39 * p.pulse * wobble(t * 0.42, 3)));
		for (const [i, part] of splitLow.entries()) {
			set(part.gain, 0.5 * p.spread * p.drone * (1 + 0.5 * p.pulse * wobble(t * 0.33, 2 + i)));
			set(part.detune, (i ? 1 : -1) * (p.spread * 9 + 5 * wobble(t * 0.3, 3 + i)));
		}
		set(overtone.gain, p.bloom * p.chords * 0.53 * (1 + 0.5 * wobble(t * 0.35, 2)));
		set(turning.pan, p.swirl * 0.84 * Math.tanh(v.yaw * 1.8), 0.2);
		const yaw = turn * p.spin,
			cut = 145 + turn * (160 + 990 * p.spinPitch);
		set(turnAir.gain, ns * 0.34 * yaw * Math.sqrt(360 / cut));
		set(turnAir.cut, cut);
		set(turnBow.gain, 3.6 * yaw * p.spinGrain);
		set(turnBow.detune, 14 * turn * wobble(t, 7));
		set(turnHalo.gain, 0.83 * yaw * turn);
		set(turnHalo.cut, 580 + cut);
		const zoomCut = 420 + zoom * (500 + 2800 * p.zoomPitch);
		set(zoomBed.gain, ns * 0.105 * zoom * p.zoomAir);
		set(zoomBed.cut, zoomCut);
		set(zoomVeil.gain, zoom * p.zoomAir * 0.82);
		set(zoomVeil.detune, Math.tanh(v.depth) * 280, 0.13);
		set(sail.gain, p.swell * flightLevel * 1.25);
		set(sail.detune, amplitude * 290 - 80, 0.3);
		set(cruise.gain, p.swell * flightLevel * 0.45);
		set(cruise.detune, 120 * amplitude - 45, 0.25);
		if (position !== lastPosition || lastTuning !== tuning || lastShare !== v.share) {
			lastShare = v.share;
			lastTuning = tuning;
			for (const key of channels) {
				const s = rack[key];
				set(s.hz, 180 * 58 ** p[`${key}Tone`], 0.065);
				set(s.pan, (p[`${key}Pan`] - 0.5) * 2, 0.065);
				set(s.send, 3.2 * p[`${key}Room`], 0.065);
			}
			lastPosition = position;
		}
		set(bow.gain, 1.85 * p.bow);
		set(vowel.gain, 0.32 * p.pad);
		set(receiver.gain, 0.84 * p.radio);
		set(rumble.gain, 1.04 * p.rumble);
		set(windPan.pan, v.travel * 0.54 * p.slide, 0.16);
		const m = prevWind,
			amount = p.motion * Math.pow(m, 1.04) * (1 + 0.085 * wobble(t, 12));
		const pitch = 90 + m ** 1.32 * (210 + 1380 * p.pitch) * (1 + 0.055 * wobble(t, 11));
		set(lo.frequency, pitch, 0.065);
		set(hi.frequency, 420 + pitch * 2.7, 0.08);
		set(body.gain, ns * 0.29 * amount * Math.sqrt(310 / pitch), 0.065);
		set(edge.gain, ns * 0.154 * p.friction * amount * m ** 0.85, 0.085);
		set(breath.gain, amount * (0.36 + 0.65 * m), 0.1);
		set(breath.cut, 400 + 2400 * m);
		const alignment = v.share > 0 ? 1 : systemFocus(camera, selected);
		set(focus.gain, 0.41 * p.focus * alignment, 0.24);
		const j = p.jitter,
			depth = p.chords;
		set(tone.frequency, 8200 * Math.pow(0.095, p.cloud));
		set(dry.gain, 1 - 0.26 * p.cloud);
		set(wet.gain, 0.18 + 1.85 * p.cloud);
		const lift = 1 - 0.49 * p.sub;
		set(root.gain, p.drone * (0.94 - 0.26 * lift) * (1 + 0.24 * p.pulse * wobble(t * 0.47, 11)), 0.17);
		set(center.gain, lift * p.drone * 0.36, 0.18);
		set(center.detune, 2 * j * wobble(t, 1));
		set(highFifth.gain, lift * depth * 0.35 * p.fifth, 0.18);
		set(highFifth.detune, 6 * j * wobble(t, 2));
		highColors.forEach((v, i) => {
			set(v.gain, lift * depth * shape[i] * 0.36 * p.color, 0.21);
			set(v.detune, 7 * j * wobble(t, 4 + i));
		});
		set(root.cut, 550 - 365 * p.cloud);
		set(root.detune, 3 * j * wobble(t, 1));
		set(fifth.gain, 0.98 * depth * p.fifth);
		set(octave.gain, 0.81 * depth * p.octave);
		set(fifth.detune, 18 * j * wobble(t, 2));
		set(octave.detune, 20 * j * wobble(t, 3));
		colors.forEach((v, i) => {
			set(v.gain, 0.73 * depth * shape[i] * p.color, 0.22);
			set(v.detune, 16 * j * wobble(t, 4 + i));
		});
		mist.forEach((v, i) => {
			set(v.gain, p.haze * (0.6 + 0.3 * j * wobble(t, 9 + i)));
			set(v.detune, 36 * j * wobble(t, 7 + i));
		});
		set(wash.gain, 0.52 * p.haze);
		set(shine.gain, 0.72 * p.glass * (1 + 0.32 * j * wobble(t, 6)));
		set(shine.detune, j * 20 * wobble(t, 8));
		set(move.gain, p.launch);
		set(arrive.gain, p.arrival);
	}
	let active: { sound: AudioBufferSourceNode; gate: GainNode }[] = [];
	function silence(t = c.currentTime) {
		for (const { sound, gate } of active) {
			gate.gain.setTargetAtTime(0, t, 0.05);
			sound.stop(t + 0.25);
		}
		active = [];
	}
	function play(
		dest: AudioNode,
		at: number,
		offset: number,
		length: number,
		rate: number,
		level: number,
		attack: number,
		tail: number,
		buffer = flight,
		sag = 0,
	) {
		const sound = c.createBufferSource(),
			g = c.createGain(),
			gate = c.createGain();
		sound.buffer = buffer;
		sound.playbackRate.value = rate;
		g.gain.value = 0;
		g.gain.setValueAtTime(0, at);
		g.gain.linearRampToValueAtTime(level, at + attack);
		const end = at + length / rate;
		g.gain.setValueAtTime(level, Math.max(at + attack, end - tail));
		g.gain.linearRampToValueAtTime(0, end);
		sound.connect(g).connect(gate).connect(dest);
		sound.start(at, offset, length);
		const item = { sound, gate };
		active.push(item);
		if (sag) {
			sound.detune.setValueAtTime(sag, at);
			sound.detune.linearRampToValueAtTime(-sag, end);
		}
		sound.onended = () => {
			active = active.filter((x) => x !== item);
		};
	}
	let chimed: string | undefined, take = 0;
	function chime(chosen?: Chosen, t = c.currentTime) {
		take = chosen && chosen.address === chimed ? take + 1 : 0;
		chimed = chosen?.address;
		for (const { hz, delay, skip, attack, length, level, pan } of chimeOf(chosen, take)) {
			const place = c.createStereoPanner(), rate = hz / ring.hz, seconds = length * (0.6 + 0.8 * prevGlow);
			place.pan.value = pan;
			place.connect(arrive);
			// The ring fades by about 20 dB in a second of the sample. Sinking by a few
			// cents keeps the echo from swallowing some pitches and swelling others.
			play(place, t + delay, skip, seconds * rate, rate, 4 * level * 10 ** skip, attack, seconds - attack, glass, 7);
		}
	}
	function depart(t = c.currentTime) {
		play(move, t, 1.05, 0.32, 0.73, 0.58, 0.025, 0.18, radio);
		play(move, t, 0.24, 1.19, 1.25, 1.22, 0.18, 0.15);
		play(move, t, 1.46, 0.83, 0.28, 1.29, 0.12, 2.5);
	}
	return {
		mix,
		chime,
		silence,
		depart,
		volume(value: number) { output.gain.setTargetAtTime(value, c.currentTime, 0.035); },
		fade(on: boolean) {
			// A separate gain lets mute interrupt the opening curve at any point.
			if (on) start.gain.setValueCurveAtTime(fadeIn, c.currentTime, 2.4);
			else output.gain.setTargetAtTime(0, c.currentTime, 0.025);
		},
	};
}

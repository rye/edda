import { mixAt as systemView } from "../../orrery/handoff";
import { distances, smoothStep } from "./motion";

// Parallax. Each row goes from wide to regional, local and system.
// Gains, filter settings, sends and motion responses are in percent.
const curves = {
	motion: [10, 31, 33, 26],
	pitch: [23, 47, 52, 46],
	tail: [66, 58, 52, 47],
	spin: [5, 30, 42, 25],
	launch: [49, 43, 43, 41],
	arrival: [14, 24, 30, 35],
	drone: [55, 58, 54, 45],
	chords: [26, 42, 36, 44],
	fifth: [58, 53, 50, 42],
	octave: [43, 36, 39, 55],
	color: [13, 38, 34, 21],
	focus: [0, 0, 6, 77],
	cloud: [94, 71, 52, 16],
	jitter: [12, 32, 28, 3],
	haze: [9, 75, 54, 3],
	glass: [0, 10, 18, 2],
	bow: [8, 34, 20, 5],
	pad: [3, 17, 13, 3],
	rumble: [38, 33, 24, 4],
	radio: [0, 13, 25, 1],
	sub: [94, 49, 35, 12],
	spread: [49, 49, 32, 7],
	pulse: [38, 50, 43, 10],
	width: [15, 55, 80, 55],
	spinPitch: [11, 37, 46, 42],
	spinTail: [58, 65, 62, 48],
	swirl: [12, 50, 72, 55],
	spinGrain: [5, 44, 51, 28],
	zoomAir: [14, 36, 44, 28],
	zoomPitch: [9, 50, 62, 46],
	zoomTail: [55, 58, 52, 46],
	glow: [30, 55, 65, 52],
	slide: [12, 46, 64, 52],
	friction: [12, 33, 43, 42],
	flightWind: [58, 56, 50, 42],
	swell: [53, 48, 42, 36],
	bloom: [10, 33, 19, 6],
	droneTurn: [50, 51, 50, 50],
	rumbleTurn: [51, 54, 55, 51],
	bowTravel: [50, 42, 40, 45],
	bowTurn: [50, 61, 68, 55],
	bowZoom: [50, 46, 45, 50],
	padTurn: [50, 56, 64, 58],
	hazeTravel: [50, 60, 63, 55],
	hazeZoom: [50, 65, 70, 60],
	radioTravel: [50, 38, 29, 45],
	radioZoom: [50, 35, 30, 45],
	glassTurn: [50, 65, 74, 54],
	dronePan: [50, 50, 50, 50],
	droneTone: [82, 82, 82, 82],
	droneRoom: [9, 9, 9, 9],
	chordsPan: [50, 50, 50, 50],
	chordsTone: [79, 79, 79, 79],
	chordsRoom: [26, 26, 26, 26],
	bowPan: [45, 38, 44, 48],
	bowTone: [58, 58, 58, 58],
	bowRoom: [39, 46, 35, 17],
	padPan: [56, 62, 58, 54],
	padTone: [58, 58, 58, 58],
	padRoom: [53, 50, 38, 29],
	focusPan: [50, 50, 50, 50],
	focusTone: [78, 78, 78, 78],
	focusRoom: [27, 20, 15, 9],
	rumblePan: [50, 50, 50, 50],
	rumbleTone: [61, 61, 61, 61],
	rumbleRoom: [8, 8, 8, 8],
	hazePan: [50, 47, 48, 50],
	hazeTone: [75, 75, 75, 75],
	hazeRoom: [48, 48, 48, 48],
	radioPan: [53, 64, 66, 57],
	radioTone: [43, 49, 57, 53],
	radioRoom: [27, 27, 27, 27],
	glassPan: [44, 37, 40, 44],
	glassTone: [80, 80, 80, 80],
	glassRoom: [40, 40, 40, 40],
	motionPan: [50, 50, 50, 50],
	motionTone: [78, 85, 93, 91],
	motionRoom: [10, 10, 10, 10],
	spinPan: [50, 50, 50, 50],
	spinTone: [80, 80, 80, 80],
	spinRoom: [21, 21, 21, 21],
	zoomAirPan: [50, 50, 50, 50],
	zoomAirTone: [80, 80, 80, 80],
	zoomAirRoom: [24, 24, 24, 24],
	subPan: [50, 50, 50, 50],
	subTone: [60, 60, 60, 60],
	subRoom: [5, 5, 5, 5],
	launchPan: [48, 48, 48, 48],
	launchTone: [80, 80, 80, 80],
	launchRoom: [18, 18, 18, 18],
	arrivalPan: [52, 52, 52, 52],
	arrivalTone: [76, 76, 76, 76],
	arrivalRoom: [56, 49, 45, 36],
};

export const channels = ["drone", "chords", "bow", "pad", "focus", "rumble", "haze", "radio", "glass", "motion", "spin", "zoomAir", "sub", "launch", "arrival"] as const;

export type Parameter = keyof typeof curves;
export const parameters = Object.keys(curves) as Parameter[];

export const tidalControls = {
	bed: ["Parallax bed", 24], pulse: ["Power tone", 29], period: ["Pulse cycle (s)", 4, 2, 12],
	swell: ["Pulse swell", 48], harmony: ["System harmony", 70], chord: ["Body chord", 80],
	stops: ["Solar stops", 80], glass: ["Jet cone glass", 60], chorus: ["Life chorus", 74],
	room: ["Room", 68], drift: ["Drift speed", 36], fade: ["Focus fade (s)", 7, 1, 20],
} satisfies Record<string, [string, number, number?, number?]>;
export type TidalKey = keyof typeof tidalControls;
export const tidalKeys = Object.keys(tidalControls) as TidalKey[];
const tidal = Object.fromEntries(tidalKeys.map(key => [key, tidalControls[key][1]])) as Record<TidalKey, number>;

export const parallax = { tidal, distances: [...distances] as number[], chords: [0, 1, 2, 0], curves };
export type Tuning = typeof parallax;

export function mixAt(position: number, tuning = parallax, share = 0) {
	// A direct link can retain a distant map camera behind the system.
	const { detail, backdrop } = systemView(share);
	position += (3 - position) * backdrop;
	const i = Math.min(2, Math.floor(position));
	const weight = smoothStep(position - i);
	const p = {} as Record<Parameter, number>;
	for (const key of parameters) {
		const values = tuning.curves[key];
		p[key] = (values[i] * (1 - weight) + values[i + 1] * weight) / 100;
	}
	// Clear the remaining air as the planets and orbit lines appear.
	// Keep the same voices and preserve any deliberately muted channels.
	p.haze *= 1 - .8 * detail;
	p.glass *= 1 - .7 * detail;
	p.cloud *= 1 - .6 * detail;
	p.sub *= 1 - .45 * detail;
	p.jitter *= 1 - .7 * detail;
	p.focus *= 1 + .15 * detail;
	const shape = [0, 0, 0];
	shape[tuning.chords[i]] += 1 - weight;
	shape[tuning.chords[i + 1]] += weight;
	return { ...p, shape };
}

// A neutral response is 50. Scale by remaining headroom on the way up.
export function respond(p: ReturnType<typeof mixAt>, pan: number, turn: number, zoom: number) {
	const sum = Math.max(1, pan + turn + zoom);
	for (const key of ["drone", "rumble", "bow", "pad", "haze", "radio", "glass"] as const) {
		const delta = (pan * response(key + "Travel") + turn * response(key + "Turn") + zoom * response(key + "Zoom")) * 2 / sum;
		p[key] += delta * (delta > 0 ? 1 - p[key] : p[key]);
	}
	function response(key: string) {
		return (p[key as Parameter] ?? .5) - .5;
	}
}

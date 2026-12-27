import { starKey, stars } from "./voices";

/** The system that a chime is for. */
export interface Chosen {
	address: string;
	/** The class of its main star, if the page has it already. */
	starClass?: string;
}

/** One soft stroke of glass. Times are in seconds. */
export interface Stroke {
	hz: number;
	/** How long after the start of the chime it begins. */
	delay: number;
	/** How far into the ring of the sample it begins. */
	skip: number;
	attack: number;
	length: number;
	level: number;
	pan: number;
}

// The drone always holds D and A, and adds another A, an E or a G, depending on the
// scale of the map. Inside a system, most stars bring an F sharp. D, E, A and B are the
// notes of the scale of D without a semitone or a tritone to any of these.
// Semitones above the D at 587 Hz:
export const notes = [-5, -3, 0, 2, 7, 9, 12, 14];
/** The first note is never one of the two lowest, which sound dull alone. */
const leads = notes.slice(2);
/** Thirds, fourths, fifths, sixths and octaves. The rest rub against each other. */
const pleasant = [3, 4, 5, 7, 8, 9, 12];
const counts = [1, 2, 2, 3];
const pitch = (note: number) => 587.33 * 2 ** (note / 12);
/** The highest overtone. Anything above it gets shrill. */
const highest = 1770;

/** Numbers from 0 to 1 that depend on every character of the text. */
function numbers(text: string) {
	let seed = 0x811c9dc5;
	for (let i = 0; i < text.length; i++) seed = Math.imul(seed ^ text.charCodeAt(i), 0x01000193);
	return () => {
		seed = (seed + 0x6d2b79f5) | 0;
		let x = Math.imul(seed ^ seed >>> 15, seed | 1);
		x ^= x + Math.imul(x ^ x >>> 7, x | 61);
		return ((x ^ x >>> 14) >>> 0) / 4294967296;
	};
}

/** From -1 for the warmest voices to 1 for glass. Undefined for classes without a voice. */
function colorOf(starClass?: string) {
	const key = starKey(starClass ?? "");
	if (!Object.hasOwn(stars, key)) return;
	// Otherwise it is how strong the high pipes are in the star's voice.
	return key === "DA" || key === "N" ? 1 : stars[key][0][1] * 1.5 - 1;
}

/**
 * The chime of a system. Its address decides the notes, so that a system always has the
 * same ones and its neighbors have others. The star only colors them. `take` counts how
 * often the same system was chosen in a row, and changes the touch a little.
 */
export function chimeOf(chosen?: Chosen, take = 0): Stroke[] {
	const address = chosen?.address ?? "";
	const random = numbers(address), touch = numbers(`${address} ${take}`);
	const pick = <T,>(from: readonly T[]) => from[Math.floor(random() * from.length)];
	/** A number around the middle. */
	const around = (middle: number, by: number) => middle + (random() * 2 - 1) * by;
	const nudge = (by: number) => take ? (touch() * 2 - 1) * by : 0;

	const count = pick(counts), played = [pick(leads)];
	while (played.length < count) played.push(pick(notes.filter(note => played.every(other => pleasant.includes(Math.abs(note - other))))));
	const own = around(0, .35), color = colorOf(chosen?.starClass) ?? own;
	const middle = around(0, .28), side = random() < .5 ? -1 : 1, skip = random() * .12;
	const attack = .1 - .04 * color;
	let delay = 0;
	const strokes = played.map((note, i): Stroke => {
		if (i) delay += around(.17, .07) + nudge(.012);
		return {
			hz: pitch(note + nudge(.04)), delay, skip, attack, length: around(2.3, .4) - .3 * color,
			level: (i ? .72 : 1) * (1 + nudge(.05)), pan: middle + side * (i % 2 ? .14 : -.14),
		};
	});
	// Warm chimes add the octave below the first note. Bright ones add the octave above the lowest.
	const base = color < 0 ? strokes[0] : strokes.reduce((a, b) => b.hz < a.hz ? b : a);
	const partial = base.hz * (color < 0 ? .5 : 2);
	if (partial < highest) strokes.push({ ...base, hz: partial, level: base.level * Math.abs(color) * .5, pan: -base.pan });
	// More notes are not louder than one, and high notes not louder than low ones.
	const total = Math.hypot(...strokes.map(({ level }) => level));
	return strokes.map(stroke => ({ ...stroke, level: stroke.level / total * (stroke.hz / 880) ** -.15 }));
}

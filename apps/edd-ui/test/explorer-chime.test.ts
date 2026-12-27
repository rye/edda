import { expect, test } from "bun:test";
import { chimeOf, notes, type Stroke } from "../src/next/explorer/audio/chime";

const base = 2_008_132_031_314n;
/** Addresses as in the game: neighbors differ in a few low bits, others in a few high ones. */
const addresses = Array.from({ length: 6000 }, (_, i) => String(i % 2 ? base + (BigInt(i) << 3n) : base + (BigInt(i) << 37n)));
/** Semitones above the D at 587 Hz. */
const semitone = ({ hz }: Stroke) => Math.round(12 * Math.log2(hz / 587.33));
/** The notes without the octave that colors them, which starts with one of them. */
const melody = (strokes: Stroke[]) => strokes.filter((stroke, i) => !i || stroke.delay > strokes[i - 1].delay).map(semitone);
const chimes = addresses.map(address => chimeOf({ address }));

test("a system always has the same chime, and its neighbors have others", () => {
	expect(chimeOf({ address: "1001" })).toEqual(chimeOf({ address: "1001" }));
	const same = chimes.filter((chime, i) => i > 1 && JSON.stringify(chime) === JSON.stringify(chimes[i - 2])).length;
	expect(same).toBe(0);
	expect(new Set(chimes.map(chime => melody(chime).join())).size).toBeGreaterThan(50);
	// A place that has no system chimes too.
	expect(chimeOf().length).toBeGreaterThan(0);
});

test("addresses that differ in a few bits spread evenly over the choices", () => {
	for (const half of [0, 1]) {
		const some = chimes.filter((_, i) => i % 2 === half).map(melody);
		const share = (is: (notes: number[]) => boolean) => some.filter(is).length / some.length;
		for (const [count, expected] of [[1, .25], [2, .5], [3, .25]]) expect(Math.abs(share(notes => notes.length === count) - expected)).toBeLessThan(.035);
		for (const lead of notes.slice(2)) expect(Math.abs(share(([first]) => first === lead) - 1 / 6)).toBeLessThan(.035);
		for (const note of notes) expect(share(notes => notes.includes(note))).toBeGreaterThan(.08);
		// Some rise and some fall.
		expect(share(([first, second]) => second > first)).toBeGreaterThan(.2);
		expect(share(([first, second]) => second < first)).toBeGreaterThan(.2);
	}
});

test("every note fits each chord of the drone and the notes that it sounds with", () => {
	// D, A, E and G of the drone, and the F sharp of the stars.
	for (const held of [0, 7, 2, 5, 4]) for (const note of notes) expect([1, 6, 11]).not.toContain((((note - held) % 12) + 12) % 12);
	for (const chime of chimes) {
		const played = melody(chime);
		played.forEach((a, i) => played.slice(i + 1).forEach(b => expect([3, 4, 5, 7, 8, 9, 12]).toContain(Math.abs(a - b))));
	}
});

test("chimes stay short, soft and even, and are never shrill", () => {
	for (const starClass of [undefined, "M", "O", "DA", "neutron_star", "black_hole"]) for (const address of addresses.slice(0, 500)) {
		const chime = chimeOf({ address, starClass }, 3);
		expect(chime.length).toBeLessThanOrEqual(4);
		for (const { hz, delay, attack, length, level, pan } of chime) {
			expect(hz).toBeGreaterThan(200);
			expect(hz).toBeLessThan(1775);
			expect(delay + length).toBeLessThan(3.6);
			expect(attack).toBeGreaterThan(.05);
			expect(level).toBeLessThan(1.25);
			expect(Math.abs(pan)).toBeLessThan(.5);
		}
		// The same power for one note and for three, but for the cut that high notes get.
		expect(Math.hypot(...chime.map(({ hz, level }) => level * (hz / 880) ** .15))).toBeCloseTo(1);
	}
	const level = (hz: number) => chimes.flat().filter(stroke => Math.abs(stroke.hz - hz) < 1).reduce((most, stroke) => Math.max(most, stroke.level), 0);
	expect(level(1318.5)).toBeLessThan(level(659.3));
});

test("the star colors a chime but leaves its notes, and giants sound like their class", () => {
	const own = (starClass?: string) => chimeOf({ address: "1001", starClass });
	const attack = (starClass?: string) => own(starClass)[0].attack;
	for (const starClass of ["M", "G", "O", "DA", "neutron_star"]) expect(melody(own(starClass))).toEqual(melody(own()));
	expect(attack("M")).toBeGreaterThan(attack("G"));
	expect(attack("G")).toBeGreaterThan(attack("DA"));
	expect(own("K_giant")).toEqual(own("K"));
	expect(own("DQ")).toEqual(own("neutron_star"));
	for (const unknown of ["black_hole", "toString", ""]) expect(own(unknown)).toEqual(own());
	for (const address of addresses.slice(0, 200)) {
		const lowest = (starClass: string) => Math.min(...chimeOf({ address, starClass }).map(({ hz }) => hz));
		expect(lowest("M")).toBeLessThanOrEqual(lowest("DA"));
	}
});

test("the same system twice in a row differs by a touch", () => {
	for (const address of addresses.slice(0, 200)) {
		const [first, again, third] = [0, 1, 2].map(take => chimeOf({ address }, take));
		expect(again).not.toEqual(first);
		expect(third).not.toEqual(again);
		expect(again.length).toBe(first.length);
		again.forEach((stroke, i) => {
			expect(Math.abs(1200 * Math.log2(stroke.hz / first[i].hz))).toBeLessThan(4.1);
			expect(Math.abs(stroke.delay - first[i].delay)).toBeLessThan(.03);
			expect(Math.abs(20 * Math.log10(stroke.level / first[i].level))).toBeLessThan(1);
		});
	}
});

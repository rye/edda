import { expect, test } from "bun:test";
import { shipSymbols } from "../src/next/names/ships";
import { drawing, frame, solids } from "../src/next/ui/ship-model";
import { shapes, unknown, type ShipShape } from "../src/next/ui/ship-shapes";

const all: [string, ShipShape][] = [...Object.entries(shapes), ["unknown", unknown]];
const corners = (shape: ShipShape) => solids(shape).flatMap(({ loops }) => loops.flat());
const named = (wrong: (shape: ShipShape) => boolean) => all.filter(([, shape]) => wrong(shape)).map(([name]) => name);

test("every known ship has a shape, and every shape is of a known ship", () => {
	expect(Object.keys(shapes).toSorted()).toEqual([...shipSymbols].toSorted());
});

test("no two ships share a shape, not even related ones", () => {
	const parts = all.map(([, shape]) => JSON.stringify(shape.parts));
	expect(new Set(parts).size).toBe(all.length);
	expect(new Set(all.map(([, shape]) => JSON.stringify(drawing(shape).faces))).size).toBe(all.length);
});

test("shapes are whole: finite numbers, full corners, and cuts that match", () => {
	const numbers = (value: unknown): unknown[] => Array.isArray(value) ? value.flatMap(numbers) : typeof value === "string" ? [] : [value];
	expect(named(({ size, parts, engines }) => !numbers([size, parts, engines]).every(Number.isFinite))).toEqual([]);
	expect(named(({ parts }) => parts.some(([kind, ...rows]) => {
		if (kind === "plates") return rows[0]!.length !== 2 || rows[1]!.length % 3 !== 0 || rows[1]!.length < 9;
		if (kind === "lines" || kind === "pane") return rows.some(row => row.length % 2 !== 0 || row.length < 4);
		return rows.length < 2 || rows.some(row => row.length % 2 !== 1 || row.length !== rows[0]!.length);
	}))).toEqual([]);
});

test("both sides of a ship are alike", () => {
	const key = ([x, y, z]: readonly number[], side = 1) => [x!, y! * side, z!].map(value => (Math.round(value * 1e6) + 0) / 1e6 + 0).join();
	expect(named(shape => {
		const places = new Set(corners(shape).map(corner => key(corner)));
		return corners(shape).some(corner => !places.has(key(corner, -1)));
	})).toEqual([]);
});

test("a ship is exactly as long, wide and high as it says", () => {
	expect(named(shape => shape.size.some((size, axis) => {
		const values = corners(shape).map(corner => corner[axis]!);
		return Math.abs(Math.max(...values) - size / 2) > 1e-6 || Math.abs(Math.min(...values) + size / 2) > 1e-6;
	}))).toEqual([]);
});

test("a drawing has only numbers and stays inside its frame", () => {
	expect(named(shape => {
		const { faces, panes, strokes, shadow, engines, floor, reach } = drawing(shape);
		const paths = [...faces, ...strokes].map(({ d }) => d).concat(panes);
		const outside = paths.some(d => (d.match(/-?[\d.]+/g) ?? []).some((number, index) => Math.abs(Number(number)) > frame[index % 2]! / 2));
		const sound = [...paths, shadow].every(d => /^(?:[ML]-?[\d.]+ -?[\d.]+|Z)+$/.test(d)) && [...engines.flatMap(({ cx, cy, r }) => [cx, cy, r]), ...floor, reach].every(Number.isFinite);
		return outside || !sound;
	})).toEqual([]);
});

test("a hull hides what is behind it, and shows what stands out", () => {
	/** A block from one place along the length to another, as a share of the ship's width and height. */
	const block = (from: number, to: number, share: number): ShipShape["parts"][number] => ["body", [from, share, share, share, 0], [to, share, share, share, 0]];
	const lines = (...parts: ShipShape["parts"]) => drawing({ size: [10, 10, 10], parts, engines: [] }).strokes;
	expect(lines(block(0, 100, 100), block(40, 60, 50))).toEqual(lines(block(0, 100, 100)));
	const low: ShipShape["parts"][number] = ["body", [0, 100, 50, 100, 0], [100, 100, 50, 100, 0]];
	expect(lines(low, block(40, 60, 100))).not.toEqual(lines(low, block(40, 60, 50)));
});

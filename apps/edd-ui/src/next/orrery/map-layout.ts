/**
 * Where everything is on the flat map: a line for each star, with its planets on it in
 * order. Moons hang below their planet on a line of their own, what orbits a moon is
 * to the right of it, and so on in turns. Nothing is to scale, but what is larger is
 * drawn larger.
 *
 * It is worked out along and across the line of a star. On a narrow screen that line
 * runs down instead, and all of it is turned over.
 */
import { isOnGround, whereIs } from "../places/whereabouts";
import { stationName } from "../places/names";
import { landable, surfacePorts } from "./facts";
import { radiusKm, ringReach } from "./layout";
import { hasStar, kmPerAu, type Entry, type Ring, type SystemModel, type SystemStation } from "./system";

export type MapBody = {
	readonly index: number;
	x: number;
	y: number;
	readonly r: number;
	/** Half of what it takes across and down the screen, with its rings. */
	readonly halfX: number;
	readonly halfY: number;
	/** The star that lights it, or -1. */
	readonly star: number;
	/** 0 on the line of a star, 1 below a planet, and so on. */
	readonly level: number;
	/** Whether a line leaves it to the right, where its name would be. */
	readonly branch: boolean;
};
/** The name of a pair of stars, on the bracket that joins them. */
export type MapPair = {
	readonly index: number;
	readonly x: number;
	readonly y: number;
	readonly r: number;
	readonly halfX: number;
	readonly halfY: number;
	/** What it joins, in the order of the map: stars or other pairs. */
	readonly joins: readonly [number, number];
	/** The pair that this one is a part of, or -1. */
	readonly within: number;
};
export type MapStation = {
	/** The first of the stations that share this mark. */
	readonly station: SystemStation;
	readonly rest: readonly SystemStation[];
	/** Whether it is for all that is on the surface of its body. */
	readonly ground: boolean;
	/** Where its name is. */
	readonly side: NameSide;
	/** The body that it orbits, or -1. */
	readonly host: number;
	x: number;
	y: number;
	readonly r: number;
};
export type MapBelt = { readonly star: number; readonly ring: Ring; x: number; y: number; readonly wide: number; readonly high: number };
export type MapLink = { readonly kind: "line" | "pair"; readonly points: readonly { x: number; y: number }[] };
export type MapNote = { readonly text: string; x: number; y: number };
/** Bodies on one line. The first is the one that the others orbit, unless that is no body. */
export type MapLine = { readonly along: "x" | "y"; readonly bodies: readonly number[] };
export type Chart = {
	readonly bodies: ReadonlyMap<number, MapBody>;
	readonly pairs: ReadonlyMap<number, MapPair>;
	readonly stations: readonly MapStation[];
	readonly belts: readonly MapBelt[];
	readonly links: readonly MapLink[];
	readonly notes: readonly MapNote[];
	readonly lines: readonly MapLine[];
	/** The first body of each line of a star, from the top. */
	readonly rows: readonly number[];
	/** Whether the lines of the stars run down the screen. */
	readonly down: boolean;
	readonly left: number;
	readonly top: number;
	readonly right: number;
	readonly bottom: number;
	/** Whether it leaves room for the names of stations. Those of bodies always have some. */
	readonly names: boolean;
};

type Box = { a0: number; a1: number; c0: number; c1: number };
type Point = { a: number; c: number };
type Part =
	| { kind: "body"; a: number; c: number; index: number; r: number; star: number; level: number; branch: boolean }
	| { kind: "station"; a: number; c: number; r: number; stations: readonly SystemStation[]; host: number; ground: boolean; side: NameSide }
	| { kind: "belt"; a: number; c: number; ring: Ring; star: number; wide: number; high: number }
	| { kind: "joint"; a: number; c: number; index: number; halfX: number; halfY: number }
	| { kind: "note"; a: number; c: number; text: string }
	| { kind: "line" | "pair"; points: Point[] };
/** Something with all that hangs on it. Its own middle is at 0, 0. */
type Block = { parts: Part[]; boxes: Box[]; /** How far along its line the last body is. */ end: number };
type Sizes = { /** The height of the view that everything is a part of. */ unit: number; star: number; body: number; gap: number; /** How large names are on the map, which the first view may show smaller. */ text: number };

const solarRadius = 695_700;
const earthRadius = 6_371;
const clamp = (value: number, low: number, high: number) => Math.min(high, Math.max(low, value));
/** More stations than this share a mark. */
const mostStations = 5;
/** So do more ports and settlements on one body than this. */
const mostGround = 3;
/** What the marks above a body take: the arc, and the towers on it. */
const marks = { arc: 5, towers: 8 };
/** Half of what a body takes across and down the screen, in radii of it: rings are drawn at a slant, and up to 3 times as wide. */
const spans = (entry: Entry) => {
	const reach = Math.min(3, ringReach(entry));
	return { x: Math.max(1, reach), y: Math.max(1, reach * 0.4) };
};
/** Even the largest system starts no smaller than this, and goes on past the edges instead. */
export const leastFirst = 0.62;
/** The width of a letter of a name, about. */
const letter = 7;

/** The words beside the mark for all that is on the surface of a body. */
export const groundText = (count: number) => `${count} on the surface`;
/** The words beside the mark that several stations share, after those with a mark of their own. */
export const moreText = (stations: readonly SystemStation[]) =>
	`${stations.length} more${stations.every(isOnGround) ? "" : stations.every(station => whereIs(station) === "space") ? " stations" : " ports"}`;

/** The radius on the map of a body, as a part of the height of the view. */
export function mapRadius(entry: Entry) {
	const km = radiusKm(entry);
	return entry.kind === "star" ? 0.145 * clamp((km / solarRadius) ** 0.24, 0.42, 1.18) : clamp(0.0112 * (km / earthRadius) ** 0.68, 0.0036, 0.07);
}


const move = (block: Block, a: number, c: number): Block => {
	for (const part of block.parts) {
		for (const point of "points" in part ? part.points : [part]) [point.a, point.c] = [point.a + a, point.c + c];
	}
	for (const box of block.boxes) [box.a0, box.a1, box.c0, box.c1] = [box.a0 + a, box.a1 + a, box.c0 + c, box.c1 + c];
	return block;
};
const join = (into: Block, block: Block) => {
	into.parts.push(...block.parts);
	into.boxes.push(...block.boxes);
	return into;
};
/** How far along or across `next` has to move to be `gap` past all of `before` that is in its way. */
function past(before: readonly Box[], next: readonly Box[], gap: number, way: "a" | "c", side = gap) {
	let by = -Infinity;
	for (const one of before) for (const two of next) {
		const beside = way === "a" ? one.c0 < two.c1 + side && two.c0 < one.c1 + side : one.a0 < two.a1 + side && two.a0 < one.a1 + side;
		if (beside) by = Math.max(by, way === "a" ? one.a1 + gap - two.a0 : one.c1 + gap - two.c0);
	}
	return by;
}
/** Where the map goes down the screen, such a text stands in up to four lines above what it is about, and is this wide. */
const noteAbove = 73, noteWide = 88;

function build(model: SystemModel, { unit, star: starSize, body: bodySize, gap: gapSize, text: textSize }: Sizes, down: boolean, names: boolean) {
	const { entries, orrery: { nodes } } = model;
	const lines: MapLine[] = [];
	const rows: number[] = [];
	const pitch = unit * (names ? 0.05 : 0.042) * clamp(bodySize, 0.8, 1.1);
	const iconSize = clamp(unit * 0.0125, 7, 11);
	const radius = (index: number) => {
		const entry = entries[index]!;
		return Math.max(entry.moon ? 2.6 : 3.2, mapRadius(entry) * unit * (entry.kind === "star" ? starSize : bodySize));
	};
	const halves = (index: number) => {
		const r = radius(index);
		const entry = entries[index]!;
		const span = spans(entry);
		const mark = !landable(entry) ? 0 : r + marks.arc + (surfacePorts(entry).length ? marks.towers * textSize : 0);
		return [r * span.x, Math.max(r * span.y, mark)] as const;
	};
	const half = (index: number) => {
		const [x, y] = halves(index);
		return down ? { a: y, c: x } : { a: x, c: y };
	};
	const way = (level: number) => (level % 2 === 0) !== down ? "x" as const : "y" as const;
	/** Names are above what is on a line across the screen, and beside what is on one down the screen. */
	const sideOf = (level: number, branch: boolean): NameSide => way(level) === "x" ? "above" : branch || level === 0 ? "left" : "right";
	/** The room for a name, on that side of a mark. */
	const nameBox = (text: string, side: NameSide, a: number, c: number): Box[] => {
		if (!text) return [];
		const width = (text.length * letter + 6) * textSize, high = 9 * textSize;
		const [halfX, halfY] = down ? [c, a] : [a, c];
		const [x0, x1, y0, y1] = side === "above" ? [-width / 2, width / 2, -halfY - 22 * textSize, 0]
			: side === "below" ? [-width / 2, width / 2, 0, halfY + 22 * textSize]
			: side === "left" ? [-halfX - width - 7 * textSize, 0, -high, high] : [0, halfX + width + 5 * textSize, -high, high];
		return [down ? { a0: y0, a1: y1, c0: x0, c1: x1 } : { a0: x0, a1: x1, c0: y0, c1: y1 }];
	};
	const nameOf = (index: number) => entries[index]!.name === model.name ? "" : entries[index]!.name;

	const bodyBlock = (index: number, star: number, level: number): Block => {
		const { a, c } = half(index);
		const { children, stations } = entries[index]!;
		const branch = way(level) === "y" && children.length + stations.length > 0;
		return {
			parts: [{ kind: "body", a: 0, c: 0, index, r: radius(index), star, level, branch }],
			boxes: [{ a0: -a, a1: a, c0: -c, c1: c }, ...nameBox(nameOf(index), sideOf(level, branch), a, c)], end: 0,
		};
	};
	/** `last` says that its line ends there. */
	const stationBlock = (stations: readonly SystemStation[], host: number, level: number, ground: boolean, last: boolean): Block => {
		const side = way(level) === "y" || last ? "right" : "below";
		const text = ground ? groundText(stations.length) : !names ? "" : stations.length > 1 ? moreText(stations) : stationName(stations[0]!);
		return {
			parts: [{ kind: "station", a: 0, c: 0, r: iconSize, stations, host, ground, side }],
			boxes: [{ a0: -iconSize, a1: iconSize, c0: -iconSize, c1: iconSize }, ...nameBox(text, side, iconSize, iconSize)], end: 0,
		};
	};
	const stationBlocks = (stations: readonly SystemStation[], host: number, level: number, last = false) => {
		const ground = stations.filter(isOnGround), above = stations.filter(station => !isOnGround(station));
		const many = host >= 0 && ground.length > mostGround;
		const others = many ? above : [...above, ...ground];
		const alone = others.length > mostStations ? others.slice(0, mostStations - 1) : others;
		const rest = others.slice(alone.length);
		const marks = [...alone.map(station => ({ stations: [station], ground: false })), ...rest.length ? [{ stations: rest, ground: false }] : [], ...many ? [{ stations: ground, ground: true }] : []];
		return marks.map((mark, place) => stationBlock(mark.stations, host, level, mark.ground, last && place === marks.length - 1));
	};
	/** The bodies that a line goes on to, where a pair stands for both of its bodies. */
	const members = (index: number): number[] => entries[index]!.kind === "barycenter" ? entries[index]!.children.flatMap(members) : [index];

	/** A body with all that orbits it. `level` 0 is on the line of a star, 1 below a planet, and so on. */
	const whole = (index: number, star: number, level: number): Block => {
		const entry = entries[index]!;
		if (entry.kind === "barycenter") return pair(index, star, level);
		const block = bodyBlock(index, star, level);
		return hang(block, index, [...stationBlocks(entry.stations, index, level + 1, !entry.children.length), ...entry.children.map(child => whole(child, star, level + 1))], level + 1, entry.children);
	};
	/** Hangs blocks on a body, on a line of their own. */
	const hang = (block: Block, owner: number, items: Block[], level: number, children: readonly number[], from = 0): Block => {
		if (!items.length) return block;
		const along = level % 2 === 0;
		let at = from;
		// Even steps, unless something is too large for them.
		for (const item of items) {
			at = Math.max(at + pitch, past(block.boxes, item.boxes, unit * 0.008, along ? "a" : "c", along ? unit * 0.006 : 0));
			const end = item.end;
			join(block, move(item, along ? at : 0, along ? 0 : at));
			at += along ? end : 0;
			if (!along) at = Math.max(at, ...item.parts.map(part => part.kind === "body" && Math.abs(part.a) < 1 && part.level === level ? part.c : at));
		}
		block.parts.unshift({ kind: "line", points: [{ a: 0, c: 0 }, along ? { a: at, c: 0 } : { a: 0, c: at }] });
		const bodies = [...owner >= 0 ? [owner] : [], ...children.flatMap(members)];
		if (bodies.length > 1) lines.push({ along: way(level), bodies });
		return block;
	};
	/** Two that circle each other, next to each other on the same line, and joined. */
	const pair = (index: number, star: number, level: number): Block => {
		const { children, stations } = entries[index]!;
		const paired = children.filter(child => nodes[child]!.partner >= 0);
		const both = paired.length ? paired : children.slice(0, 2);
		const others = children.filter(child => !both.includes(child));
		const along = level % 2 === 0;
		const block: Block = { parts: [], boxes: [], end: 0 };
		const extra = others.length || stations.length ? hang({ parts: [], boxes: [], end: 0 }, -1, [...stationBlocks(stations, index, level + 1), ...others.map(child => whole(child, star, level + 1))], level + 1, others) : undefined;
		const middles: number[] = [];
		let far = 0;
		for (const child of both) {
			const next = whole(child, star, level);
			const at = middles.length ? Math.max(past(block.boxes, next.boxes, unit * 0.014, along ? "a" : "c"), middles.at(-1)! + pitch * (extra ? 2 : 0.8)) : 0;
			middles.push(at + next.end / 2);
			far = at + next.end;
			join(block, move(next, along ? at : 0, along ? 0 : at));
		}
		block.end = far;
		if (both.length > 1) {
			const edge = 4 + Math.max(...both.flatMap(members).flatMap(one => bodyBlock(one, star, level).boxes.map(box => along ? -box.c0 : -box.a0)));
			// A pair of pairs has its bracket outside of theirs.
			const deep = both.some(child => entries[child]!.kind === "barycenter") ? 2 : 1;
			const out = -(edge + unit * 0.014 * deep), foot = -(edge + (deep - 1) * unit * 0.014);
			const [from, to] = [middles[0]!, middles.at(-1)!];
			const bracket = [[from, foot], [from, out], [to, out], [to, foot]] as const;
			block.parts.push({ kind: "pair", points: bracket.map(([one, two]) => along ? { a: one, c: two } : { a: two, c: one }) });
			block.boxes.push(along ? { a0: from, a1: to, c0: out - 2, c1: foot } : { a0: out - 2, a1: foot, c0: from, c1: to });
		}
		if (extra) {
			const middle = (middles[0]! + middles.at(-1)!) / 2;
			join(block, move(extra, along ? middle : 0, along ? 0 : middle));
		}
		return block;
	};

	/** The line of a star, or of what orbits several of them together. */
	const row = (index: number, star: number, from: number): Block => {
		const entry = entries[index]!;
		const alone = entry.kind === "barycenter";
		const block: Block = alone ? { parts: [], boxes: [{ a0: from, a1: widest, c0: -1, c1: 1 }], end: 0 } : bodyBlock(index, index, 0);
		type Item = { at: number; block: Block; big: number; belt?: boolean };
		const planets = entry.children.filter(child => !hasStar(model, child));
		const items: Item[] = [
			...entry.belts.map(ring => {
				const [wide, high] = [unit * 0.022, unit * 0.105];
				return {
					at: (ring.inner_radius_km! + ring.outer_radius_km!) / 2 / kmPerAu, big: 0, belt: true,
					block: { parts: [{ kind: "belt" as const, a: 0, c: 0, ring, star: index, wide, high }], boxes: [{ a0: -wide / 2, a1: wide / 2, c0: -high, c1: high }], end: 0 },
				};
			}),
			...planets.map(child => {
				const { semiMajorAxis } = nodes[child]!;
				return { at: Number.isFinite(semiMajorAxis) ? semiMajorAxis : Infinity, block: whole(child, star, 0), big: Math.max(...members(child).map(radius)) };
			}),
		].sort((a, b) => a.at - b.at);
		items.unshift(...stationBlocks(entry.stations, index, 1).map(one => ({ at: 0, block: one, big: 0 })));
		let at = alone ? from : 0;
		let last = alone ? 0 : radius(index) * 0.5;
		let start = at;
		for (const item of items) {
			const gap = gapSize * (unit * 0.016 + 0.42 * (last + item.big));
			at = Math.max(past(block.boxes, item.block.boxes, gap, "a", unit * 0.004), at);
			const { end } = item.block;
			join(block, move(item.block, at, 0));
			if (item.belt) {
				// The line leaves out the rocks.
				if (at - unit * 0.02 > start) block.parts.unshift({ kind: "line", points: [{ a: start, c: 0 }, { a: at - unit * 0.02, c: 0 }] });
				start = at + unit * 0.02;
			}
			at += end;
			last = item.big;
		}
		if (at > start) block.parts.unshift({ kind: "line", points: [{ a: start, c: 0 }, { a: at, c: 0 }] });
		const bodies = [...alone ? [] : [index], ...planets.flatMap(members)];
		if (bodies.length) {
			lines.push({ along: way(0), bodies });
			rows.push(bodies[0]!);
		}
		return block;
	};

	const all: Block = { parts: [], boxes: [], end: 0 };
	const rowGap = unit * 0.05;
	let bottom = 0;
	/** Puts a line below those that are already there. Returns where. */
	const put = (block: Block) => {
		const at = all.boxes.length ? Math.max(past(all.boxes, block.boxes, rowGap, "c", unit), bottom + unit * 0.06) : 0;
		join(all, move(block, 0, at));
		bottom = at;
		return at;
	};
	const starsOf = (index: number) => entries[index]!.children.filter(child => hasStar(model, child));
	const depthOf = (index: number): number => {
		const stars = starsOf(index);
		return stars.length ? 1 + Math.max(...stars.map(depthOf)) : 0;
	};
	const widest = Math.max(unit * 0.03, ...entries.filter(({ kind }) => kind === "star").map(({ index }) => radius(index)));
	/** Half of what the name of a pair takes across and down the screen. */
	const pairHalves = (index: number) => [(entries[index]!.name.length * letter + 14) / 2 * textSize, 10 * textSize] as const;
	const halfAt = (depth: number) => Math.max(0, ...entries.filter(({ index, pair }) => pair && depthOf(index) === depth).map(({ index }) => pairHalves(index)[down ? 1 : 0]));
	const brackets = [-widest - unit * 0.012];
	/** Each bracket is clear of the names on the next ones. */
	const bracketAt = (depth: number): number => brackets[depth] ??= bracketAt(depth - 1) - Math.max(unit * 0.026, halfAt(depth) + 4, depth > 1 ? halfAt(depth - 1) + 4 : 0);
	/** All stars from here on down, a line for each. Returns where the bracket around them is met from outside. */
	const group = (index: number, star: number): Point => {
		const entry = entries[index]!;
		const stars = starsOf(index);
		const alone = entry.kind === "barycenter";
		const depth = depthOf(index);
		const joints: Point[] = [];
		if (!alone) joints.push({ a: -radius(index), c: put(row(index, index, 0)) });
		const met = new Map<number, number>();
		for (const child of stars) {
			const joint = group(child, entries[child]!.kind === "star" ? child : star);
			joints.push(joint);
			met.set(child, joint.c);
		}
		const a = bracketAt(depth);
		if (alone && (entry.children.length > stars.length || entry.stations.length || entry.belts.length)) {
			joints.push({ a: a + unit * 0.02, c: put(row(index, star, a)) });
		}
		if (joints.length < 2) return joints[0] ?? { a: 0, c: 0 };
		const [first, last] = [joints[0]!.c, joints.at(-1)!.c];
		all.parts.push({ kind: "pair", points: [{ a, c: first }, { a, c: last }] });
		for (const joint of joints) all.parts.push({ kind: "pair", points: [{ a, c: joint.c }, joint] });
		all.boxes.push({ a0: a, a1: a, c0: first, c1: last });
		if (entry.pair) {
			const c = entry.pair.reduce((sum, one) => sum + met.get(one)!, 0) / 2, [halfX, halfY] = pairHalves(index);
			const [halfA, halfC] = down ? [halfY, halfX] : [halfX, halfY];
			all.parts.push({ kind: "joint", a, c, index, halfX, halfY });
			all.boxes.push({ a0: a - halfA, a1: a + halfA, c0: c - halfC, c1: c + halfC });
			return { a, c };
		}
		return { a, c: (first + last) / 2 };
	};

	const firstStar = (index: number): number => entries[index]!.kind === "star" ? index : entries[index]!.children.map(firstStar).find(found => found >= 0) ?? -1;
	const tops = nodes.flatMap((node, index) => node.parent < 0 ? [index] : []);
	for (const index of tops.filter(top => hasStar(model, top))) group(index, firstStar(index));
	const light = tops.map(firstStar).find(found => found >= 0) ?? -1;
	/** Things that belong to no line. */
	const loose = (text: string, items: Block[], bodies: readonly number[]) => {
		if (!items.length) return;
		const block: Block = { parts: [{ kind: "note", a: -widest, c: 0, text }], boxes: [{ a0: -widest - (down ? noteAbove * textSize : 0), a1: 0, c0: -8, c1: down ? noteWide * textSize : 8 }], end: 0 };
		const line: Block = { parts: [], boxes: [], end: 0 };
		for (const item of items) {
			const at = line.boxes.length ? past(line.boxes, item.boxes, unit * 0.022, "a", unit) : -widest - Math.min(...item.boxes.map(box => box.a0));
			join(line, move(item, at, 0));
		}
		join(block, move(line, 0, 34 - Math.min(...line.boxes.map(box => box.c0))));
		if (bodies.length) {
			lines.push({ along: way(0), bodies });
			rows.push(bodies[0]!);
		}
		put(block);
	};
	const lost = tops.filter(index => !hasStar(model, index));
	loose("Nobody has reported what these orbit", lost.map(index => whole(index, light, 0)), lost.flatMap(members));
	for (const [where, text] of [["space", "In space, reported without a planet"], ["ground", "On the surface, reported without a planet"], [undefined, "Reported without a planet"]] as const) {
		loose(text, stationBlocks(model.freeStations.filter(station => whereIs(station) === where), -1, 1), []);
	}
	return { all, lines, rows, halves };
}

const boundsOf = (boxes: readonly Box[]): Box => boxes.reduce((all, box) => ({
	a0: Math.min(all.a0, box.a0), a1: Math.max(all.a1, box.a1), c0: Math.min(all.c0, box.c0), c1: Math.max(all.c1, box.c1),
}), { a0: Infinity, a1: -Infinity, c0: Infinity, c1: -Infinity });

/** The place of a body or of a pair of stars. */
export const spotAt = ({ bodies, pairs }: Chart, index: number) => bodies.get(index) ?? pairs.get(index);

/**
 * The map for a view of this size, which it fills if it can: a small system has more
 * room between its planets, and a large one has smaller planets.
 */
export function chartOf(model: SystemModel, width: number, height: number, names = false): Chart {
	const down = width < height * 0.85;
	const [along, across] = down ? [height, width] : [width, height];
	const unit = clamp(across, 520, 1_150);
	const stars = Math.max(1, model.entries.filter(({ kind }) => kind === "star").length);
	let text = 1;
	const make = (star: number, body: number, gap: number) => {
		const made = build(model, { unit, star, body, gap, text }, down, names);
		return { ...made, bounds: boundsOf(made.all.boxes) };
	};
	const long = ({ bounds }: { bounds: Box }) => bounds.a1 - bounds.a0;
	const tall = ({ bounds }: { bounds: Box }) => bounds.c1 - bounds.c0;
	/** The largest number for which the map still fits. */
	const most = (low: number, high: number, fits: (value: number) => boolean) => {
		if (fits(high)) return high;
		for (let step = 0; step < 6; step++) {
			const middle = (low + high) / 2;
			if (fits(middle)) low = middle;
			else high = middle;
		}
		return low;
	};
	const fitted = () => {
		let star = stars === 1 ? 1 : stars === 2 ? 0.82 : 0.62;
		for (; star > 0.36 && stars > 1 && tall(make(star, star, 1)) > across; star *= 0.86);
		const widestBody = stars === 1 ? 1.4 : clamp(star * 1.6, 0.55, 1.2);
		const body = most(0.5, widestBody, value => long(make(star, value, 0.9)) <= along && tall(make(star, value, 0.9)) <= Math.max(across, unit * 0.7));
		return make(star, body, most(0.7, 6, value => long(make(star, body, value)) <= along));
	};
	let made = fitted();
	// The first view of a large map is smaller, so its names take more of it, which can make it larger still.
	for (let tries = 0; tries < 4; tries++) {
		const share = Math.max(leastFirst, Math.min(along / long(made), across / tall(made)));
		if (text * share >= 0.995) break;
		text = 1 / share;
		made = fitted();
	}
	const { all, lines, rows, bounds, halves } = made;

	const turn = ({ a, c }: Point) => down ? { x: c, y: a } : { x: a, y: c };
	const chart = { bodies: new Map<number, MapBody>(), pairs: new Map<number, MapPair>(), stations: [] as MapStation[], belts: [] as MapBelt[], links: [] as MapLink[], notes: [] as MapNote[] };
	for (const part of all.parts) {
		if ("points" in part) chart.links.push({ kind: part.kind, points: part.points.map(turn) });
		else if (part.kind === "body") {
			const { index, r, star, level, branch } = part;
			const [halfX, halfY] = halves(index);
			chart.bodies.set(index, { index, ...turn(part), r, halfX, halfY, star, level, branch });
		} else if (part.kind === "joint") {
			const { index, halfX, halfY } = part;
			chart.pairs.set(index, { index, ...turn(part), r: Math.max(halfX, halfY), halfX, halfY, joins: model.entries[index]!.pair!, within: model.entries.findIndex(({ pair }) => pair?.includes(index)) });
		}
		else if (part.kind === "station") chart.stations.push({ station: part.stations[0]!, rest: part.stations.slice(1), host: part.host, ground: part.ground, side: part.side, ...turn(part), r: part.r });
		else if (part.kind === "belt") chart.belts.push({ star: part.star, ring: part.ring, ...turn(part), wide: part.wide, high: part.high });
		else chart.notes.push({ text: part.text, ...turn(part) });
	}
	const empty = !all.boxes.length;
	const [from, to] = empty ? [{ x: 0, y: 0 }, { x: 0, y: 0 }] : [turn({ a: bounds.a0, c: bounds.c0 }), turn({ a: bounds.a1, c: bounds.c1 })];
	return { ...chart, lines, rows, down, names, left: from.x, top: from.y, right: to.x, bottom: to.y };
}

export type MapKey = "ArrowLeft" | "ArrowRight" | "ArrowUp" | "ArrowDown";

/**
 * The body that an arrow key goes to: along the line that a body is on, or onto the
 * line of what orbits it. -1 if there is none.
 */
export function stepOn({ lines, rows, pairs, down }: Chart, index: number, key: MapKey): number {
	const along = key === "ArrowLeft" || key === "ArrowRight" ? "x" : "y";
	const by = key === "ArrowRight" || key === "ArrowDown" ? 1 : -1;
	if (pairs.has(index)) {
		// The name is between the two, and in front of their lines.
		const { joins, within } = pairs.get(index)!;
		if (along !== (down ? "y" : "x")) return joins[by > 0 ? 1 : 0];
		return by > 0 ? joins[0] : within;
	}
	if (by < 0 && along === (down ? "y" : "x")) for (const pair of pairs.values()) if (pair.joins.includes(index)) return pair.index;
	let at = index;
	for (let tries = 0; tries < 8; tries++) {
		const line = lines.find(({ along: way, bodies }) => way === along && bodies.includes(at));
		const next = line?.bodies[line.bodies.indexOf(at) + by];
		if (next !== undefined) return next;
		// Off the end of a branch, go on from what it belongs to.
		const owner = lines.find(({ bodies }) => bodies.indexOf(at) > 0)?.bodies[0];
		if (line && line.bodies[0] !== at && line.bodies.length > 1 || owner === undefined || owner === at) break;
		at = owner;
		if (rows.includes(at)) break;
	}
	const row = rows.indexOf(index);
	return row >= 0 && along === (down ? "x" : "y") ? rows[row + by] ?? -1 : -1;
}

export type NameSide = "above" | "left" | "right" | "below";
/** Where a name is, and from where to where across the screen, from the origin of the map. */
export type Named = { side: NameSide; from: number; to: number };
/** Which names have room next to their body at this zoom. */
export function namesOn({ bodies, stations, down }: Chart, zoom: number, nameOf: (index: number) => string): Map<number, Named> {
	type Area = [left: number, top: number, right: number, bottom: number];
	const taken: Area[] = [];
	for (const { x, y, halfX, halfY } of bodies.values()) taken.push([x * zoom - halfX * zoom, y * zoom - halfY * zoom, x * zoom + halfX * zoom, y * zoom + halfY * zoom]);
	for (const { x, y, r } of stations) taken.push([(x - r) * zoom, (y - r) * zoom, (x + r) * zoom, (y + r) * zoom]);
	const shown = new Map<number, Named>();
	for (const { index, x, y, halfX, halfY, level, branch } of [...bodies.values()].sort((a, b) => a.level - b.level || b.r - a.r)) {
		const name = nameOf(index);
		if (!name) continue;
		const width = name.length * letter + 4;
		const [cx, cy, hx, hy] = [x * zoom, y * zoom, halfX * zoom + 6, halfY * zoom + 4];
		const sides: Record<NameSide, Area> = {
			above: [cx - width / 2, cy - hy - 16, cx + width / 2, cy - hy], below: [cx - width / 2, cy + hy, cx + width / 2, cy + hy + 16],
			left: [cx - hx - width, cy - 8, cx - hx, cy + 8], right: [cx + hx, cy - 8, cx + hx + width, cy + 8],
		};
		const order: NameSide[] = (level % 2 === 0) !== down ? ["above"] : level === 0 ? ["left"] : branch ? ["left"] : ["right", "left"];
		const side = order.find(one => !taken.some(([left, top, right, bottom]) => {
			const area = sides[one];
			return area[0] < right + 2 && left < area[2] + 2 && area[1] < bottom + 1 && top < area[3] + 1;
		}));
		if (!side) continue;
		taken.push(sides[side]);
		shown.set(index, { side, from: sides[side][0], to: sides[side][2] });
	}
	return shown;
}

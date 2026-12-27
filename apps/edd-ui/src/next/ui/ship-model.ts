import type { ShipShape } from "./ship-shapes";

type Vector = readonly [x: number, y: number, z: number];
type Point = readonly [x: number, y: number];
interface Face { corners: readonly Vector[]; flat: readonly Point[]; normal: Vector; front: boolean; glass: boolean; box: readonly [left: number, top: number, right: number, bottom: number] }
interface Edge { from: Vector; to: Vector; faces: Face[]; diagonal: boolean }

const minus = (a: Vector, b: Vector): Vector => [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
const dot = (a: Vector, b: Vector) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
const cross = (a: Vector, b: Vector): Vector => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
const unit = (a: Vector): Vector => { const length = Math.hypot(...a) || 1; return [a[0] / length, a[1] / length, a[2] / length]; };
const between = (a: Vector, b: Vector, share: number): Vector => [a[0] + (b[0] - a[0]) * share, a[1] + (b[1] - a[1]) * share, a[2] + (b[2] - a[2]) * share];

const [cosTurn, sinTurn] = [Math.cos(.6), Math.sin(.6)];
const [cosTilt, sinTilt] = [Math.cos(.62), Math.sin(.62)];
/** From the side and above, with the nose at the lower left. */
const project = ([x, y, z]: Vector): Point => [y * sinTurn - x * cosTurn, (x * sinTurn + y * cosTurn) * sinTilt - z * cosTilt];
/** Toward the eye. */
const eye: Vector = [sinTurn * cosTilt, cosTurn * cosTilt, sinTilt];
const light = unit([.35, -.25, 1]);

/** The corners of each part, in meters from the middle of the ship, with the nose at +x. */
export function solids({ size: [length, width, height], parts }: ShipShape): { loops: Vector[][]; glass: boolean }[] {
	const place = (x: number, y: number, z: number): Vector => [(.5 - x / 100) * length, y / 200 * width, (z / 100 - .5) * height];
	const mirrored = (loops: Vector[][]) => [loops, loops.map(loop => loop.map(([x, y, z]): Vector => [x, -y, z]))];
	const triples = (numbers: readonly number[]) => Array.from({ length: numbers.length / 3 }, (_, index) => numbers.slice(index * 3, index * 3 + 3) as [number, number, number]);
	const cut = ([x, ...rest]: readonly number[]) => Array.from({ length: rest.length / 2 }, (_, index) => place(x!, rest[index * 2]!, rest[index * 2 + 1]!));
	return parts.flatMap(([kind, ...rows]) => {
		if (kind === "lines" || kind === "pane") return [];
		if (kind === "body" || kind === "glass") return [{
			loops: rows.map(row => { const half = cut(row); return [...half, ...half.toReversed().map(([x, y, z]): Vector => [x, -y, z])]; }), glass: kind === "glass",
		}];
		if (kind === "pods") return mirrored(rows.map(cut)).map(loops => ({ loops, glass: false }));
		// A plate has its thickness on the axis that it is thinnest on.
		const [[across, up], corners] = rows as [readonly number[], readonly number[]];
		const near = triples(corners);
		return mirrored([near.map(corner => place(...corner)), near.map(([x, y, z]) => place(x, y - across!, z - up!))]).map(loops => ({ loops, glass: false }));
	});
}

/** The faces and edges of a part, without those that have shrunk to a point. */
function mesh({ loops, glass }: { loops: Vector[][]; glass: boolean }) {
	const known = new Map<string, Vector>();
	const same = (corner: Vector) => { const key = corner.map(value => (value + 0).toFixed(3)).join().replaceAll("-0.000", "0.000"); if (!known.has(key)) known.set(key, corner); return known.get(key)!; };
	const all = loops.map(loop => loop.map(same)), count = all[0]!.length;
	const rough = [all[0]!, all.at(-1)!.toReversed(), ...all.slice(1).flatMap((loop, index) => loop.map((corner, at) => { const next = (at + 1) % count; return [corner, loop[next]!, all[index]![next]!, all[index]![at]!]; }))]
		.map(corners => corners.filter((corner, index) => corner !== corners.at(index - 1))).filter(corners => new Set(corners).size > 2);
	const volume = rough.reduce((sum, [first, ...rest]) => sum + rest.slice(1).reduce((part, corner, index) => part + dot(first!, cross(rest[index]!, corner)), 0), 0);
	const diagonals = new Set<Vector[]>();
	const faces: Face[] = [], edges: Edge[] = [];
	for (const turned of rough) {
		const corners = volume < 0 ? turned.toReversed() : turned;
		// A quad that is not flat becomes two triangles.
		const normal = unit(area(corners)), warped = corners.length === 4 && Math.abs(dot(normal, minus(corners[1]!, corners[0]!))) + Math.abs(dot(normal, minus(corners[3]!, corners[0]!))) > .015 * Math.hypot(...minus(corners[2]!, corners[0]!));
		const [a, b, c, d] = corners as [Vector, Vector, Vector, Vector];
		const short = warped && Math.hypot(...minus(a, c)) <= Math.hypot(...minus(b, d)) + 1e-6;
		if (warped) diagonals.add(short ? [a, c] : [b, d]);
		for (const piece of warped ? short ? [[a, b, c], [a, c, d]] : [[a, b, d], [b, c, d]] : [corners]) {
			const flat = piece.map(project), normal = unit(area(piece)), [xs, ys] = [flat.map(([x]) => x), flat.map(([, y]) => y)];
			const face: Face = { corners: piece, flat, normal, front: dot(normal, eye) > 1e-3, glass, box: [Math.min(...xs), Math.min(...ys), Math.max(...xs), Math.max(...ys)] };
			faces.push(face);
			piece.forEach((from, index) => {
				const to = piece[(index + 1) % piece.length]!, met = edges.find(edge => edge.from === to && edge.to === from || edge.from === from && edge.to === to);
				if (met) met.faces.push(face);
				else edges.push({ from, to, faces: [face], diagonal: [...diagonals].some(pair => pair.includes(from) && pair.includes(to)) });
			});
		}
	}
	return { faces, edges };
}
/** Twice the area of a polygon, along its normal. */
const area = (corners: readonly Vector[]) => corners.reduce<Vector>((sum, corner, index) => { const [x, y, z] = cross(corner, corners[(index + 1) % corners.length]!); return [sum[0] + x, sum[1] + y, sum[2] + z]; }, [0, 0, 0]);

const within = (corners: readonly (Point | Vector)[], x: number, y: number) => {
	let inside = false;
	for (let index = 0, last = corners.length - 1; index < corners.length; last = index++) {
		const [ax, ay] = corners[index]!, [bx, by] = corners[last]!;
		if (ay > y !== by > y && x < (bx - ax) * (y - ay) / (by - ay) + ax) inside = !inside;
	}
	return inside;
};
const covers = ({ flat, box }: Face, [x, y]: Point) => x >= box[0] && x <= box[2] && y >= box[1] && y <= box[3] && within(flat, x, y);
/** A point's distance to a face along the line of sight. It is positive where the face is in front. */
const ahead = ({ corners, normal }: Face, point: Vector) => dot(normal, minus(corners[0]!, point)) / dot(normal, eye);

interface Piece { corners: readonly Vector[]; face: Face }
/** The faces from back to front. One that others cut through is in pieces. */
function sorted(pieces: readonly Piece[]): Piece[] {
	if (pieces.length < 2) return [...pieces];
	// Start with the one of a few whose plane cuts the fewest others.
	const cuts = ({ face: { normal, corners } }: Piece) => pieces.filter(other => { const far = other.corners.map(corner => dot(normal, minus(corner, corners[0]!))); return Math.min(...far) < -1e-3 && Math.max(...far) > 1e-3; }).length;
	const root = pieces.filter((_, index) => index % Math.ceil(pieces.length / 12) === 0).map(piece => [piece, cuts(piece)] as const).reduce((best, next) => next[1] < best[1] ? next : best)[0];
	const { normal, corners: [origin] } = root.face, behind: Piece[] = [], before: Piece[] = [], rest = pieces.filter(piece => piece !== root);
	for (const { corners, face } of rest) {
		const far = corners.map(corner => dot(normal, minus(corner, origin!)));
		if (far.every(value => value < 1e-3)) behind.push({ corners, face });
		else if (far.every(value => value > -1e-3)) before.push({ corners, face });
		else for (const [side, list] of [[-1, behind], [1, before]] as const) list.push({
			face, corners: corners.flatMap((corner, index) => {
				const next = (index + 1) % corners.length, [here, there] = [far[index]! * side, far[next]! * side];
				return [...here >= 0 ? [corner] : [], ...here * there < 0 ? [between(corner, corners[next]!, here / (here - there))] : []];
			}),
		});
	}
	// All faces look toward the eye, so what is behind one is also farther away.
	return [...sorted(behind), root, ...sorted(before)];
}

/** Where two faces run into each other, as the ends of each stretch. */
function joints(a: Face, b: Face): (readonly [Vector, Vector])[] {
	if (a.box[0] > b.box[2] || b.box[0] > a.box[2] || a.box[1] > b.box[3] || b.box[1] > a.box[3]) return [];
	const way = cross(a.normal, b.normal), size = dot(way, way);
	if (size < 1e-4) return [];
	const [atA, atB] = [dot(a.normal, a.corners[0]!), dot(b.normal, b.corners[0]!)], [byB, byA] = [cross(b.normal, way), cross(way, a.normal)];
	const start = ([0, 1, 2] as const).map(axis => (atA * byB[axis] + atB * byA[axis]) / size) as unknown as Vector;
	const crossings = ({ corners, normal }: Face) => {
		const side = cross(normal, way), found: number[] = [];
		corners.forEach((from, index) => {
			const to = corners[(index + 1) % corners.length]!, [p, q] = [dot(side, minus(from, start)), dot(side, minus(to, start))];
			if (p > 0 !== q > 0) found.push(dot(minus(between(from, to, p / (p - q)), start), way) / size);
		});
		return found.sort((one, other) => one - other);
	};
	const [ins, outs] = [crossings(a), crossings(b)], result: (readonly [Vector, Vector])[] = [];
	const along = (far: number): Vector => [start[0] + way[0] * far, start[1] + way[1] * far, start[2] + way[2] * far];
	for (let i = 0; i + 1 < ins.length; i += 2) for (let j = 0; j + 1 < outs.length; j += 2) {
		const [from, to] = [Math.max(ins[i]!, outs[j]!), Math.min(ins[i + 1]!, outs[j + 1]!)];
		if (to - from > 1e-6) result.push([along(from), along(to)]);
	}
	return result;
}

/** Width and height of the frame that a ship is drawn in. */
export const frame: Point = [500, 330];
const line = (points: readonly Point[]) => `M${points.map(([x, y]) => `${x.toFixed(1)} ${y.toFixed(1)}`).join("L")}`;

/** Lines as one path, where one that starts at the end of the last goes on from there. */
const joined = (lines: readonly string[]) => lines.reduce(([path, end], text) => {
	const [start, ...on] = text.slice(1).split("L");
	return [start === end ? `${path}L${on.join("L")}` : path + text, on.at(-1)!];
}, ["", ""])[0]!;

/** A ship as SVG paths: what is hidden behind its own hull is left out. */
export function drawing(shape: ShipShape) {
	const meshes = solids(shape).map(mesh), faces = meshes.flatMap(({ faces }) => faces), front = faces.filter(({ front }) => front);
	const flat = faces.flatMap(({ flat }) => flat), [xs, ys] = [flat.map(([x]) => x), flat.map(([, y]) => y)];
	const [left, right, top, bottom] = [Math.min(...xs), Math.max(...xs), Math.min(...ys), Math.max(...ys)];
	// A ship that is ten times as long is drawn less than twice as long, so that a small one is not a dot.
	const [length, width, height] = shape.size, share = .62 * (Math.max(length, width) / 21) ** .242;
	const scale = Math.min(share * frame[0] / (right - left), share * 1.18 * frame[1] / (bottom - top), (frame[0] - 10) / (right - left), (frame[1] - 14) / (bottom - top));
	const fit = ([x, y]: Point): Point => [(x - (left + right) / 2) * scale, (y - (top + bottom) / 2) * scale - 6];
	const at = (corner: Vector) => fit(project(corner));

	const near = .6 / scale, step = 4 / scale, speck = 4 / scale;
	const strokes = { seam: [] as string[], crease: [] as string[], rim: [] as string[], glass: [] as string[] };
	/** Adds the stretches of a line that no face covers. `own` are the faces that it lies on. */
	const trace = (from: Vector, to: Vector, own: readonly Face[], list: string[]) => {
		const [start, end] = [project(from), project(to)], size = Math.hypot(end[0] - start[0], end[1] - start[1]), count = Math.max(2, Math.ceil(size / step));
		const box = [Math.min(start[0], end[0]), Math.min(start[1], end[1]), Math.max(start[0], end[0]), Math.max(start[1], end[1])] as const;
		const over = front.filter(face => !own.includes(face) && face.box[0] < box[2] && face.box[2] > box[0] && face.box[1] < box[3] && face.box[3] > box[1]);
		const hidden = (share: number) => { const spot = between(from, to, share), place = project(spot); return over.some(face => covers(face, place) && ahead(face, spot) > near); };
		// The very corners lie on the faces around them, so look just beside them.
		const shares = Array.from({ length: count + 1 }, (_, index) => Math.min(Math.max(index / count, .01), .99)), covered = shares.map(hidden);
		/** Where the line goes behind something, or comes out, between two looks. */
		const turn = (index: number) => {
			let [low, high] = [shares[index - 1]!, shares[index]!];
			for (let round = 0; round < 5; round++) { const middle = (low + high) / 2; if (hidden(middle) === covered[index - 1]) low = middle; else high = middle; }
			return low;
		};
		let since = 0;
		for (let index = 0; index <= count; index++) {
			if (index && !covered[index] && covered[index - 1]) since = turn(index);
			const last = index === count;
			if (covered[index] || !last && !covered[index + 1]) continue;
			const until = last ? 1 : turn(index + 1);
			// Specks that peep out between two parts say nothing.
			if ((until - since) * size > speck || since === 0 && until === 1) list.push(line([at(between(from, to, since)), at(between(from, to, until))]));
		}
	};
	for (const { edges } of meshes) for (const { from, to, faces: own, diagonal } of edges) {
		const seen = own.filter(({ front }) => front);
		if (!seen.length) continue;
		const rim = seen.length < own.length || own.length < 2, bend = rim ? 0 : dot(own[0]!.normal, own[1]!.normal);
		if (!rim && bend > (diagonal ? .9 : .9995)) continue;
		trace(from, to, own, strokes[own[0]!.glass ? "glass" : rim ? "rim" : bend > .97 ? "seam" : "crease"]);
	}
	meshes.forEach(({ faces: ours }, index) => meshes.slice(index + 1).forEach(({ faces: theirs }) => {
		for (const a of ours) for (const b of theirs) if (a.front || b.front) for (const [from, to] of joints(a, b)) trace(from, to, [a, b], strokes[a.glass || b.glass ? "glass" : "crease"]);
	}));

	// Lines and panes lie on whatever is topmost below them.
	const roofs = faces.filter(({ normal }) => normal[2] > .05);
	const onTop = (x: number, y: number): Vector | null => {
		const [px, py] = [(.5 - x / 100) * length, y / 200 * width];
		const tops = roofs.filter(({ corners }) => within(corners, px, py)).map(({ corners: [first], normal }) => first![2] - (normal[0] * (px - first![0]) + normal[1] * (py - first![1])) / normal[2]);
		return tops.length ? [px, py, Math.max(...tops)] : null;
	};
	const panes: string[] = [];
	for (const [kind, ...rows] of shape.parts) if (kind === "lines" || kind === "pane") for (const row of rows as (readonly number[])[]) for (const side of [1, -1]) {
		const stops = Array.from({ length: row.length / 2 }, (_, index) => [row[index * 2]!, side * row[index * 2 + 1]!] as const);
		const spots = stops.flatMap(([x, y], index) => {
			const [nextX, nextY] = stops[index + 1] ?? [x, y], count = index + 1 < stops.length ? 12 : 1;
			return Array.from({ length: count }, (_, part) => onTop(x + (nextX - x) * part / count, y + (nextY - y) * part / count));
		});
		spots.slice(1).forEach((spot, index) => { const from = spots[index]; if (from && spot) trace(from, spot, [], strokes[kind === "pane" ? "glass" : "seam"]); });
		if (kind === "pane") panes.push(`${line(spots.filter(spot => spot !== null).map(at))}Z`);
	}
	const ground = -height / 2 - 40 / scale / cosTilt;
	return {
		faces: sorted(front.map(face => ({ corners: face.corners, face }))).map(({ corners, face: { normal, glass } }) => ({ d: `${line(corners.map(at))}Z`, glass, light: Math.max(0, dot(normal, light)) })),
		panes,
		strokes: Object.entries(strokes).map(([kind, lines]) => ({ kind: kind as keyof typeof strokes, d: joined(lines) })).filter(({ d }) => d),
		shadow: faces.filter(({ normal }) => normal[2] > 0).map(({ corners }) => `${line(corners.map(([x, y]) => at([x, y, ground])))}Z`).join(""),
		engines: shape.engines.flatMap(([x, y, z, radius]) => (y ? [1, -1] : [1]).map(side => {
			const [cx, cy] = at([(.5 - x / 100) * length, side * y / 200 * width, (z / 100 - .5) * height]);
			return { cx, cy, r: radius / 100 * length * scale };
		})),
		floor: at([0, 0, ground]), reach: Math.max(length, width) / 2 * scale,
	};
}

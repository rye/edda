// The overlay canvas ("Camera, projection and height"): the faint Y = 0
// grid in 3D, landmarks, the region box, numbered search targets, and the
// selected system's ring, label and stalk. Ordinary 2D canvas calls over the
// splat image.
import { project, projection, type Camera, type Projection, type ScreenPoint, type Vec3, type Viewport } from "./camera";
import { unscannedColor } from "./splat";
import type { Box } from "./stale";

export interface OverlayLandmark { priority?: boolean; name: string; position: Vec3; address?: string }
export interface OverlayInput {
	camera: Camera;
	viewport: Viewport;
	dpr: number;
	landmarks: readonly OverlayLandmark[];
	/** Systems of a list, each with its number there. Corners stand for a star without a scan, and a diamond for anything else. */
	targets?: readonly { position: Vec3; label: string; address?: string; unscanned?: boolean }[];
	selected?: { position: Vec3; label: string; address?: string };
	box?: Box;
	/** Draws something of a color reading or a trip below all of this, and returns the systems of it that somebody can press. */
	under?: (ctx: CanvasRenderingContext2D, p: Projection) => readonly Mark[] | void;
	/** What the last drawing returned, so that names stay on their side while the map turns. */
	before?: readonly Mark[];
	colors: { text: string; halo: string; grid: string; marker: string; box: string };
}

export const landmarks: readonly OverlayLandmark[] = [
	{ name: "Sol", position: { x: 0, y: 0, z: 0 }, address: "10477373803" },
	{ name: "Sagittarius A*", position: { x: 25.21875, y: -20.90625, z: 25899.96875 }, address: "20578934" },
	{ name: "Colonia", position: { x: -9530.5, y: -910.28125, z: 19808.125 }, address: "3238296097059" },
];

/** A system that the overlay marks: where its mark and its name are on the screen. */
export interface Mark {
	address: string;
	position: Vec3;
	x: number;
	y: number;
	name?: { left: number; right: number; baseline: number };
	/** This name belongs to the selection. */
	selected?: boolean;
}
/** How far from a system a press can be and still select it, in CSS pixels. */
export const pressReach = { mouse: 10, finger: 22 };

/** How close to the middle of a mark a press means that mark, whatever else is there. */
const onMark = 6;

/**
 * The marked system that a press means, or undefined. A press on a mark comes first, then
 * one on a name, then the nearest mark within reach, then one beside a name with a finger.
 * A mark stands out from the stars around it, so the nearest of those, at a distance of
 * `star`, only wins if it is less than half as far away, and the mark is not within half
 * the reach. A star that is this close to a mark takes a closer view.
 *
 * The long name of a selection must not hide the stars under it: a press on one means the
 * star, unless it comes `again` right after the one that selected.
 */
export function pickMark(marks: readonly Mark[], { x, y }: ScreenPoint, reach: number, star = Infinity, again = false): Mark | undefined {
	const near = (limit: number) => {
		let best: Mark | undefined;
		for (const mark of marks) {
			const away = Math.hypot(mark.x - x, mark.y - y);
			if (away <= limit) [best, limit] = [mark, away];
		}
		return best;
	};
	// Later names are drawn over earlier ones.
	const named = (pad: number) => marks.findLast(({ name, selected }) => name && (again || !selected || star > onMark)
		&& x >= name.left - 2 - pad && x <= name.right + 2 + pad && y >= name.baseline - 13 - pad && y <= name.baseline + 5 + pad);
	return near(onMark) ?? named(0) ?? near(Math.min(reach, Math.max(reach / 2, 2 * star)))
		?? (star > onMark ? named(Math.max(0, reach - pressReach.mouse)) : undefined);
}

/** Segments with an end farther than this many CSS pixels from the origin are not stroked. */
const offscreenLimit = 50_000;

/** Grid spacing on the plane: a power of ten giving roughly ten lines across the view. */
export function gridSpacing(distance: number) {
	return 10 ** Math.max(0, Math.round(Math.log10(Math.max(distance, 1) / 4)));
}

/** A round length for a scale bar of at most `maxPx` pixels at `pxPerLy`. */
export function scaleBar(pxPerLy: number, maxPx = 120) {
	if (!(pxPerLy > 0)) return undefined;
	const raw = maxPx / pxPerLy;
	const base = 10 ** Math.floor(Math.log10(raw));
	const ly = [5, 2, 1].map(k => k * base).find(value => value <= raw) ?? base;
	return { ly, px: ly * pxPerLy };
}

/**
 * Which of a few names go to the left of their marks: as few as possible cover each other,
 * and then as few as possible change sides. So a name that has moved stays there until it
 * is in the way again, and does not flicker between the two. Later names move first.
 */
export function sides(names: readonly { x: number; baseline: number; width: number; wasLeft: boolean }[]) {
	let best: boolean[] = [], least = Infinity;
	for (let choice = 0; choice < 2 ** names.length; choice++) {
		const left = names.map((_, i) => !!(choice >> names.length - 1 - i & 1));
		if (names.some(({ x, width }, i) => left[i] && x - width - 7 < 2)) continue;
		const starts = names.map(({ x, width }, i) => left[i] ? x - width - 7 : x + 7);
		let cost = names.filter(({ wasLeft }, i) => wasLeft !== left[i]).length;
		for (let i = 0; i < names.length; i++) for (let k = 0; k < i; k++) {
			if (Math.abs(names[i]!.baseline - names[k]!.baseline) < 18 && starts[i]! < starts[k]! + names[k]!.width + 6
				&& starts[k]! < starts[i]! + names[i]!.width + 6) cost += 100;
		}
		if (cost < least) [best, least] = [left, cost];
	}
	return best;
}

/** Draws the overlay, and says where the systems are that it marks. */
export function drawOverlay(ctx: CanvasRenderingContext2D, input: OverlayInput): Mark[] {
	const { camera, viewport, dpr, colors } = input;
	const p = projection(camera, viewport);
	ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
	ctx.clearRect(0, 0, viewport.width, viewport.height);
	const below = input.under?.(ctx, p);
	const at = (point: Vec3) => project(p, point);
	const segment = (a: Vec3, b: Vec3) => {
		const from = at(a), to = at(b);
		if (!from || !to) return;
		// A segment that passes close to the eye projects far off screen; stroking it is slow and shows nothing.
		if (Math.max(Math.abs(from.x), Math.abs(from.y), Math.abs(to.x), Math.abs(to.y)) > offscreenLimit) return;
		ctx.moveTo(from.x, from.y);
		ctx.lineTo(to.x, to.y);
	};
	if (camera.mode === "3d") {
		const spacing = gridSpacing(camera.distance);
		const lines = 12;
		const cx = Math.round(camera.target.x / spacing) * spacing, cz = Math.round(camera.target.z / spacing) * spacing;
		ctx.beginPath();
		for (let k = -lines; k <= lines; k++) {
			const steps = 8;
			for (let s = 0; s < steps; s++) {
				const a = -lines + 2 * lines * s / steps, b = -lines + 2 * lines * (s + 1) / steps;
				segment({ x: cx + k * spacing, y: 0, z: cz + a * spacing }, { x: cx + k * spacing, y: 0, z: cz + b * spacing });
				segment({ x: cx + a * spacing, y: 0, z: cz + k * spacing }, { x: cx + b * spacing, y: 0, z: cz + k * spacing });
			}
		}
		ctx.strokeStyle = colors.grid;
		ctx.lineWidth = 1;
		ctx.stroke();
	}
	if (input.box) {
		const { minX, maxX, minZ, maxZ } = input.box;
		const y = camera.target.y;
		const points = [{ x: minX, y, z: minZ }, { x: maxX, y, z: minZ }, { x: maxX, y, z: maxZ }, { x: minX, y, z: maxZ }];
		ctx.beginPath();
		points.forEach((point, i) => segment(point, points[(i + 1) % 4]));
		ctx.setLineDash([6, 4]);
		ctx.strokeStyle = colors.box;
		ctx.lineWidth = 1.5;
		ctx.stroke();
		ctx.setLineDash([]);
	}
	ctx.font = "12px system-ui, sans-serif";
	ctx.lineJoin = "round";
	const drawn: Mark[] = [...below ?? []];
	const marked = (address: string | undefined, position: Vec3, { x, y }: ScreenPoint) => {
		if (!address) return;
		const mark: Mark = { address, position, x, y };
		drawn.push(mark);
		return mark;
	};
	const label = (text: string, x: number, y: number, mark?: Mark, toLeft = false) => {
		const width = ctx.measureText(text).width;
		const top = y < 18 ? y + 16 : y - 6;
		const left = Math.max(2, Math.min(toLeft ? x - width - 7 : x + 7, viewport.width - width - 4));
		ctx.lineWidth = 3;
		ctx.strokeStyle = colors.halo;
		ctx.strokeText(text, left, top);
		ctx.fillStyle = colors.text;
		ctx.fillText(text, left, top);
		if (mark) mark.name = { left, right: left + width, baseline: top };
	};
	// Lay text out after the markers. Reserve the selection and commander
	// first, then fit the nearest target numbers and ordinary landmarks.
	const labels: { text: string; x: number; y: number; priority: number; mark?: Mark }[] = [];
	const inside = (point: { x: number; y: number }) => point.x >= -20 && point.y >= -20 && point.x <= viewport.width + 20 && point.y <= viewport.height + 20;
	const chosen = input.selected?.position;
	/** At the selected system, so that the two names would cover each other in 3D as well. */
	const collocated = ({ position: { x, y, z } }: OverlayLandmark) => chosen && Math.hypot(x - chosen.x, y - chosen.y, z - chosen.z) < 0.1;
	const names: { text: string; x: number; y: number; mark?: Mark }[] = [];
	for (const mark of input.landmarks) {
		const point = at(mark.position);
		if (!point || !inside(point)) continue;
		ctx.fillStyle = colors.text;
		ctx.fillRect(point.x - 2, point.y - 2, 4, 4);
		const spot = marked(mark.address, mark.position, point);
		if (collocated(mark) && mark.name === input.selected?.label) continue;
		if (camera.mode === "3d" && !collocated(mark)) names.push({ text: mark.name, ...point, mark: spot });
		else labels.push({ text: mark.name, x: point.x, y: point.y, priority: mark.priority ? 2 : 0, mark: spot });
	}
	const toLeft = sides(names.map(({ text, x, y, mark }) => {
		const width = ctx.measureText(text).width;
		const old = mark && input.before?.find(({ address, name, selected }) => address === mark.address && name && !selected);
		return { x, baseline: y < 18 ? y + 16 : y - 6, width, wasLeft: !!old && old.name!.right < old.x };
	}));
	names.forEach(({ text, x, y, mark }, i) => label(text, x, y, mark, toLeft[i]));
	// Later targets are drawn first, so the nearest stay on top where they overlap.
	for (const target of [...input.targets ?? []].reverse()) {
		const point = at(target.position);
		if (!point || !inside(point)) continue;
		ctx.beginPath();
		if (target.unscanned) {
			// With room for the mark of a bookmark or a stop in the middle.
			for (const [x, y] of [[-1, -1], [1, -1], [1, 1], [-1, 1]] as const) {
				ctx.moveTo(point.x + 3 * x, point.y + 7.5 * y);
				ctx.lineTo(point.x + 7.5 * x, point.y + 7.5 * y);
				ctx.lineTo(point.x + 7.5 * x, point.y + 3 * y);
			}
		} else {
			ctx.moveTo(point.x, point.y - 6);
			ctx.lineTo(point.x + 6, point.y);
			ctx.lineTo(point.x, point.y + 6);
			ctx.lineTo(point.x - 6, point.y);
			ctx.closePath();
		}
		ctx.lineWidth = 4;
		ctx.strokeStyle = colors.halo;
		ctx.stroke();
		ctx.lineWidth = 1.5;
		ctx.strokeStyle = target.unscanned ? unscannedColor : colors.box;
		ctx.stroke();
		const spot = marked(target.address, target.position, point);
		if (camera.mode === "3d") label(target.label, point.x + 2, point.y, spot);
		else labels.push({ text: target.label, x: point.x + 2, y: point.y, priority: 1, mark: spot });
	}
	if (input.selected) {
		const { position } = input.selected;
		const point = at(position);
		if (camera.mode === "3d") {
			ctx.beginPath();
			segment(position, { ...position, y: 0 });
			ctx.strokeStyle = colors.marker;
			ctx.lineWidth = 1;
			ctx.stroke();
		}
		if (point && inside(point)) {
			ctx.beginPath();
			ctx.arc(point.x, point.y, 9, 0, 2 * Math.PI);
			ctx.lineWidth = 4;
			ctx.strokeStyle = colors.halo;
			ctx.stroke();
			ctx.lineWidth = 2;
			ctx.strokeStyle = colors.marker;
			ctx.stroke();
			const spot = marked(input.selected.address, position, point);
			if (spot) spot.selected = true;
			if (camera.mode === "3d" && !input.landmarks.some(collocated)) label(input.selected.label, point.x + 6, point.y - 4, spot);
			else labels.push({ text: input.selected.label, x: point.x + 6, y: point.y - 4, priority: 3, mark: spot });
		}
	}
	const occupied: { left: number; right: number; baseline: number }[] = [];
	const maxWidth = Math.max(1, viewport.width - 8);
	for (const { text, x, y, priority, mark } of labels.reverse().sort((a, b) => b.priority - a.priority)) {
		const width = Math.min(maxWidth, ctx.measureText(text).width);
		const above = Math.max(14, Math.min(viewport.height - 5, y < 18 ? y + 16 : y - 6));
		// Try adjacent columns for clustered numbers before moving farther away.
		const numbered = priority === 1;
		const rows = numbered ? 2 * Math.ceil(viewport.height / 19) + 1 : 3;
		place: for (let row = 0; row < rows; row++) {
			const step = row % 2 ? (row + 1) / 2 : -row / 2;
			const baseline = above + step * 19;
			if (baseline < 14 || baseline > viewport.height - 5) continue;
			// A longer name would seem to belong to another mark there.
			for (let column = 0; column < (numbered && width < 48 ? 5 : 1); column++) {
				const shift = column * (width + 7);
				for (const start of [x + 7 + shift, x - width - 7 - shift]) {
					const left = Math.max(4, Math.min(start, viewport.width - width - 4));
					const right = left + width;
					if (occupied.some(box => Math.abs(box.baseline - baseline) < 18 && left < box.right + 6 && right + 6 > box.left)) continue;
					occupied.push({ left, right, baseline });
					if (mark) mark.name = { left, right, baseline };
					ctx.lineWidth = 3;
					ctx.strokeStyle = colors.halo;
					ctx.strokeText(text, left, baseline, maxWidth);
					ctx.fillStyle = colors.text;
					ctx.fillText(text, left, baseline, maxWidth);
					break place;
				}
			}
		}
	}
	return drawn;
}

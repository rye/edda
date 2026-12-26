/**
 * Finds places for the names of bodies, so that they cover neither each other nor a
 * body. Those that matter most choose first, and one that finds no room is left out.
 */
export type LabelRequest = {
	id: number;
	/** The body on the screen. */
	x: number;
	y: number;
	radius: number;
	/** The size of the text over the leader line, and how much more there is below it. */
	width: number;
	height: number;
	below?: number;
	/** How wide the name alone is, for a place without room for the rest. */
	nameWidth?: number;
	/** Whether what is below the name must not be left out. */
	together?: boolean;
	/** The highest chooses first. */
	weight: number;
	/** Shown even if there is no free place, such as for the selected body. */
	always?: boolean;
};
export type Box = { left: number; top: number; right: number; bottom: number };
export type Label = {
	id: number;
	/** Which of the places around the body it has. */
	slot: number;
	box: Box;
	/** Whether there is room for more than the name. */
	full: boolean;
	/** The leader line goes from the edge of the body to an elbow and from there along the text. */
	line: readonly [x0: number, y0: number, x1: number, y1: number, x2: number];
};

/** Right or left, up or down, and how far. The first free one is taken. */
const slots = [1, 1.9, 3.2, 4.8].flatMap(reach => ([[1, -1], [1, 1], [-1, -1], [-1, 1]] as const).map(([side, rise]) => ({ side, rise, reach })));
const arm = 11;
const space = 3;

/** A circle on the screen that a label must stay off. */
export type Round = { id: number; x: number; y: number; radius: number };

/** Whether the leader line passes over a circle, or the text is closer to that than to its own body. */
function confusing({ line: [x0, y0, x1, y1], box }: Label, own: number, { x, y, radius }: Round) {
	const [dx, dy] = [x1 - x0, y1 - y0];
	const along = Math.min(1, Math.max(0, ((x - x0) * dx + (y - y0) * dy) / (dx * dx + dy * dy)));
	const crossing = Math.hypot(x - x0 - dx * along, y - y0 - dy * along) < radius + 2;
	const away = Math.hypot(Math.max(box.left - x, 0, x - box.right), Math.max(box.top - y, 0, y - box.bottom)) - radius;
	return (crossing ? cost.crossing : 0) + (away < own ? cost.nearer * (1 - Math.max(0, away) / own) : 0);
}

const overlap = (a: Box, b: Box) => a.left < b.right + space && b.left < a.right + space && a.top < b.bottom + space && b.top < a.bottom + space;

/** Lines on the screen that text should not cross, on a coarse grid. */
export class Traces {
	private static readonly cell = 8;
	private readonly across: number;
	private readonly down: number;
	private readonly marks: Uint8Array;

	constructor(readonly width: number, readonly height: number) {
		[this.across, this.down] = [Math.ceil(width / Traces.cell) + 1, Math.ceil(height / Traces.cell) + 1];
		this.marks = new Uint8Array(this.across * this.down);
	}

	clear() {
		this.marks.fill(0);
	}

	add(x0: number, y0: number, x1: number, y1: number) {
		const { cell } = Traces;
		// Long lines are only partly on the screen, and nobody reads there.
		const steps = Math.min(200, Math.max(1, Math.ceil(Math.max(Math.abs(x1 - x0), Math.abs(y1 - y0)) / cell)));
		for (let step = 0; step < steps; step++) {
			const x = Math.floor((x0 + (x1 - x0) * step / steps) / cell), y = Math.floor((y0 + (y1 - y0) * step / steps) / cell);
			if (x >= 0 && y >= 0 && x < this.across && y < this.down) this.marks[y * this.across + x] = 1;
		}
	}

	/** How many cells with a line are in a box. */
	in({ left, top, right, bottom }: Box) {
		const { cell } = Traces;
		const [x0, x1] = [Math.max(0, Math.floor(left / cell)), Math.min(this.across - 1, Math.floor(right / cell))];
		let sum = 0;
		for (let y = Math.max(0, Math.floor(top / cell)); y <= Math.min(this.down - 1, Math.floor(bottom / cell)); y++) {
			for (let x = x0; x <= x1; x++) sum += this.marks[y * this.across + x]!;
		}
		return sum;
	}
}

function labelAt({ id, x, y, radius, width, height, below = 0, nameWidth = width }: LabelRequest, slot: number, full = true): Label {
	if (!full) [width, below] = [nameWidth, 0];
	const { side, rise, reach } = slots[slot]!;
	const diagonal = Math.SQRT1_2;
	const [x0, y0] = [x + side * (radius + 3) * diagonal, y + rise * (radius + 3) * diagonal];
	const [x1, y1] = [x0 + side * arm * reach * 0.75, y0 + rise * arm * reach];
	const [left, right] = side > 0 ? [x1, x1 + width] : [x1 - width, x1];
	return { id, slot, full, line: [x0, y0, x1, y1, side > 0 ? right : left], box: { left, right, top: y1 - height, bottom: y1 + 2 + below } };
}

/** What a place costs besides the lines in it: each slot is a little worse than the one before. */
const cost = { slot: 0.35, nameOnly: 2.5, change: 5, crossing: 9, nearer: 6, line: 3 };

/**
 * Places labels inside `bounds`, with as few `traces` in them as possible. A label
 * stays in the slot that it had in `previous` unless another one is much better, so
 * names don't jump about. Where the rest has no room, there is only the name.
 */
export function placeLabels(requests: readonly LabelRequest[], bounds: Box, { previous, traces, most = 60, bodies: rounds = requests }: { previous?: ReadonlyMap<number, number>; traces?: Traces; most?: number; bodies?: readonly Round[] } = {}): Label[] {
	const placed: Label[] = [];
	const taken: Box[] = [];
	const bodies = rounds.map(({ id, x, y, radius }) => ({ id, box: { left: x - radius, right: x + radius, top: y - radius, bottom: y + radius } }));
	const inside = (box: Box) => box.left >= bounds.left && box.right <= bounds.right && box.top >= bounds.top && box.bottom <= bounds.bottom;
	const sorted = [...requests].sort((a, b) => Number(b.always ?? false) - Number(a.always ?? false) || b.weight - a.weight || a.id - b.id);
	for (const request of sorted) {
		if (placed.length >= most) break;
		if (!request.always && (request.x < bounds.left || request.x > bounds.right || request.y < bounds.top || request.y > bounds.bottom)) continue;
		const kept = previous?.get(request.id);
		let label: Label | undefined;
		let least = Infinity;
		for (const full of request.below && !request.together ? [true, false] : [true]) for (let slot = 0; slot < slots.length; slot++) {
			const price = slot * cost.slot + (full ? 0 : cost.nameOnly) + (kept === undefined || slot === kept ? 0 : cost.change);
			if (price >= least) continue;
			const next = labelAt(request, slot, full);
			if (!inside(next.box) || taken.some(other => overlap(next.box, other)) || bodies.some(other => other.id !== request.id && overlap(next.box, other.box))) continue;
			const [x0, y0, x1, y1] = next.line;
			const lines = traces?.in(next.box) ?? 0;
			let sum = price + lines + (lines ? cost.line : 0);
			for (const other of rounds) if (other.id !== request.id && Math.abs(other.x - request.x) < 400) sum += confusing(next, Math.hypot(x1 - x0, y1 - y0), other);
			if (sum < least) [label, least] = [next, sum];
		}
		if (!label && request.always) label = slots.map((_, slot) => labelAt(request, slot)).find(({ box }) => inside(box));
		if (!label) continue;
		placed.push(label);
		taken.push(label.box);
	}
	return placed;
}

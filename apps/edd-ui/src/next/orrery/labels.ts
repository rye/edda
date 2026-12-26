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
	/** The leader line goes from the edge of the body to an elbow and from there along the text. */
	line: readonly [x0: number, y0: number, x1: number, y1: number, x2: number];
};

/** Right or left, up or down, and how far. The first free one is taken. */
const slots = [1, 1.9, 3.2].flatMap(reach => ([[1, -1], [1, 1], [-1, -1], [-1, 1]] as const).map(([side, rise]) => ({ side, rise, reach })));
const arm = 11;
const space = 3;

const overlap = (a: Box, b: Box) => a.left < b.right + space && b.left < a.right + space && a.top < b.bottom + space && b.top < a.bottom + space;

function labelAt({ id, x, y, radius, width, height, below = 0 }: LabelRequest, slot: number): Label {
	const { side, rise, reach } = slots[slot]!;
	const diagonal = Math.SQRT1_2;
	const [x0, y0] = [x + side * (radius + 3) * diagonal, y + rise * (radius + 3) * diagonal];
	const [x1, y1] = [x0 + side * arm * reach * 0.75, y0 + rise * arm * reach];
	const [left, right] = side > 0 ? [x1, x1 + width] : [x1 - width, x1];
	return { id, slot, line: [x0, y0, x1, y1, side > 0 ? right : left], box: { left, right, top: y1 - height, bottom: y1 + 2 + below } };
}

/**
 * Places labels inside `bounds` and off the `blocked` areas. A label keeps the slot
 * that it had in `previous` as long as that is free, so names don't jump about.
 */
export function placeLabels(requests: readonly LabelRequest[], bounds: Box, previous: ReadonlyMap<number, number> = new Map(), blocked: readonly Box[] = [], most = 60): Label[] {
	const placed: Label[] = [];
	const taken: Box[] = [...blocked];
	const bodies = requests.map(({ id, x, y, radius }) => ({ id, box: { left: x - radius, right: x + radius, top: y - radius, bottom: y + radius } }));
	const inside = (box: Box) => box.left >= bounds.left && box.right <= bounds.right && box.top >= bounds.top && box.bottom <= bounds.bottom;
	const sorted = [...requests].sort((a, b) => Number(b.always ?? false) - Number(a.always ?? false) || b.weight - a.weight || a.id - b.id);
	for (const request of sorted) {
		if (placed.length >= most) break;
		if (!request.always && (request.x < bounds.left || request.x > bounds.right || request.y < bounds.top || request.y > bounds.bottom)) continue;
		const kept = previous.get(request.id);
		const order = slots.map((_, slot) => slot);
		if (kept !== undefined && slots[kept]) order.unshift(kept);
		const label = order.map(slot => labelAt(request, slot)).find(({ box }) => inside(box)
			&& !taken.some(other => overlap(box, other))
			&& !bodies.some(other => other.id !== request.id && overlap(box, other.box)))
			?? (request.always ? order.map(slot => labelAt(request, slot)).find(({ box }) => inside(box)) : undefined);
		if (!label) continue;
		placed.push(label);
		taken.push(label.box);
	}
	return placed;
}

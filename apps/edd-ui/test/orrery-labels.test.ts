import { expect, test } from "bun:test";
import { placeLabels, Traces, type Box, type Label, type LabelRequest } from "../src/next/orrery/labels";
import { pick } from "../src/next/orrery/pick";

const bounds: Box = { left: 0, top: 0, right: 800, bottom: 600 };
const request = (id: number, x: number, y: number, rest: Partial<LabelRequest> = {}): LabelRequest =>
	({ id, x, y, radius: 6, width: 90, height: 14, below: 13, nameWidth: 40, weight: 100 - id, ...rest });
const overlap = (a: Box, b: Box) => a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom;
const apart = (labels: readonly Label[], requests: readonly LabelRequest[]) => {
	for (const [index, { id, box }] of labels.entries()) {
		for (const other of labels.slice(index + 1)) expect([id, other.id, overlap(box, other.box)]).toEqual([id, other.id, false]);
		for (const { id: body, x, y, radius } of requests) {
			if (body !== id) expect([id, body, overlap(box, { left: x - radius, right: x + radius, top: y - radius, bottom: y + radius })]).toEqual([id, body, false]);
		}
	}
};

test("names cover neither each other nor a body, stay inside, and leave out the least when crowded", () => {
	let seed = 3;
	const next = () => (seed = seed * 16_807 % 2_147_483_647) / 2_147_483_647;
	for (const count of [5, 40, 200]) {
		const requests = Array.from({ length: count }, (_, id) => request(id, next() * 800, next() * 600));
		const labels = placeLabels(requests, bounds, { most: 500 });
		apart(labels, requests);
		for (const { box } of labels) expect(box.left >= 0 && box.top >= 0 && box.right <= 800 && box.bottom <= 600).toBe(true);
		expect(labels.some(({ id }) => id === 0)).toBe(true);
		if (count === 200) expect(labels.length).toBeLessThan(count);
	}
});

test("the heaviest choose first, a selected one always shows, and there is a limit", () => {
	const crowd = Array.from({ length: 40 }, (_, id) => request(id, 400 + id % 3, 300 + id % 2, { radius: 2 }));
	const labels = placeLabels(crowd, bounds);
	expect(labels[0]!.id).toBe(0);
	expect(labels.length).toBeLessThan(40);
	const chosen = placeLabels(crowd.map(one => one.id === 39 ? { ...one, always: true } : one), bounds);
	expect(chosen[0]!.id).toBe(39);
	expect(placeLabels(crowd, bounds, { most: 2 }).length).toBeLessThanOrEqual(2);
	expect(placeLabels([request(1, -50, 300)], bounds)).toEqual([]);
});

test("a name stays where it was until another place is much better", () => {
	const one = request(1, 400, 300);
	const [first] = placeLabels([one], bounds);
	expect(placeLabels([one], bounds, { previous: new Map([[1, 3]]) })[0]!.slot).toBe(3);
	const traces = new Traces(800, 600);
	expect(placeLabels([one], bounds, { previous: new Map([[1, first!.slot]]), traces })[0]!.slot).toBe(first!.slot);
	// Many lines through it are reason enough.
	const { left, right, top, bottom } = first!.box;
	for (let y = top; y < bottom; y += 4) traces.add(left, y, right, y);
	const moved = placeLabels([one], bounds, { previous: new Map([[1, first!.slot]]), traces })[0]!;
	expect(moved.slot).not.toBe(first!.slot);
	expect(traces.in(moved.box)).toBe(0);
	traces.clear();
	expect(traces.in(first!.box)).toBe(0);
});

test("where the rest has no room there is only the name", () => {
	const narrow = { left: 330, top: 260, right: 470, bottom: 340 };
	const [label] = placeLabels([request(1, 400, 300, { below: 40, width: 200 })], narrow);
	expect(label!.full).toBe(false);
	expect(label!.box.right - label!.box.left).toBe(40);
});

test("a pixel picks the frontmost body, then a name, then the nearest edge", () => {
	const targets = [{ id: 1, x: 100, y: 100, radius: 20, depth: 5 }, { id: 2, x: 110, y: 100, radius: 20, depth: 3 }, { id: 3, x: 300, y: 100, radius: 2, depth: 9 }];
	const labels = [{ id: 7, box: { left: 296, top: 105, right: 340, bottom: 120 } }];
	const at = (x: number, y: number, slack = 10) => pick(targets, labels, { x, y }, slack);
	expect(at(105, 100)).toBe(2);
	expect(at(82, 100)).toBe(1);
	expect(at(300, 101)).toBe(3);
	expect(at(300, 110)).toBe(7);
	// Next to a small body, a name that happens to be there is not meant.
	expect(at(300, 107)).toBe(3);
	expect(at(300, 92)).toBe(3);
	expect(at(300, 92, 2)).toBe(-1);
	expect(at(600, 500)).toBe(-1);
});

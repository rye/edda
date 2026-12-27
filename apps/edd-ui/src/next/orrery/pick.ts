import type { Box } from "./labels";

/** A body as it is on the screen. */
export type Target = { id: number; x: number; y: number; radius: number; depth: number };

/** Pixels from the edge of a body at which it is meant rather than a name that is there. */
const touching = 6;

/**
 * The body at a pixel, or -1: the frontmost one that covers it, else one that it nearly
 * touches, else the one whose name is there, else the one with the nearest edge within
 * `slack` pixels.
 */
export function pick(targets: Iterable<Target>, labels: Iterable<{ id: number; box: Box }>, { x, y }: { x: number; y: number }, slack: number): number {
	let found = -1;
	let front = Infinity;
	let near = -1;
	let gap = slack;
	for (const target of targets) {
		const away = Math.hypot(target.x - x, target.y - y) - target.radius;
		if (away <= 0 && target.depth < front) [found, front] = [target.id, target.depth];
		if (away > 0 && away <= gap) [near, gap] = [target.id, away];
	}
	if (found >= 0) return found;
	if (gap < Math.min(slack, touching)) return near;
	for (const { id, box } of labels) if (x >= box.left && x <= box.right && y >= box.top && y <= box.bottom) return id;
	return near;
}

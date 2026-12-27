// Touch and pen input in canvas CSS pixels. Sample the pair together each
// frame: browsers report each finger separately, even on a parallel swipe.
// One contact pans. A parallel vertical swipe with level fingers tilts in
// 3D. Otherwise midpoint, span and angle independently pan, zoom and turn.
// Keep the choice until the set of contacts changes.
import { clampDistance, orbit, panBy, projection, unproject, type Camera, type ScreenPoint, type Viewport } from "./camera";

const gap = (a: ScreenPoint, b: ScreenPoint) => Math.hypot(a.x - b.x, a.y - b.y);
const slop = 4;
/** How far a finger can slip in CSS pixels before a tap becomes a drag. One that comes down flat easily moves this far. */
export const tapSlack = 10;

function pair([a, b]: ScreenPoint[]) {
	return {
		mid: { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 },
		angle: Math.atan2(b.y - a.y, b.x - a.x),
		span: Math.max(12, gap(a, b)),
	};
}

// Ease the sample row toward a safe distance from the horizon. Carry
// the remaining motion at target scale. Both position and speed match at
// the join, and the ray never gets parallel to the plane.
function ground(camera: Camera, viewport: Viewport, pixel: ScreenPoint) {
	const p = projection(camera, viewport);
	if (camera.mode === "2d") return unproject(p, pixel)!;
	const sine = Math.abs(p.forward.y);
	const cosine = p.up.y;
	const margin = Math.min(sine, 0.18);
	const side = Math.sign(camera.pitch);
	const edge = p.cy - side * p.focal * (sine - margin) / cosine;
	const offset = side * (pixel.y - edge);
	if (offset >= 0) return unproject(p, pixel)!;
	const width = p.focal * margin * 0.3;
	const y = edge + side * width * Math.expm1(offset / width);
	const target = unproject(p, { x: pixel.x, y })!;
	return panBy({ ...camera, target }, viewport, 0, y - pixel.y).target;
}

function anchor(camera: Camera, next: Camera, viewport: Viewport, from: ScreenPoint, to: ScreenPoint) {
	const a = ground(camera, viewport, from);
	const b = ground(next, viewport, to);
	const { x, y, z } = next.target;
	return { ...next, target: { x: x + a.x - b.x, y, z: z + a.z - b.z } };
}

// Perspective foreshortens a turn differently at every tilt. Measure the
// finger line on the plane on each side of the move. Their difference is
// the yaw that puts the original line under the new one, even from below.
function bearing(camera: Camera, viewport: Viewport, points: ScreenPoint[]) {
	const a = ground(camera, viewport, points[0]);
	const b = ground(camera, viewport, points[1]);
	return Math.atan2(b.z - a.z, b.x - a.x);
}

// CSS pixels along the circle with the finger line as its diameter.
const turnArc = 16;

type Sample = { point: ScreenPoint; time: number };

export type TouchMotion = {
	from: ScreenPoint; to: ScreenPoint;
	factor: number; tilt: number; rotation: number;
};

export class TouchGesture {
	constructor(private readonly tapRadius = tapSlack) {}

	get active() { return this.points.size > 0; }
	get dragged() { return this.single && gap(this.start[0], [...this.points.values()][0]) > this.tapRadius; }

	private points = new Map<number, ScreenPoint>();
	private start: ScreenPoint[] = [];
	private previous: ScreenPoint[] = [];
	private mode?: "tilt" | "transform";
	private turning = false;
	private minSpan = Infinity;
	private scaling = false;
	private tap?: ScreenPoint;
	private samples: Sample[] = [];
	private time = 0;
	private began?: number;
	private glideAfter = 0;

	get single() { return this.points.size === 1; }

	// An outward pinch already crossed the zoom threshold in the system.
	resumePinch(contacts: Map<number, ScreenPoint>, time: number) {
		this.clear();
		for (const [id, point] of contacts) this.down(id, point, time, false);
		this.mode = "transform";
		this.scaling = true;
	}

	clear() {
		this.points.clear();
		this.tap = undefined;
		this.rebase(0);
	}

	has(id: number) { return this.points.has(id); }

	private rebase(time: number) {
		this.start = this.previous = [...this.points.values()];
		this.mode = undefined;
		this.time = time;
		this.began = undefined;
		this.minSpan = Infinity;
		this.turning = this.scaling = false;
		this.samples = this.start.length === 1 ? [{ point: this.start[0], time }] : [];
	}

	down(id: number, point: ScreenPoint, time: number, select = true) {
		this.points.set(id, point);
		this.tap = select && this.points.size === 1 ? point : undefined;
		this.rebase(time);
	}

	move(id: number, point: ScreenPoint, time: number) {
		if (!this.has(id)) return;
		this.time = time;
		this.points.set(id, point);
		if (this.tap && gap(this.tap, point) > this.tapRadius) this.tap = undefined;
		if (this.points.size === 1) {
			// Consume jitter even when multiple samples arrive before a frame.
			if (this.tap) this.previous = [point];
			this.samples.push({ point, time });
			while (this.samples.length > 1 && this.samples[0].time < time - 70) this.samples.shift();
		}
	}

	sample(flat: boolean) {
		const points = [...this.points.values()];
		const before = this.previous;
		if (points.every((point, i) => point === before[i])) return;
		if (points.length === 1) {
			this.previous = points;
			return { from: before[0], to: points[0], factor: 1, tilt: 0, rotation: 0, before, points };
		}
		if (points.length !== 2) return;
		const first = pair(this.start);
		const prev = pair(before);
		const now = pair(points);
		this.minSpan = Math.min(this.minSpan, first.span, now.span);
		if (!this.mode) {
			const [a, b] = this.start;
			const travel = points.map((p, i) => gap(p, this.start[i]));
			const left = points[0].y - a.y, right = points[1].y - b.y;
			const dx = points[0].x - a.x, otherDx = points[1].x - b.x;
			const level = Math.abs(a.y - b.y) < first.span * 0.5;
			const single = Math.min(...travel) < 3;
			const sideways = Math.max(Math.abs(dx), Math.abs(otherDx));
			const vertical = sideways < Math.max(single ? 3 : 0, Math.max(Math.abs(left), Math.abs(right)) * 0.5);
			if (!flat && level && vertical) {
				// A rest before the first movement consumes none of the wait.
				if (Math.max(...travel) >= 3) this.began ??= this.time;
				if (single && (this.began === undefined || this.time - this.began < 65)) {
					this.previous = points;
					return;
				}
				const dy = Math.abs(now.mid.y - first.mid.y);
				if (left * right > 0 && Math.min(Math.abs(left), Math.abs(right)) >= 2
					&& Math.abs(dx - otherDx) < Math.max(2, dy * 0.55)) this.mode = "tilt";
			}
			this.mode ??= "transform";
		}
		this.previous = points;
		if (this.mode === "tilt") return { from: prev.mid, to: prev.mid, factor: 1, tilt: (now.mid.y - prev.mid.y) * 0.25, rotation: 0, before, points };

		// Use the smallest radius so spreading alone cannot amplify jitter.
		// Once active, apply only the current frame, never the wait.
		const delta = now.angle - first.angle;
		const angle = Math.abs(Math.atan2(Math.sin(delta), Math.cos(delta)));
		const separated = prev.span > 12 && now.span > 12;
		if (separated && angle * this.minSpan / 2 >= turnArc) this.turning = true;
		if (Math.abs(now.span - first.span) >= slop) this.scaling = true;
		const factor = this.scaling ? now.span / prev.span : 1;
		const change = now.angle - prev.angle;
		const rotation = !flat && this.turning && separated ? Math.atan2(Math.sin(change), Math.cos(change)) : 0;
		return { from: prev.mid, to: now.mid, factor, tilt: 0, rotation, before, points };
	}

	release(id: number, point: ScreenPoint, time: number, canceled: boolean, reduced: boolean) {
		const tap = !canceled && this.tap && gap(this.tap, point) <= this.tapRadius ? this.tap : undefined;
		const coast = this.single && !tap && !canceled && !reduced && time >= this.glideAfter ? this.flick(time) : undefined;
		this.points.delete(id);
		if (this.points.size === 1) this.glideAfter = time + 90;
		this.tap = undefined;
		this.rebase(time);
		return { tap, coast };
	}

	/** The glide after a flick. `left` is how many CSS pixels it still has to go. */
	private flick(time: number) {
		const a = this.samples[0], b = this.samples.at(-1);
		if (!b || time - b.time > 65 || b.time <= a.time) return;
		const elapsed = Math.max(8, time - a.time);
		const speed = gap(a.point, b.point) / elapsed;
		if (speed < 0.08) return;
		const scale = Math.min(1, 3 / speed) / elapsed;
		const vx = (b.point.x - a.point.x) * scale, vy = (b.point.y - a.point.y) * scale;
		return (now: number) => {
			const decay = Math.exp(-Math.max(0, now - time) / 200);
			const left = 200 * decay * Math.hypot(vx, vy);
			return { origin: b.point, vx, vy, travel: 200 * (1 - decay), left, done: left < 0.5 };
		};
	}
}

export class MapTouch extends TouchGesture {
	frame(camera: Camera, viewport: Viewport, zoomInto?: (amount: number, midpoint: ScreenPoint) => boolean) {
		const motion = this.sample(camera.mode === "2d");
		if (!motion) return;
		const { from, to, factor, rotation, tilt, points, before } = motion;
		if (this.single) return anchor(camera, camera, viewport, from, to);
		if (tilt) return orbit(camera, 0, Math.sign(camera.pitch) * tilt);
		// A consumed pinch still advances the pair's baseline for reversal.
		if (factor !== 1 && zoomInto?.(Math.log(factor), to)) return;
		// Compare both ground bearings at the new midpoint so translation
		// alone cannot change heading under perspective.
		const shifted = before.map(p => ({ x: p.x + to.x - from.x, y: p.y + to.y - from.y }));
		const turn = rotation
			? (bearing(camera, viewport, points) - bearing(camera, viewport, shifted)) * 180 / Math.PI : 0;
		const next = orbit(camera, turn, 0);
		next.distance = clampDistance(camera.distance / factor);
		return anchor(camera, next, viewport, from, to);
	}

	end(id: number, point: ScreenPoint, time: number, canceled: boolean, reduced: boolean) {
		const { tap, coast } = this.release(id, point, time, canceled, reduced);
		if (!coast) return { tap, coast: undefined };
		return { tap, coast: (camera: Camera, viewport: Viewport, now: number) => {
			const { origin, vx, vy, travel, left, done } = coast(now);
			// Freeze the ground velocity at release. Reprojecting the entire
			// glide would accelerate as the ray approached the horizon.
			const to = { x: origin.x + vx, y: origin.y + vy };
			const step = anchor(camera, camera, viewport, origin, to).target;
			const { x, y, z } = camera.target;
			const target = { x: x + (step.x - x) * travel, y, z: z + (step.z - z) * travel };
			return { camera: { ...camera, target }, left, done };
		} };
	}
}

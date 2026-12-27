// Touch and pen input in canvas CSS pixels. Sample the pair together each
// frame: browsers report each finger separately, even on a parallel swipe.
// One contact pans. A parallel vertical swipe with level fingers tilts in
// 3D. Otherwise the midpoint pans, span controls zoom and a sustained
// change in the finger line turns the map, independent of earlier travel.
import { clampDistance, orbit, panBy, projection, unproject, type Camera, type ScreenPoint, type Viewport } from "./camera";

const gap = (a: ScreenPoint, b: ScreenPoint) => Math.hypot(a.x - b.x, a.y - b.y);
const slop = 4;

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

type Pair = ReturnType<typeof pair>;

// The line between the fingers can rotate briefly when one finger leads.
// Accept a clear twist immediately, including a twist about a still thumb.
// For a slower turn, compare a short stretch of travel with the total angle.
// A delayed finger catching up undoes the initial angle instead of adding to it.
function startsTurn(first: Pair, prev: Pair, now: Pair, ref: Pair, trailing: number, thumb: boolean, waiting: boolean) {
	const threshold = Math.max(slop, now.span * 0.07);
	const arc = (from: Pair) => Math.sin(now.angle - from.angle) * now.span;
	const clear = (from: Pair) => Math.abs(arc(from)) > Math.max(threshold, gap(now.mid, from.mid) * 3, Math.abs(now.span - from.span));
	if (!waiting && (clear(prev) || clear(first))) return true;
	if (Math.abs(arc(first)) <= threshold) return false;
	if (thumb && (!waiting || Math.abs(now.span - first.span) < 1.5
		&& Math.abs(now.mid.x - first.mid.x) > 1.5 && Math.abs(now.mid.y - first.mid.y) > 2)) return true;
	if (waiting || trailing <= slop || arc(ref) * arc(first) <= 0) return false;
	return Math.abs(arc(ref)) > Math.max(slop, gap(now.mid, ref.mid) * 0.3, Math.abs(now.span - ref.span) * 0.85);
}

type Sample = { point: ScreenPoint; time: number };

export class MapTouch {
	private points = new Map<number, ScreenPoint>();
	private start: ScreenPoint[] = [];
	private previous: ScreenPoint[] = [];
	private mode?: "tilt" | "transform";
	private turning = false;
	private turnStart?: ScreenPoint[];
	private scaling = false;
	private tap?: ScreenPoint;
	private samples: Sample[] = [];
	private time = 0;
	private began?: number;
	private glideAfter = 0;
	private transition: ScreenPoint[] = [];
	private transitionTime = 0;

	has(id: number) { return this.points.has(id); }

	private rebase(time: number) {
		this.start = this.previous = [...this.points.values()];
		this.mode = undefined;
		this.time = time;
		this.began = undefined;
		this.transition = this.start;
		this.transitionTime = time;
		this.turnStart = undefined;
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
		if (this.tap && gap(this.tap, point) > slop) this.tap = undefined;
		if (this.points.size === 1) {
			// Consume jitter even when multiple samples arrive before a frame.
			if (this.tap) this.previous = [point];
			this.samples.push({ point, time });
			while (this.samples.length > 1 && this.samples[0].time < time - 70) this.samples.shift();
		}
	}

	frame(camera: Camera, viewport: Viewport) {
		const points = [...this.points.values()];
		const before = this.previous;
		if (points.every((point, i) => point === before[i])) return;
		if (points.length === 1) {
			this.previous = points;
			return anchor(camera, camera, viewport, before[0], points[0]);
		}
		if (points.length !== 2) return;
		let first = pair(this.start);
		let prev = pair(before);
		const now = pair(points);
		const flat = camera.mode === "2d";
		const travel = points.map((p, i) => gap(p, this.start[i]));
		if (Math.max(...travel) > 2) this.began ??= this.time;
		// A rest before the first significant movement consumes none of the grace period.
		const waiting = this.time - (this.began ?? this.time) < 65 && Math.min(...travel) < 3;
		const thumb = Math.min(...travel) < 3 && Math.abs(now.span - first.span) < slop;
		const ref = this.turnStart ?? this.start;
		const steps = points.map((p, i) => gap(ref[i], p));
		if (waiting || Math.min(...travel) < slop || Math.max(...steps) >= 32) this.turnStart = points;
		if (!flat && !this.turning && now.span > 12 && prev.span > 12) {
			this.turning = startsTurn(first, prev, now, pair(ref), Math.min(...steps), thumb, waiting);
		}
		if (!this.mode) {
			const [a, b] = this.start;
			const dy = now.mid.y - first.mid.y;
			const left = points[0].y - a.y, right = points[1].y - b.y;
			const sideways = Math.max(Math.abs(points[0].x - a.x), Math.abs(points[1].x - b.x));
			const across = Math.abs((points[1].x - b.x) - (points[0].x - a.x));
			const level = Math.abs(a.y - b.y) < first.span * 0.5;
			// A vertical lead can be either a tilt or a turn about a thumb.
			// Wait for the other contact unless the path already bends away.
			if (!flat && level && waiting && sideways < Math.max(3, Math.abs(dy) * (thumb ? 0.22 : 0.45))) {
				this.previous = points;
				this.turning = false;
				return;
			}
			const spread = Math.abs(now.span - first.span);
			if (!flat && level && left * right > 0 && Math.min(Math.abs(left), Math.abs(right)) >= 2
				&& Math.abs(dy) >= slop && sideways < Math.abs(dy) * 0.45 && across < Math.max(2, Math.abs(dy) * 0.55)) {
				this.mode = "tilt";
				prev = first;
			} else if (flat || Math.abs(left - right) >= slop || spread >= slop || Math.max(...travel) >= 6) {
				this.mode = "transform";
			} else return;
			this.transition = points;
			this.transitionTime = this.time;
		} else if (!flat) {
			// Compare displacements over a short path, independent of frame rate.
			const [a, b] = this.transition;
			const segment = pair(this.transition);
			const dy = now.mid.y - segment.mid.y;
			const skew = (points[1].y - b.y) - (points[0].y - a.y);
			const across = Math.abs((points[1].x - b.x) - (points[0].x - a.x));
			const distance = gap(a, points[0]) + gap(b, points[1]);
			if (distance >= 24 && this.time - this.transitionTime >= 24) {
				const tilt = (!this.turning || Math.abs(Math.sin(now.angle - segment.angle)) < 0.025) && Math.abs(a.y - b.y) < segment.span * 0.5 && Math.abs(dy) > 6
					&& Math.abs(now.mid.x - segment.mid.x) < Math.abs(dy) * 0.5
					&& Math.abs(skew) < Math.abs(dy) && across < Math.abs(dy) * 0.45;
				const transform = this.turning || across > Math.max(6, Math.abs(dy) * 0.65) || Math.abs(skew) > Math.max(8, Math.abs(dy) * 2.2);
				if (this.mode === "tilt" ? transform : tilt) {
					this.mode = this.mode === "tilt" ? "transform" : "tilt";
					if (this.mode === "tilt") this.turning = false;
					this.start = before;
					first = prev;
					this.scaling = false;
				}
				this.transition = points;
				this.transitionTime = this.time;
			}
		}
		this.previous = points;
		const side = Math.sign(camera.pitch);
		if (this.mode === "tilt") return orbit(camera, 0, side * (now.mid.y - prev.mid.y) * 0.25);

		// Independent dead zones keep a slightly uneven pinch from turning
		// the map. Ignore direction when fingertips are nearly coincident.
		const separated = prev.span > 12 && now.span > 12;
		// Compare both ground bearings at the new midpoint so translation
		// alone cannot change heading under perspective.
		const shifted = before.map(p => ({ x: p.x + now.mid.x - prev.mid.x, y: p.y + now.mid.y - prev.mid.y }));
		if (Math.abs(now.span - first.span) >= slop) this.scaling = true;
		const turn = !flat && this.turning && separated
			? (bearing(camera, viewport, points) - bearing(camera, viewport, shifted)) * 180 / Math.PI : 0;
		const factor = this.scaling ? now.span / prev.span : 1;
		const next = orbit(camera, turn, 0);
		next.distance = clampDistance(camera.distance / factor);
		return anchor(camera, next, viewport, prev.mid, now.mid);
	}

	end(id: number, point: ScreenPoint, time: number, canceled: boolean, reduced: boolean) {
		const tap = !canceled && this.tap && gap(this.tap, point) <= slop ? this.tap : undefined;
		const coast = !tap && !canceled && !reduced && time >= this.glideAfter ? this.flick(time) : undefined;
		this.points.delete(id);
		if (this.points.size === 1) this.glideAfter = time + 90;
		this.tap = undefined;
		this.rebase(time);
		return { tap, coast };
	}

	private flick(time: number) {
		const a = this.samples[0], b = this.samples.at(-1);
		if (!b || time - b.time > 65 || b.time <= a.time) return;
		const elapsed = Math.max(8, time - a.time);
		const speed = gap(a.point, b.point) / elapsed;
		if (speed < 0.08) return;
		const scale = Math.min(1, 3 / speed) / elapsed;
		const vx = (b.point.x - a.point.x) * scale, vy = (b.point.y - a.point.y) * scale;
		// Integrate from release, independent of frame cadence.
		return (camera: Camera, viewport: Viewport, now: number) => {
			const decay = Math.exp(-Math.max(0, now - time) / 200);
			// Freeze the ground velocity at release. Reprojecting the entire
			// glide would accelerate as the ray approached the horizon.
			const travel = 200 * (1 - decay);
			const to = { x: b.point.x + vx, y: b.point.y + vy };
			const step = anchor(camera, camera, viewport, b.point, to).target;
			const { x, y, z } = camera.target;
			const target = { x: x + (step.x - x) * travel, y, z: z + (step.z - z) * travel };
			return { camera: { ...camera, target }, done: decay < 0.002 };
		};
	}
}

// Touch and pen input in canvas CSS pixels. Sample the pair together each
// frame: browsers report each finger separately, even on a parallel swipe.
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

type Sample = { point: ScreenPoint; time: number };

export class MapTouch {
	private points = new Map<number, ScreenPoint>();
	private start: ScreenPoint[] = [];
	private previous: ScreenPoint[] = [];
	private mode?: "tilt" | "transform";
	private turning = false;
	private scaling = false;
	private tap?: ScreenPoint;
	private samples: Sample[] = [];

	has(id: number) { return this.points.has(id); }

	private rebase(time: number) {
		this.start = this.previous = [...this.points.values()];
		this.mode = undefined;
		this.turning = this.scaling = false;
		this.samples = this.start.length === 1 ? [{ point: this.start[0], time }] : [];
	}

	down(id: number, point: ScreenPoint, time: number) {
		this.points.set(id, point);
		this.tap = this.points.size === 1 ? point : undefined;
		this.rebase(time);
	}

	move(id: number, point: ScreenPoint, time: number) {
		if (!this.has(id)) return;
		this.points.set(id, point);
		if (this.tap && gap(this.tap, point) > slop) this.tap = undefined;
		if (this.points.size === 1) {
			this.samples.push({ point, time });
			while (this.samples.length > 2 && this.samples[1].time < time - 70) this.samples.shift();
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
		const first = pair(this.start), prev = pair(before), now = pair(points);
		const flat = camera.mode === "2d";
		if (!this.mode) {
			const [a, b] = this.start;
			const dy = now.mid.y - first.mid.y;
			const dx = now.mid.x - first.mid.x;
			const skew = (points[1].y - b.y) - (points[0].y - a.y);
			const parallel = Math.abs(b.y - a.y) < first.span * 0.5 && Math.abs(dx) < Math.abs(dy) * 0.6
				&& Math.abs(skew) < Math.abs(dy) && Math.abs(now.span - first.span) < Math.max(4, Math.abs(dy) * 0.6);
			const changed = Math.abs(skew) >= slop || Math.abs(now.span - first.span) >= slop;
			if (!flat && parallel && Math.abs(dy) >= slop) this.mode = "tilt";
			else if (flat || changed || Math.max(gap(a, points[0]), gap(b, points[1])) >= 6) this.mode = "transform";
			else return;
		}
		this.previous = points;
		const side = Math.sign(camera.pitch);
		if (this.mode === "tilt") return orbit(camera, 0, side * (now.mid.y - prev.mid.y) * 0.25);

		// Independent dead zones keep a slightly uneven pinch from turning
		// the map. Ignore direction when fingertips are nearly coincident.
		const delta = now.angle - first.angle;
		const separated = prev.span > 12 && now.span > 12;
		const rotating = this.turning;
		const angle = Math.abs(Math.atan2(Math.sin(delta), Math.cos(delta)));
		if (separated && angle > 0.07 && angle * now.span > slop) this.turning = true;
		if (Math.abs(now.span - first.span) >= slop) this.scaling = true;
		const turn = !flat && this.turning && separated
			? (bearing(camera, viewport, points) - bearing(camera, viewport, rotating ? before : this.start)) * 180 / Math.PI : 0;
		const factor = this.scaling ? now.span / prev.span : 1;
		const next = orbit(camera, turn, 0);
		next.distance = clampDistance(camera.distance / factor);
		return anchor(camera, next, viewport, prev.mid, now.mid);
	}

	end(id: number, point: ScreenPoint, time: number, canceled: boolean, reduced: boolean) {
		const tap = !canceled && this.tap && gap(this.tap, point) <= slop ? this.tap : undefined;
		const coast = !tap && !canceled && !reduced ? this.flick(time) : undefined;
		this.points.delete(id);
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
			const travel = 200 * (1 - decay);
			const to = { x: b.point.x + vx * travel, y: b.point.y + vy * travel };
			return { camera: anchor(camera, camera, viewport, b.point, to), done: decay < 0.002 };
		};
	}
}

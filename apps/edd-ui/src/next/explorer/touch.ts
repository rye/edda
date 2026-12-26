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
	private time = 0;
	private began = 0;
	private glideAfter = 0;
	private transition: ScreenPoint[] = [];
	private votes = 0;

	has(id: number) { return this.points.has(id); }

	private rebase(time: number) {
		this.start = this.previous = [...this.points.values()];
		this.mode = undefined;
		this.began = this.time = time;
		this.votes = 0;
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
		const prev = pair(before), now = pair(points);
		const flat = camera.mode === "2d";
		const sideBySide = Math.abs(points[0].y - points[1].y) < now.span * 0.5;
		if (!this.mode) {
			const [a, b] = this.start;
			const dy = now.mid.y - first.mid.y;
			const dx = now.mid.x - first.mid.x;
			const left = points[0].y - a.y, right = points[1].y - b.y;
			const vertical = !flat && sideBySide && Math.abs(dx) < Math.abs(dy) * 0.65
				&& Math.abs(now.span - first.span) < Math.max(5, Math.abs(dy) * 0.4);
			// A leading finger can look like a twist for several frames.
			if (vertical && left * right > 0 && Math.min(Math.abs(left), Math.abs(right)) >= 2 && Math.abs(dy) >= slop) {
				this.mode = "tilt";
			} else if (vertical && this.time - this.began < 80 && Math.min(Math.abs(left), Math.abs(right)) < 3) {
				return;
			} else if (flat || Math.abs(left - right) >= slop || Math.abs(now.span - first.span) >= slop
				|| Math.max(gap(a, points[0]), gap(b, points[1])) >= 6) this.mode = "transform";
			else return;
		} else if (!flat) {
			// Require sustained agreement before switching, so a single
			// uneven sample can't change the meaning of a gesture.
			const dy = now.mid.y - prev.mid.y;
			const skew = (points[1].y - before[1].y) - (points[0].y - before[0].y);
			const spread = Math.abs(now.span - prev.span);
			const tilt = sideBySide && Math.abs(dy) > 1 && Math.abs(now.mid.x - prev.mid.x) < Math.abs(dy) * 0.5
				&& Math.abs(skew) < Math.abs(dy) && spread < Math.max(2, Math.abs(dy) * 0.4);
			const transform = Math.max(spread, Math.abs(skew)) > Math.max(2, Math.abs(dy) * 1.5);
			const change = this.mode === "tilt" ? transform : tilt;
			if (!this.votes) this.transition = before;
			this.votes = change ? this.votes + 1 : 0;
			if (this.votes >= 3 && gap(this.transition[0], points[0]) + gap(this.transition[1], points[1]) > 24) {
				this.mode = tilt ? "tilt" : "transform";
				this.start = before;
				first = prev;
				this.turning = this.scaling = false;
				this.votes = 0;
			}
		}
		this.previous = points;
		const side = Math.sign(camera.pitch);
		if (this.mode === "tilt") return orbit(camera, 0, side * (now.mid.y - prev.mid.y) * 0.25);

		// Independent dead zones keep a slightly uneven pinch from turning
		// the map. Ignore direction when fingertips are nearly coincident.
		const delta = now.angle - first.angle;
		const separated = prev.span > 12 && now.span > 12;
		// Translation alone changes ground bearing under perspective. Compare
		// both lines at the new midpoint and count only this frame's turn.
		const shifted = before.map(p => ({ x: p.x + now.mid.x - prev.mid.x, y: p.y + now.mid.y - prev.mid.y }));
		const angle = Math.max(Math.abs(Math.atan2(Math.sin(delta), Math.cos(delta))), Math.abs(Math.sin(now.angle - prev.angle)));
		// Parallel travel can look like a turn when one contact lags.
		// Compare relative motion with translation over the same frame.
		const rotation = Math.abs(Math.sin(now.angle - prev.angle)) * now.span;
		const pan = gap(now.mid, prev.mid);
		const ready = this.time - this.began >= 80 || points.every((p, i) => gap(p, this.start[i]) > 2);
		if (ready && separated && angle > 0.07 && angle * now.span > slop && (pan < 2 || rotation > 3 * pan || angle > 0.25)) {
			this.turning = true;
		}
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

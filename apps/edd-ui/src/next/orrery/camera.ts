/**
 * The camera of the orrery. It turns, tilts and zooms like that of the galaxy map
 * (explorer/camera.ts) and has the same angle of view, so that one can go on where
 * the other ends.
 *
 * Its axes are those of orbits.ts, in astronomical units: x and y in the plane of
 * reference, z up. A yaw of 0 looks along y with x to the right. Nothing says how a
 * system lies among the stars, so sharing yaw and pitch with the galaxy map only
 * keeps the picture still.
 */
import type { TouchMotion } from "../explorer/touch";
import { clamp, ease, fovDegrees, normalizeYaw, type Viewport } from "../explorer/camera";

export type Triple = readonly [x: number, y: number, z: number];
export type OrreryCamera = {
	/** The body that the camera goes along with, as a place in the list of nodes. */
	focus: number;
	/** From that body to the point in the middle of the view. */
	offset: Triple;
	/** From the eye to that point. */
	distance: number;
	/** In degrees, like those of the galaxy map. */
	yaw: number;
	pitch: number;
};

const radians = Math.PI / 180;
export const tanHalf = Math.tan(fovDegrees / 2 * radians);
export const none: Triple = [0, 0, 0];
export const add = (a: Triple, b: Triple): Triple => [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
export const minus = (a: Triple, b: Triple): Triple => [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
export const times = (a: Triple, by: number): Triple => [a[0] * by, a[1] * by, a[2] * by];
export const dot = (a: Triple, b: Triple) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
export const cross = (a: Triple, b: Triple): Triple => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
export const length = (a: Triple) => Math.hypot(...a);

export type Lens = {
	readonly right: Triple;
	readonly up: Triple;
	readonly forward: Triple;
	readonly distance: number;
	/** Pixels per unit of distance across, divided by the distance along the view. */
	readonly focal: number;
	/** Where the middle of the view is on the screen, in CSS pixels. */
	readonly cx: number;
	readonly cy: number;
	readonly width: number;
	readonly height: number;
};

/** `middle` moves the middle of the view, to leave room for panels or to follow a star. */
export function lens({ distance, yaw, pitch }: Pick<OrreryCamera, "distance" | "yaw" | "pitch">, { width, height }: Viewport, middle = { x: width / 2, y: height / 2 }): Lens {
	const [turn, tilt] = [yaw * radians, pitch * radians];
	const [st, ct, sp, cp] = [Math.sin(turn), Math.cos(turn), Math.sin(tilt), Math.cos(tilt)];
	return {
		right: [ct, -st, 0], up: [sp * st, sp * ct, cp], forward: [st * cp, ct * cp, -sp],
		distance, focal: height / 2 / tanHalf, cx: middle.x, cy: middle.y, width, height,
	};
}

/** The place on the screen of a point relative to the middle of the view, and its distance along the view. False if it is behind the eye. */
export function projectTo(view: Lens, x: number, y: number, z: number, out: Float64Array | number[], start = 0): boolean {
	const { right, up, forward } = view;
	const depth = x * forward[0] + y * forward[1] + z * forward[2] + view.distance;
	out[start + 2] = depth;
	if (!(depth > view.distance * 1e-4)) return false;
	const by = view.focal / depth;
	out[start] = view.cx + (x * right[0] + y * right[1] + z * right[2]) * by;
	out[start + 1] = view.cy - (x * up[0] + y * up[1] + z * up[2]) * by;
	return true;
}

/** The point relative to the middle of the view that is under a pixel, at the distance of that middle. */
export function pointAt(view: Lens, pixel: { x: number; y: number }): Triple {
	const by = view.distance / view.focal;
	return add(times(view.right, (pixel.x - view.cx) * by), times(view.up, (view.cy - pixel.y) * by));
}

/** The distance from which a sphere of this size fills the view, less what the margins cover. */
export function fitDistance(size: number, { width, height }: Viewport, margin = 0.1) {
	const wide = tanHalf * width / Math.max(1, height);
	// Seen at a slant, orbits are wider than high.
	return size * (Math.max(1 / wide, 0.72 / tanHalf) / (1 - margin) + 0.25);
}

export type Limits = { nearest: number; farthest: number };

/**
 * Zooms by a factor. In: what is `under` the pointer stays there, seen from the middle
 * of the view. Out: the middle goes back to the body in focus, and is there at the
 * farthest distance.
 */
export function zoom(camera: OrreryCamera, factor: number, { nearest, farthest }: Limits, under: Triple = none): OrreryCamera {
	const distance = clamp(camera.distance / factor, nearest, farthest);
	if (distance === camera.distance) return camera;
	if (distance < camera.distance) {
		return { ...camera, distance, offset: add(camera.offset, times(under, 1 - distance / camera.distance)) };
	}
	const left = farthest > camera.distance ? (farthest - distance) / (farthest - camera.distance) : 0;
	return { ...camera, distance, offset: times(camera.offset, left) };
}

export const turn = (camera: OrreryCamera, yaw: number, pitch: number): OrreryCamera => ({
	...camera, yaw: normalizeYaw(camera.yaw + yaw),
	// Unlike the galaxy, a system can be seen from both sides without a jump.
	pitch: clamp(camera.pitch + pitch, -89.9, 89.9),
});

export function pan(camera: OrreryCamera, view: Lens, dx: number, dy: number): OrreryCamera {
	const by = view.distance / view.focal;
	return { ...camera, offset: add(camera.offset, add(times(view.right, -dx * by), times(view.up, dy * by))) };
}

/** Keep the moving midpoint anchored at focus depth. The engine handles
 * the zoom separately, since it can change focus or leave the system. */
export function moveByTouch(camera: OrreryCamera, view: Lens, { from, to, rotation, tilt }: TouchMotion): OrreryCamera {
	if (!rotation && !tilt) return pan(camera, view, to.x - from.x, to.y - from.y);
	const side = camera.pitch < 0 ? -1 : 1;
	// Keep the current side at the horizon so the next sample cannot reverse the tilt.
	if (tilt) return { ...camera, pitch: side * clamp(Math.abs(camera.pitch) + tilt, 0.1, 89.9) };
	const next = turn(camera, -side * rotation / radians, 0);
	const after = lens(next, view, { x: view.cx, y: view.cy });
	return { ...next, offset: add(next.offset, minus(pointAt(view, from), pointAt(after, to))) };
}

/** The same view with another body in focus. `from` and `to` are the places of both. */
export const refocus = (camera: OrreryCamera, focus: number, from: Triple, to: Triple): OrreryCamera =>
	focus === camera.focus ? camera : { ...camera, focus, offset: add(camera.offset, minus(from, to)) };

export type Flight = { readonly duration: number; at: (elapsed: number) => OrreryCamera };

/** How strongly a flight zooms out to go far, as in "Smooth and efficient zooming and panning" by van Wijk and Nuij. */
const rise = 1.3;

/**
 * A flight from one view to another with the same body in focus. It zooms out on the
 * way if the other view is far away, so that things pass by at an even speed.
 */
export function flight(from: OrreryCamera, to: OrreryCamera): Flight {
	const way = minus(to.offset, from.offset);
	const far = length(way);
	const [w0, w1] = [from.distance, to.distance];
	const yaw = ((to.yaw - from.yaw) % 360 + 540) % 360 - 180;
	const r2 = rise * rise;
	let total: number;
	let path: (s: number) => [share: number, distance: number];
	if (far < 1e-6 * Math.min(w0, w1)) {
		total = Math.abs(Math.log(w1 / w0)) / rise;
		path = s => [total ? s / total : 1, w0 * Math.exp(Math.sign(w1 - w0) * rise * s)];
	} else {
		const bend = (sign: 1 | -1, w: number) => (w1 * w1 - w0 * w0 + sign * r2 * r2 * far * far) / (2 * w * r2 * far);
		// ln(√(b² + 1) − b), without the loss of digits for a large b.
		const [r0, r1] = [-Math.asinh(bend(1, w0)), -Math.asinh(bend(-1, w1))];
		total = (r1 - r0) / rise;
		path = s => [
			w0 / (r2 * far) * (Math.cosh(r0) * Math.tanh(rise * s + r0) - Math.sinh(r0)),
			w0 * Math.cosh(r0) / Math.cosh(rise * s + r0),
		];
	}
	const duration = clamp(420 + 260 * total, 450, 2_200);
	return {
		duration,
		at: elapsed => {
			const share = clamp(elapsed / duration, 0, 1);
			if (share >= 1) return to;
			const eased = ease(share);
			const [along, distance] = path(eased * total);
			return {
				focus: to.focus, distance, offset: add(from.offset, times(way, clamp(along, 0, 1))),
				yaw: normalizeYaw(from.yaw + yaw * eased), pitch: from.pitch + (to.pitch - from.pitch) * eased,
			};
		},
	};
}

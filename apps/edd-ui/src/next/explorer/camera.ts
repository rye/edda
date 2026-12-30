// Orbit camera and projection for the explorer ("Camera, projection and
// height"). World coordinates are the store's: X right, Y galactic north,
// Z toward the core, light years. Screen pixels are CSS pixels with the
// origin at the top left; pixel `(i, j)` covers `[i, i+1) × [j, j+1)`.
import type { Manifest } from "./tile-format";

export type Mode = "2d" | "3d";
export interface Vec3 { x: number; y: number; z: number }
export interface Camera {
	mode: Mode;
	target: Vec3;
	/** Light years from the eye to the target; also sets the 2D scale. */
	distance: number;
	/** Degrees about +Y; 0 looks toward +Z. Ignored in 2D. */
	yaw: number;
	/** Degrees above the plane, `±[5, 89.9]`. Ignored in 2D (always top-down). */
	pitch: number;
}
export interface Viewport { width: number; height: number }
export interface ScreenPoint { x: number; y: number }

export const fovDegrees = 50;
export const minDistance = 2;
export const maxDistance = 400_000;
export const minPitch = 5;
export const maxPitch = 89.9;
export const flyDurationMs = 600;
export const systemDistance = 60;
/** Range over which leaf positions take priority over the distant disc. */
export const localFieldLy = 850;
export const defaultPitch = 45;
/**
 * How far from the eye a 3D view draws: `drawRangeFactor` times the distance
 * to its target when close, a multiple that doubles with every
 * `drawRangeWiden` light years of that distance, and never less than
 * `minDrawRange`. Close to a system the view is the stars around it, not
 * the whole disc seen edge-on behind them; a view of a region or of the
 * galaxy reaches all of it.
 */
export const drawRangeFactor = 2.5;
export const drawRangeWiden = 500;
export const minDrawRange = 60;
/** Share of the draw range past which items fade out. */
export const drawFadeFrom = 0.4;
/** Light years from the eye at which a 3D view stops drawing. */
export function drawRange(distance: number) {
	const d = clampDistance(distance);
	return Math.max(minDrawRange, drawRangeFactor * d * (1 + d / drawRangeWiden));
}
const radians = Math.PI / 180;
const tanHalf = Math.tan(fovDegrees / 2 * radians);

export const clamp = (value: number, low: number, high: number) => Math.max(low, Math.min(high, value));
export const clampDistance = (distance: number) => clamp(Number.isFinite(distance) ? distance : maxDistance, minDistance, maxDistance);
/** Keeps the pitch's side of the plane and clamps its magnitude to 5°–89.9°. */
export const clampPitch = (pitch: number) => (pitch < 0 ? -1 : 1) * clamp(Math.abs(pitch) || minPitch, minPitch, maxPitch);
/** Yaw normalized to `[0, 360)`. */
export const normalizeYaw = (yaw: number) => ((yaw % 360) + 360) % 360;

export function clampCamera(camera: Camera): Camera {
	return { ...camera, target: { ...camera.target }, distance: clampDistance(camera.distance), yaw: normalizeYaw(camera.yaw), pitch: clampPitch(camera.pitch) };
}

/**
 * A camera resolved against a viewport: an eye, an orthonormal basis
 * (right, up, forward) and the focal length in pixels. 2D uses the same
 * basis looking straight down with +Z up and a fixed scale.
 */
export interface Projection {
	mode: Mode;
	width: number;
	height: number;
	cx: number;
	cy: number;
	/** Pixels per unit of `view / depth` (perspective focal length). */
	focal: number;
	/** Pixels per light year at the target distance; the whole 2D scale. */
	scale: number;
	eye: Vec3;
	right: Vec3;
	up: Vec3;
	forward: Vec3;
	near: number;
	/** Light years from the eye past which nothing is drawn (`drawRange`); infinite in 2D. */
	far: number;
	tanX: number;
	tanY: number;
	target: Vec3;
	distance: number;
}

export function projection(camera: Camera, viewport: Viewport): Projection {
	const width = Math.max(1, viewport.width);
	const height = Math.max(1, viewport.height);
	const focal = height / 2 / tanHalf;
	const distance = clampDistance(camera.distance);
	const flat = camera.mode === "2d";
	const yaw = flat ? 0 : camera.yaw * radians;
	const pitch = flat ? Math.PI / 2 : clampPitch(camera.pitch) * radians;
	const heading = { x: Math.sin(yaw), z: Math.cos(yaw) };
	const forward = { x: heading.x * Math.cos(pitch), y: -Math.sin(pitch), z: heading.z * Math.cos(pitch) };
	const right = { x: Math.cos(yaw), y: 0, z: -Math.sin(yaw) };
	// up = forward × right
	const up = {
		x: forward.y * right.z - forward.z * right.y,
		y: forward.z * right.x - forward.x * right.z,
		z: forward.x * right.y - forward.y * right.x,
	};
	const { target } = camera;
	const eye = { x: target.x - forward.x * distance, y: target.y - forward.y * distance, z: target.z - forward.z * distance };
	return {
		mode: camera.mode, width, height, cx: width / 2, cy: height / 2, focal, scale: focal / distance,
		eye, right, up, forward, near: distance * 1e-4, far: flat ? Infinity : drawRange(distance), tanX: tanHalf * width / height, tanY: tanHalf, target: { ...target }, distance,
	};
}

/**
 * Projects a world point. Writes screen x, y and depth (light years along
 * the view axis) to `out` and returns false when the point is behind the
 * near plane (3D only).
 */
export function projectTo(p: Projection, x: number, y: number, z: number, out: Float64Array | number[]): boolean {
	const dx = x - p.eye.x, dy = y - p.eye.y, dz = z - p.eye.z;
	const depth = dx * p.forward.x + dy * p.forward.y + dz * p.forward.z;
	const vx = dx * p.right.x + dz * p.right.z;
	const vy = dx * p.up.x + dy * p.up.y + dz * p.up.z;
	if (p.mode === "2d") {
		out[0] = p.cx + vx * p.scale;
		out[1] = p.cy - vy * p.scale;
		out[2] = depth;
		return true;
	}
	if (depth <= p.near) return false;
	const k = p.focal / depth;
	out[0] = p.cx + vx * k;
	out[1] = p.cy - vy * k;
	out[2] = depth;
	return true;
}

export function project(p: Projection, point: Vec3): (ScreenPoint & { depth: number }) | undefined {
	const out = [0, 0, 0];
	return projectTo(p, point.x, point.y, point.z, out) ? { x: out[0], y: out[1], depth: out[2] } : undefined;
}

/** Pixels per light year at a world point (constant in 2D). */
export function scaleAt(p: Projection, point: Vec3) {
	if (p.mode === "2d") return p.scale;
	const depth = (point.x - p.eye.x) * p.forward.x + (point.y - p.eye.y) * p.forward.y + (point.z - p.eye.z) * p.forward.z;
	return depth > p.near ? p.focal / depth : Infinity;
}

/** World point under a pixel on the plane `Y = plane` (default the target's Y), or undefined above the horizon. */
export function unproject(p: Projection, pixel: ScreenPoint, plane = p.target.y): Vec3 | undefined {
	const sx = (pixel.x - p.cx) / p.focal;
	const sy = -(pixel.y - p.cy) / p.focal;
	if (p.mode === "2d") {
		const ox = p.target.x + (pixel.x - p.cx) / p.scale;
		const oz = p.target.z - (pixel.y - p.cy) / p.scale;
		return { x: ox, y: plane, z: oz };
	}
	const dir = {
		x: p.forward.x + p.right.x * sx + p.up.x * sy,
		y: p.forward.y + p.right.y * sx + p.up.y * sy,
		z: p.forward.z + p.right.z * sx + p.up.z * sy,
	};
	if (Math.abs(dir.y) < 1e-12) return;
	const t = (plane - p.eye.y) / dir.y;
	if (!(t > 0)) return;
	return { x: p.eye.x + dir.x * t, y: plane, z: p.eye.z + dir.z * t };
}

/** Zoom about the cursor, returning smoothly to the pivot near the 3D horizon. */
export function zoomAt(camera: Camera, viewport: Viewport, pixel: ScreenPoint | undefined, factor: number): Camera {
	const distance = clampDistance(camera.distance / factor);
	if (distance === camera.distance) return camera;
	const anchor = pixel && unproject(projection(camera, viewport), pixel);
	if (!anchor) return { ...camera, distance };
	const { x, y, z } = camera.target;
	const dx = anchor.x - x, dz = anchor.z - z;
	// A ray grazing the plane can intersect it arbitrarily far away. Keep
	// normal anchors exact. Beyond one orbit radius, let the displacement
	// decay to zero at the horizon, matching the fallback above it.
	const weight = camera.mode === "3d" ? Math.min(1, camera.distance ** 2 / (dx * dx + dz * dz)) : 1;
	const shift = (1 - distance / camera.distance) * weight;
	return {
		...camera, distance,
		target: { x: x + dx * shift, y, z: z + dz * shift },
	};
}

/** World point that a drag holds at a pixel. Ease the sample row toward a
 * safe distance from the horizon. Carry the remaining motion at target
 * scale. Both position and speed match at the join, and the ray never gets
 * parallel to the plane. */
export function ground(camera: Camera, viewport: Viewport, pixel: ScreenPoint) {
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

/** Drags the target plane so the point under `from` ends under `to`. Near the horizon it goes on at a limited speed. */
export function panPixels(camera: Camera, viewport: Viewport, from: ScreenPoint, to: ScreenPoint): Camera {
	const a = ground(camera, viewport, from), b = ground(camera, viewport, to);
	const { x, y, z } = camera.target;
	return { ...camera, target: { x: x + a.x - b.x, y, z: z + a.z - b.z } };
}

/** Moves the view by a screen delta at the target's scale, along the ground plane. */
export function panBy(camera: Camera, viewport: Viewport, dx: number, dy: number): Camera {
	const p = projection(camera, viewport);
	// Screen up projected onto the ground plane; it flips when looking from below.
	const length = Math.hypot(p.up.x, p.up.z) || 1;
	const along = dy / p.scale;
	const across = -dx / p.scale;
	return {
		...camera,
		target: {
			x: camera.target.x + p.right.x * across + p.up.x / length * along,
			y: camera.target.y,
			z: camera.target.z + p.right.z * across + p.up.z / length * along,
		},
	};
}

/** Change only galactic Y. Solve for the displacement that projects the
 * original target dy pixels from center. Near overhead the Y axis points
 * into the screen. Bound its gain and continue along the tangent before
 * the perspective denominator can vanish. */
export function panHeight(camera: Camera, viewport: Viewport, dy: number): Camera {
	if (camera.mode !== "3d") return camera;
	const { forward, up, focal } = projection(camera, viewport);
	const pixels = focal * Math.max(0.25, up.y);
	const ratio = -dy * forward.y / pixels;
	const gain = ratio <= 0.5 ? 1 / (1 - ratio) : 4 - 1 / ratio;
	const y = camera.target.y + camera.distance * dy * gain / pixels;
	return { ...camera, target: { ...camera.target, y } };
}

/** Keyboard steps are symmetric, so the opposite key undoes a step. */
export function stepHeight(camera: Camera, viewport: Viewport, direction: number): Camera {
	const p = projection(camera, viewport);
	const y = camera.target.y + direction * panStep / (p.scale * Math.max(0.25, p.up.y));
	return { ...camera, target: { ...camera.target, y } };
}

/** Rotates about the target in degrees. Pitch stays on its side of the plane. */
export function orbit(camera: Camera, dYaw: number, dPitch: number): Camera {
	const side = camera.pitch < 0 ? -1 : 1;
	const pitch = side * clamp(side * (camera.pitch + dPitch), minPitch, maxPitch);
	return { ...camera, yaw: normalizeYaw(camera.yaw + dYaw), pitch };
}

export const orbitPixels = (camera: Camera, dx: number, dy: number, degreesPerPixel = 0.25) =>
	orbit(camera, dx * degreesPerPixel, dy * degreesPerPixel);

/** Switches 2D/3D keeping the target at the screen center and the scale at the target distance. */
export function toggleMode(camera: Camera, mode: Mode = camera.mode === "2d" ? "3d" : "2d"): Camera {
	return { ...camera, mode };
}

/** Full-galaxy view: the manifest root square fitted to the viewport. */
export function homeCamera(manifest: Pick<Manifest, "root">, viewport: Viewport, mode: Mode = "2d"): Camera {
	const { x0, z0, edgeLy } = manifest.root;
	const width = Math.max(1, viewport.width), height = Math.max(1, viewport.height);
	const distance = clampDistance(edgeLy * height / (2 * tanHalf * Math.min(width, height)));
	return { mode, target: { x: x0 + edgeLy / 2, y: 0, z: z0 + edgeLy / 2 }, distance, yaw: 0, pitch: defaultPitch };
}

export const panStep = 64;
export const zoomStep = 1.25;
export const yawStep = 15;
export const pitchStep = 10;

/** Camera after a navigation key, or undefined if the key is not a camera key. */
export function keyStep(camera: Camera, viewport: Viewport, key: string, home: Camera): Camera | undefined {
	switch (key) {
		case "PageUp": return camera.mode === "3d" ? stepHeight(camera, viewport, 1) : undefined;
		case "PageDown": return camera.mode === "3d" ? stepHeight(camera, viewport, -1) : undefined;
		case "ArrowLeft": return panBy(camera, viewport, panStep, 0);
		case "ArrowRight": return panBy(camera, viewport, -panStep, 0);
		case "ArrowUp": return panBy(camera, viewport, 0, panStep);
		case "ArrowDown": return panBy(camera, viewport, 0, -panStep);
		case "+": case "=": return zoomAt(camera, viewport, undefined, zoomStep);
		case "-": case "−": case "_": return zoomAt(camera, viewport, undefined, 1 / zoomStep);
		case "q": case "Q": return camera.mode === "3d" ? orbit(camera, -yawStep, 0) : camera;
		case "e": case "E": return camera.mode === "3d" ? orbit(camera, yawStep, 0) : camera;
		case "r": case "R": return camera.mode === "3d" ? orbit(camera, 0, pitchStep) : camera;
		case "v": case "V": return camera.mode === "3d" ? orbit(camera, 0, -pitchStep) : camera;
		case "2": return toggleMode(camera, "2d");
		case "3": return toggleMode(camera, "3d");
		case "0": return { ...home, mode: camera.mode };
	}
}

export const ease = (t: number) => {
	const u = clamp(t, 0, 1);
	return u < 0.5 ? 4 * u * u * u : 1 - (-2 * u + 2) ** 3 / 2;
};

/** Interpolated camera at `t ∈ [0, 1]` with cubic easing; distance moves geometrically, yaw the short way. */
export function flyTo(from: Camera, to: Camera, t: number): Camera {
	if (t >= 1) return clampCamera(to);
	// Approach the orthographic plane from above, preserving the stored
	// orbit for the return trip. Only the endpoints switch projection.
	if (from.mode !== to.mode) {
		const overhead = (camera: Camera): Camera => ({ ...camera, mode: "3d", pitch: maxPitch, yaw: 0 });
		return flyTo(from.mode === "2d" ? overhead(from) : from, to.mode === "2d" ? overhead(to) : to, t);
	}
	const e = ease(t);
	const lerp = (a: number, b: number) => a + (b - a) * e;
	const turn = ((to.yaw - from.yaw) % 360 + 540) % 360 - 180;
	return {
		mode: to.mode,
		target: { x: lerp(from.target.x, to.target.x), y: lerp(from.target.y, to.target.y), z: lerp(from.target.z, to.target.z) },
		distance: clampDistance(Math.exp(lerp(Math.log(clampDistance(from.distance)), Math.log(clampDistance(to.distance))))),
		yaw: normalizeYaw(from.yaw + turn * e),
		pitch: clampPitch(lerp(from.pitch, to.pitch)),
	};
}

/** Destination for flying to a system: centered at `systemDistance` ly, orientation kept. */
export const cameraAt = (camera: Camera, point: Vec3, distance = systemDistance): Camera =>
	({ ...camera, target: { ...point }, distance: clampDistance(distance) });

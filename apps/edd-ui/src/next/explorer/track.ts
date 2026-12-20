import { clampCamera, flyTo, normalizeYaw, type Camera } from "./camera";
import { maxCoordinate } from "./url-state";

export interface Pose { ms: number; camera: Camera }
export type Track = readonly Pose[];
export const maxDuration = 60_000;
export const maxPoses = 7_200;
export const storageKey = "eddington.explorer.track.v1";

// Fixed framing in world units. Repeated runs don't depend on the current
// camera or the arrival of a new tile generation.
export const sweep: Track = [
	[0, 89.9, 0, 98_000], [4000, 60, 8, 98_000], [7000, 45, 26, 81_000],
	[10_000, 12, 60, 69_000], [14_000, 89.9, 90, 98_000],
].map(([ms, pitch, yaw, distance]) => ({ ms, camera: { mode: "3d", target: { x: 0, y: 0, z: 25_000 }, pitch, yaw, distance } }));

// Retrace the same sightlines through the local tile hierarchy in both directions.
export const starSweep: Track = [
	[0, 44, 12, 6000], [36_000, 30, 36, 12], [72_000, 44, 12, 6000],
].map(([ms, pitch, yaw, distance]) => ({ ms, camera: { mode: "3d", target: { x: 0, y: 0, z: 0 }, pitch, yaw, distance } }));

// The profiler parks at each waypoint until the map has finished blending.
// Times here are motion only. The last leg returns to the starting view.
export const landingSweep: Track = [
	[0, 115.1, 19047.9, 1178.9, 274.3, 5],
	[1200, -2330.3, 18488.1, 12401.4, 270.6, 89.9],
	[3200, -9530, 19808, 2150, 325, 24],
	[4100, 115.1, 19047.9, 1178.9, 274.3, 5],
].map(([ms, x, z, distance, yaw, pitch]) => ({ ms, camera: { mode: "3d", target: { x, y: 0, z }, distance, yaw, pitch } }));

export function readTrack(raw: string | null): Track | undefined {
	if (!raw || raw.length > 2_000_000) return;
	try {
		const poses: Pose[] = JSON.parse(raw);
		if (!Array.isArray(poses) || poses.length < 2 || poses.length > maxPoses || poses[0].ms !== 0) return;
		let previous = -1;
		for (const { ms, camera } of poses) {
			if (!Number.isFinite(ms) || ms <= previous || ms > maxDuration) return;
			if (camera.mode !== "2d" && camera.mode !== "3d") return;
			const { x, y, z } = camera.target;
			if (![x, y, z].every(v => Number.isFinite(v) && Math.abs(v) <= maxCoordinate)) return;
			if (!Number.isFinite(camera.yaw) || camera.yaw < 0 || camera.yaw >= 360) return;
			const bounded = clampCamera(camera);
			if (bounded.pitch !== camera.pitch || bounded.distance !== camera.distance) return;
			previous = ms;
		}
		return poses;
	} catch {
		return;
	}
}

/** Linear in elapsed time (and log distance), taking the short way across north.
 * Recorded motion already contains any easing. Only the presets add easing. */
export function cameraOn(track: Track, ms: number): Camera {
	let left = 0, right = track.length - 1;
	if (ms <= 0) return { ...track[0].camera };
	if (ms >= track[right].ms) return { ...track[right].camera };
	while (right - left > 1) {
		const mid = (left + right) >>> 1;
		if (track[mid].ms <= ms) left = mid;
		else right = mid;
	}
	const a = track[left], b = track[right], progress = (ms - a.ms) / (b.ms - a.ms);
	if (track === landingSweep && progress === 0) return { ...a.camera };
	const t = track === landingSweep ? progress * progress * (3 - 2 * progress)
		: track === starSweep ? (1 - Math.cos(progress * Math.PI)) / 2 : progress;
	const from = a.camera, to = b.camera;
	if (track === sweep) return flyTo(from, to, t);
	const mix = (x: number, y: number) => x + (y - x) * t;
	// Quadratic Bézier in the disk with a control point offset by a
	// quarter of the chord. Ease to zero velocity at both ends.
	const bow = track === landingSweep ? 0.5 * t * (1 - t) : 0;
	return {
		mode: from.mode,
		target: {
			x: mix(from.target.x, to.target.x) - bow * (to.target.z - from.target.z),
			y: mix(from.target.y, to.target.y),
			z: mix(from.target.z, to.target.z) + bow * (to.target.x - from.target.x),
		},
		yaw: normalizeYaw(from.yaw + ((to.yaw - from.yaw + 540) % 360 - 180) * t),
		pitch: Math.sign(from.pitch) === Math.sign(to.pitch) ? mix(from.pitch, to.pitch) : from.pitch,
		distance: Math.exp(mix(Math.log(from.distance), Math.log(to.distance))),
	};
}

export interface Sample {
	ms: number;
	interval: number;
	draw: number;
	renderer: "CPU" | "WebGL2";
	points: number;
	systems: number;
	tiles: number;
	pending: number;
	pitch: number;
	distance: number;
}
export function stats(samples: readonly Sample[]) {
	const times = samples.map(s => s.interval).sort((a, b) => a - b);
	const elapsed = times.reduce((sum, t) => sum + t, 0);
	return {
		frames: times.length,
		fps: elapsed ? 1000 * times.length / elapsed : 0,
		p95: times[Math.ceil(times.length * 0.95) - 1] ?? 0,
		worst: times.at(-1) ?? 0,
		renderer: [...new Set(samples.map(s => s.renderer))].join(" + "),
	};
}

import { handoffZoom } from "../../orrery/handoff";
import { clamp, fovDegrees, normalizeYaw, systemDistance, type Camera, type Vec3 } from "../camera";

// Eye-to-pivot distances in ly, in order from wide to system. The nearby
// stars fade into a field around 250 ly. At sector scale a 1,500 ly journey
// spans the view, then shrinks to a small cluster by the wide transition.
export const distances = [10_000, 1_600, 250, systemDistance] as const;

export function smoothStep(value: number) {
	const x = clamp(value, 0, 1);
	return x * x * (3 - 2 * x);
}

// One unit per mix. The camera flies in log distance, so interpolate in
// that same space and ease at each anchor when blending instruments.
export function soundPosition(distance: number, anchors: readonly number[] = distances) {
	for (let i = 0; i < anchors.length - 1; i++) {
		const from = anchors[i], to = anchors[i + 1];
		if (distance >= to) return i + Math.max(0, Math.log(from / distance) / Math.log(from / to));
	}
	return 3;
}

export function cameraMotion(previous: Camera, camera: Camera, seconds: number, previousShare = 0, share = 0) {
	// The orrery moves the pivot to keep the star aligned. This is zoom,
	// even when the galaxy camera stays at its minimum distance.
	if (share > 0 || previousShare > 0) {
		const change = share - previousShare;
		const cut = Math.abs(change) === 1 || seconds <= 0 || seconds > .25;
		const depth = cut ? 0 : change * handoffZoom / (3.3 * Math.max(seconds, .008));
		return { pan: 0, travel: 0, spin: 0, yaw: 0, zoom: Math.abs(depth), depth, share };
	}
	// Ignore discontinuities when returning from another tab or changing projection.
	if (seconds <= 0 || seconds > .25 || previous.mode !== camera.mode) previous = camera;
	const dt = Math.max(seconds, .008);
	const dx = camera.target.x - previous.target.x, dy = camera.target.y - previous.target.y, dz = camera.target.z - previous.target.z;
	const flat = camera.mode === "2d";
	const heading = flat ? 0 : camera.yaw * Math.PI / 180;
	// Measure lateral movement in view heights per second. Equal drags at
	// system and galaxy scale should give the same wind.
	const travelScale = Math.sqrt(camera.distance * previous.distance) * dt * 2 * Math.tan(fovDegrees * Math.PI / 360) * .9;
	const yaw = flat ? 0 : (normalizeYaw(camera.yaw - previous.yaw + 180) - 180) / (155 * dt);
	const tilt = flat ? 0 : (camera.pitch - previous.pitch) / (155 * dt);
	const depth = Math.log(previous.distance / camera.distance) / (3.3 * dt);
	return {
		pan: Math.hypot(dx, dy, dz) / travelScale,
		travel: Math.tanh((dx * Math.cos(heading) - dz * Math.sin(heading)) / travelScale),
		spin: Math.hypot(yaw, tilt), yaw, zoom: Math.abs(depth), depth, share,
	};
}

export function systemFocus(camera: Camera, selected?: Vec3) {
	if (!selected) return .4;
	const { x, y, z } = camera.target;
	const offset = Math.hypot(x - selected.x, y - selected.y, z - selected.z);
	return .4 + .6 * smoothStep(1 - offset / (.55 * camera.distance));
}

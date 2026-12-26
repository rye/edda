/**
 * The way from the galaxy map into a system and back, without any drawing.
 *
 * The galaxy map can't come closer than `minDistance`. Zooming in further there moves
 * along a way from 0, the galaxy map, to 1, the whole system. It takes some zooming,
 * and once that stops, the way finishes on its own: ahead after a small part of it,
 * and back only before that. So it never stops halfway, nor flickers at an end.
 */
import { clamp, minDistance, projection, type Camera, type ScreenPoint, type Vec3, type Viewport } from "../explorer/camera";

export type Handoff = {
	/** From 0 for the galaxy map to 1 for the system. */
	readonly share: number;
	/** The end that it came from. */
	readonly from: "galaxy" | "system";
	/** Whether it stands still because there is nothing to show yet. */
	readonly waits?: boolean;
};
export const inGalaxy: Handoff = { share: 0, from: "galaxy" };
export const inSystem: Handoff = { share: 1, from: "system" };

/** How much zooming, as the logarithm of its factor, the whole way takes. */
export const handoffZoom = 1.6;
/** The part of the way after which it goes on to the other end. */
export const commitShare = 0.15;
/** Milliseconds without zooming after which the way goes on to the other end. */
export const handoffIdleMs = 90;
/** Going back takes longer, so that slow turns of a wheel add up. */
export const handoffBackMs = 450;
/** Milliseconds that the whole way takes on its own. */
export const handoffMs = 1_150;
/** The part of the way that shows nothing of the system yet, so that it can wait there until something can. */
export const waitShare = 0.28;
/** Milliseconds between two pictures. After a wait the way goes on by as much, however long ago the last one was. */
const ordinaryStep = 1000 / 60;

/** How much farther than a view of the whole system the camera can go before it leaves. */
export const leaveFactor = 1.2;

/** The way after zooming by a factor of `exp(amount)`: more than 0 is in. */
export function zoomed(at: Handoff, amount: number): Handoff {
	const share = clamp(at.share + amount / handoffZoom, 0, 1);
	return share === 0 ? inGalaxy : share === 1 ? inSystem : { ...at, share };
}

/** Where a way that nobody pushes ends. */
export const destination = ({ share, from }: Handoff): 0 | 1 =>
	from === "galaxy" ? share >= commitShare ? 1 : 0 : share <= 1 - commitShare ? 0 : 1;

/** How long nobody must zoom before the way finishes on its own. */
export const patience = (at: Handoff) => destination(at) === (at.from === "galaxy" ? 0 : 1) ? handoffBackMs : handoffIdleMs;

/** The way after some time without zooming. */
export function settled(at: Handoff, elapsed: number, end = destination(at)): Handoff {
	const step = elapsed / handoffMs;
	const share = end ? Math.min(1, at.share + step) : Math.max(0, at.share - step);
	return share === 0 ? inGalaxy : share === 1 ? inSystem : { ...at, share };
}

/**
 * The next picture of a way that ends by itself. As long as the system isn't `ready`, it
 * waits at `waitShare`, or wherever it is behind that, and then goes on from the
 * very picture that was there.
 */
export function along(at: Handoff, elapsed: number, end: 0 | 1, ready: boolean): Handoff {
	const next = settled(at, at.waits ? Math.min(elapsed, ordinaryStep) : elapsed, end);
	if (!end || ready || next.share <= waitShare) return next.waits ? { share: next.share, from: next.from } : next;
	return { share: Math.max(at.share, waitShare), from: at.from, waits: true };
}

const smooth = (from: number, to: number, value: number) => {
	const share = clamp((value - from) / (to - from), 0, 1);
	return share * share * (3 - 2 * share);
};

/** How much of the way both cameras have come, in the logarithm of the distance: at an even speed, but for its ends. */
function come(share: number) {
	const [slow, slower] = [0.15, 0.35];
	const whole = 1 - (slow + slower) / 2;
	const [on, left] = [clamp(share, 0, 1), 1 - clamp(share, 0, 1)];
	return on < slow ? on * on / 2 / slow / whole : left < slower ? 1 - left * left / 2 / slower / whole : (on - slow / 2) / whole;
}

/**
 * How far away the system is, in the unit of `start` and `end`. Both maps use the same
 * distance, so the scale is right on all of the way from light years to the orbits.
 */
export const distanceAt = (share: number, start: number, end: number) => end * (start / end) ** (1 - come(share));

/** The part of the way after which nothing of the galaxy map shows. Until then its star and that of the system are in one place. */
export const blendEnd = 0.75;

/** How the two pictures mix at a part of the way. */
export function mixAt(share: number) {
	return {
		/** Of the dark sky of the system over the stars of the galaxy map. */
		backdrop: smooth(0.2, blendEnd, share),
		/** Of the star itself. The galaxy map already shows it at the start. */
		star: smooth(0, 0.12, share),
		/** Of the least size of a star, from a dot like the others. */
		grown: 0.28 + 0.72 * smooth(0, 0.6, share),
		/** Of what surrounds the galaxy map, all of which is gone where the way can wait. */
		away: smooth(0, waitShare, share),
		/** Of orbits, planets and names. */
		detail: smooth(0.36, 0.85, share),
		/** Of the way from the direction of the galaxy map to that of the system. */
		turn: smooth(0.25, 1, share),
		/** Of the way from the main star to the middle of the system, or to where the camera was in it. */
		aside: smooth(blendEnd, 1, share),
	};
}

/** How close to the star the eye of the galaxy map comes, in light years. From there on, no other star moves visibly. */
const closest = 0.012;
export const auPerLy = 63_241.077;
/** How far away a system is assumed to end up until somebody knows what is in it, in astronomical units. */
export const usualEnd = 15;

/** How far the eye of a galaxy camera is from a star along the view, in light years. */
export function depthOf(camera: Camera, star: Vec3, viewport: Viewport) {
	if (camera.mode === "2d") return camera.distance;
	const { forward, eye } = projection(camera, viewport);
	return Math.max(closest, (star.x - eye.x) * forward.x + (star.y - eye.y) * forward.y + (star.z - eye.z) * forward.z);
}

/**
 * The galaxy camera at a part of the way. The eye flies to the star, so the others
 * drift past it, and the star goes to `rest`, where the middle of the system will be.
 * The camera keeps its direction. `away` is how far the star is, in light years.
 */
export function approach(camera: Camera, star: Vec3, share: number, away: number, viewport: Viewport, rest = { x: viewport.width / 2, y: viewport.height / 2 }): Camera {
	const { right, up, forward, eye, distance, focal, scale, cx, cy } = projection(camera, viewport);
	// From above there is no eye to move: the map scrolls to the star.
	if (camera.mode === "2d") {
		const { x, y, z } = camera.target;
		const by = smooth(0, 0.6, share);
		const [aside, over] = [(rest.x - cx) / scale, (cy - rest.y) / scale];
		const to = { x: star.x - right.x * aside - up.x * over, y: star.y, z: star.z - right.z * aside - up.z * over };
		return { ...camera, target: { x: x + (to.x - x) * by, y: y + (to.y - y) * by, z: z + (to.z - z) * by } };
	}
	const along = ({ x, y, z }: Vec3) => (star.x - eye.x) * x + (star.y - eye.y) * y + (star.z - eye.z) * z;
	const depth = Math.max(closest, along(forward));
	const next = Math.max(closest, away);
	const by = smooth(0, 0.75, share);
	const toRight = next * (along(right) / depth * (1 - by) + (rest.x - cx) / focal * by);
	const toUp = next * (along(up) / depth * (1 - by) + (cy - rest.y) / focal * by);
	const ahead = distance - next;
	return {
		...camera,
		target: {
			x: star.x - right.x * toRight - up.x * toUp + forward.x * ahead,
			y: star.y - right.y * toRight - up.y * toUp + forward.y * ahead,
			z: star.z - right.z * toRight - up.z * toUp + forward.z * ahead,
		},
	};
}

/** The galaxy camera that looks at a star from as close as it can. */
export const besideStar = (camera: Camera, star: Vec3): Camera => ({ ...camera, target: { ...star }, distance: minDistance });

/** The galaxy camera after zooming in by a factor, with a star in its place on the screen. */
export function closerTo(camera: Camera, star: Vec3, factor: number): Camera {
	const distance = Math.max(minDistance, camera.distance / factor);
	const by = distance / camera.distance;
	const { x, y, z } = camera.target;
	return { ...camera, distance, target: { x: star.x + (x - star.x) * by, y: star.y + (y - star.y) * by, z: star.z + (z - star.z) * by } };
}

/** Whether zooming in at this view goes into a system rather than closer. */
export const atClosest = (camera: Camera) => camera.distance <= minDistance * 1.02;

/** Within this distance, zooming in on a star that nobody selected can be meant for it. */
export const aimLy = 24;
/** How much zooming, as the logarithm of its factor, has to go to the same star until it is. */
export const aimZoom = 0.3;
/** Milliseconds without zooming after which it starts over. */
export const aimMs = 1_500;

export type Aim = { readonly address?: string; readonly zoomed: number; readonly at: number };
export const noAim: Aim = { zoomed: 0, at: 0 };

/** What zooming by `exp(amount)` adds to the aim, with the star that is under the pointer. */
export function aimed(before: Aim, distance: number, address: string | undefined, amount: number, now: number): Aim {
	if (amount <= 0 || !address || distance > aimLy) return noAim;
	return { address, zoomed: address === before.address && now - before.at < aimMs ? before.zoomed + amount : 0, at: now };
}
/** The star that zooming is clearly meant for. */
export const target = ({ address, zoomed }: Aim) => zoomed >= aimZoom ? address : undefined;

/** Where the map draws a star, which can be past the edges of the screen, and how far it is from the eye. From above, that is no distance. */
export function starPlace(camera: Camera, viewport: Viewport, star: Vec3): ScreenPoint & { depth?: number } | undefined {
	const { eye, right, up, forward, focal, scale, cx, cy } = projection(camera, viewport);
	const [dx, dy, dz] = [star.x - eye.x, star.y - eye.y, star.z - eye.z];
	const depth = camera.mode === "2d" ? undefined : dx * forward.x + dy * forward.y + dz * forward.z;
	if (depth !== undefined && !(depth > 0)) return undefined;
	const by = depth === undefined ? scale : focal / depth;
	return { x: cx + (dx * right.x + dz * right.z) * by, y: cy - (dx * up.x + dy * up.y + dz * up.z) * by, depth };
}
/** Where a star is on the screen, unless it is out of view or too far behind it to be meant. */
export function starOnScreen(camera: Camera, viewport: Viewport, star: Vec3): ScreenPoint | undefined {
	const place = starPlace(camera, viewport, star);
	if (!place) return undefined;
	const { x, y, depth } = place, { width, height, near } = projection(camera, viewport);
	if (depth !== undefined && !(depth > near && depth < camera.distance * 6)) return undefined;
	return x >= 0 && y >= 0 && x <= width && y <= height ? { x, y } : undefined;
}

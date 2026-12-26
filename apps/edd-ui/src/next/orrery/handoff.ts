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
/** How much farther than a view of the whole system the camera can go before it leaves. */
export const leaveFactor = 1.2;
/** How much farther than that a system looks like a star among others. */
export const approachFactor = 60;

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

const smooth = (from: number, to: number, value: number) => {
	const share = clamp((value - from) / (to - from), 0, 1);
	return share * share * (3 - 2 * share);
};

/** How the two pictures mix at a part of the way. */
export function mixAt(share: number, end: number, start = end * approachFactor) {
	return {
		/** How far away the system is, down to `end`. */
		distance: end * (start / end) ** ((1 - share) ** 1.25) * apart ** (1 - smooth(0, 0.4, share)),
		/** Of the dark sky of the system over the stars of the galaxy map. */
		backdrop: smooth(0.2, 0.8, share),
		/** Of the star itself. The galaxy map already shows it at the start. */
		star: smooth(0, 0.12, share),
		/** Of the least size of a star, from a dot like the others. */
		grown: 0.28 + 0.72 * smooth(0, 0.6, share),
		/** Of what surrounds the galaxy map. */
		away: smooth(0, 0.3, share),
		/** Of orbits, planets and names. */
		detail: smooth(0.36, 0.85, share),
		/** Of the way from the direction of the galaxy map to that of the system. */
		turn: smooth(0.25, 1, share),
		/** Of the way from the main star to the middle of the system, or to where the camera was in it. */
		aside: smooth(0.7, 1, share),
	};
}

/** At first the system is this much farther still, so that its stars are one before they part. */
const apart = 8;

/** How close to the star the eye of the galaxy map comes, in light years. */
const closest = 0.012;

/**
 * The galaxy camera at a part of the way. The eye flies to the star, so the others
 * drift past it, and the star goes to `rest`, where the middle of the system will be.
 * The camera keeps its direction.
 */
export function approach(camera: Camera, star: Vec3, share: number, viewport: Viewport, rest = { x: viewport.width / 2, y: viewport.height / 2 }): Camera {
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
	const next = depth * (closest / depth) ** smooth(0, 1, share);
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

/** Where a star is on the screen, unless it is out of view or too far behind it to be meant. */
export function starOnScreen(camera: Camera, viewport: Viewport, star: Vec3): ScreenPoint | undefined {
	const view = projection(camera, viewport);
	const [dx, dy, dz] = [star.x - view.eye.x, star.y - view.eye.y, star.z - view.eye.z];
	const depth = dx * view.forward.x + dy * view.forward.y + dz * view.forward.z;
	const flat = camera.mode === "2d";
	if (!flat && !(depth > view.near && depth < camera.distance * 6)) return undefined;
	const by = flat ? view.scale : view.focal / depth;
	const x = view.cx + (dx * view.right.x + dz * view.right.z) * by;
	const y = view.cy - (dx * view.up.x + dy * view.up.y + dz * view.up.z) * by;
	return x >= 0 && y >= 0 && x <= view.width && y <= view.height ? { x, y } : undefined;
}

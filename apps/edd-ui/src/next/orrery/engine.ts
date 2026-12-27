/**
 * Runs the orrery on two canvases: time, camera, pointers and keys, and what is drawn
 * when. React only hears about what changes seldom, such as the selected body.
 *
 * Nothing is drawn while nothing moves, except for a picture a few times a second to
 * keep up with the real time.
 */
import { clamp, clampPitch, normalizeYaw, panStep, pitchStep, yawStep, type ScreenPoint, type Viewport } from "../explorer/camera";
import type { TouchMotion } from "../explorer/touch";
import { add, flight, moveByTouch, minus, none, pan, pointAt, refocus, tanHalf, times, turn, zoom, type Flight, type Lens, type OrreryCamera, type Triple } from "./camera";
import { held } from "./held";
import { auPerLy, leaveFactor, mixAt, usualEnd } from "./handoff";
import { placeLabels, Traces, type Label, type LabelRequest } from "./labels";
import { placeAt } from "./orbits";
import { pick, type Target } from "./pick";
import { createRenderer, gridCell, longestPreparation, type Renderer } from "./renderer";
import { bodyFragments } from "./shaders";
import { Sharpness } from "./sharpness";
import type { Chart } from "./map-layout";
import { hiddenAt, Scene, type Spots } from "./scene";
import { stationName } from "../places/names";
import { isOnGround, portCount } from "../places/whereabouts";
import { keyZoom, lightSeconds, sharesOf, stillMotion, usualOptions, type Clock, type Options } from "./settings";
import type { Frame } from "./sizes";
import { hostOf, inPair, lightSecondsPerAu, readSystem, type OrreryRecord, type SystemModel } from "./system";

/** Part of the canvas that panels cover, in CSS pixels. */
export type Insets = { left: number; top: number; right: number; bottom: number };
/** The way from or to the galaxy map: how far along, how far away the system is there in astronomical units, and where that map shows the star. */
export type Approach = { share: number; distance?: (end: number) => number; star?: ScreenPoint };
/** What to multiply places on the flat map by, and then to move them by, for their pixels on the canvas. */
export type MapView = { x: number; y: number; zoom: number };
export type Report = {
	limits: { "+": boolean; "-": boolean; r: boolean; v: boolean };
	/** The size of a cell of the grid, in light-seconds. */
	cell: number;
	/** A length for the bar of the scale, if there is one: it is in light-years as long as that is a good unit. */
	bar?: { value: number; unit: "ly" | "ls"; pixels: number };
	/** Whether a body on the screen has a place that is only estimated. */
	estimated: boolean;
	/** Whether every body on the screen has its real size. */
	real: boolean;
	/** Stars and planets that a view of most of the system leaves out. */
	outside: number;
	clock: Clock;
	/** What moves too fast to show: anything that one could see otherwise, and the selected body. */
	left: { any: boolean; selected: boolean };
};
export type Events = {
	select: (index: number) => void;
	hover: (index: number) => void;
	report: (report: Report) => void;
	/** Somebody zooms out of the system: the logarithm of the factor. */
	leave: (amount: number) => void;
	/** The first picture is there. */
	drawn: () => void;
	/** The browser took the graphics away. */
	lost: () => void;
	/** The browser gave them back. */
	restored: () => void;
};

const clickReach = 5;
const morphMs = 900;
const appearMs = 700;
const litMs = 250;
const flattenMs = 850;
/** How long it takes from the star alone to its whole system, once that is known. */
const arriveMs = 1_300;
const idleMs = 400;
/** Without a change for so long, nothing moves any more. The next picture of something that moves may take longer. */
const stillMs = 300, lateMs = 1_500;
/** From so many times between two pictures it knows how often the screen shows one. */
const screenGaps = 7;
const reportMs = 200;
const labelFade = 4;
/** As long as the system grows, only this many of the largest have names. */
const earlyLabels = 4;
const doubleClickMs = 350;

/** The radius in pixels of the mark on the barycenter of two stars. */
const markPixels = 5;
/** No date is farther from 1970 than a little more than this, in milliseconds. */
const lastTime = 8e15;

/** The most pixels that a star is enlarged to as long as nobody knows what is around it. */
const unknownStar = 10;
/** How many pixels past the edge of a body a finger still reaches it. That makes the smallest one more than 44 pixels wide. */
const fingerReach = 22;
/** Bodies have all of their size from a bit farther away than any view of everything, which on a wide window can be 1.27 times as far as `around`. */
const grownBy = 1.3;
const longestBar = 110;
/** A round length for the bar of the scale, from the pixels of an astronomical unit. */
export function barOf(scale: number): Report["bar"] {
	const [ly, ls] = [longestBar / scale / auPerLy, longestBar / scale * lightSecondsPerAu];
	const unit = ly >= 0.01 ? "ly" : "ls";
	const most = unit === "ly" ? ly : ls;
	const power = 10 ** Math.floor(Math.log10(most));
	const value = [5, 2, 1].map(step => step * power).find(value => value <= most) ?? power;
	return { value, unit, pixels: value / most * longestBar };
}

/** The camera on the way from the galaxy map. The main star stays on that of the map as long as one can see it, even if the middle is next to it. */
export function cameraOnWay(scene: Scene, camera: OrreryCamera, share: number, distance: number, leaving: Triple = none): OrreryCamera {
	const main = scene.placeOf(scene.model.main < 0 ? camera.focus : scene.model.main) ?? none, home = scene.placeOf(camera.focus) ?? none;
	const { aside } = mixAt(share);
	return { ...camera, distance, offset: add(times(leaving, aside), times(minus(main, home), 1 - aside)) };
}
/** Where the middle of the view is on the way. The galaxy map takes its star there, too, so this only follows panels that changed since. */
export function middleOnWay(share: number, star: ScreenPoint, middle: ScreenPoint): ScreenPoint {
	const by = clamp((share - 0.85) / 0.15, 0, 1) ** 2;
	return { x: star.x + (middle.x - star.x) * by, y: star.y + (middle.y - star.y) * by };
}

const around = (au: number, days: number, degrees: number) => ({
	parent_id: 0, kind: "planet" as const, semi_major_axis_au: au, orbital_period_days: days, eccentricity: 0, mean_anomaly_deg: degrees, mean_anomaly_at: "1970-01-01T00:00:00Z",
});
/** A star with a belt, a giant with a ring, a world with a sea and one of rock: something for each program to draw. */
export const sample: OrreryRecord = {
	address: "0", name: "", bodies: [
		{ body_id: 0, kind: "star", class: "G", radius_km: 700_000, rings: [{ ordinal: 101, inner_radius_km: 1.2e8, outer_radius_km: 1.6e8 }] },
		{ body_id: 1, class: "gas_giant_class_1", radius_km: 70_000, ...around(3, 1_898, 0), rings: [{ ordinal: 1, class: "icy", inner_radius_km: 90_000, outer_radius_km: 130_000 }] },
		{ body_id: 2, class: "earth_like", radius_km: 6_000, ...around(2, 1_033, 120) },
		{ body_id: 3, class: "rocky", radius_km: 6_000, ...around(1.5, 671, 240) },
	],
};

export class Engine {
	private renderer: Renderer | undefined;
	private readonly ink: CanvasRenderingContext2D | null;
	private scene: Scene | undefined;
	private camera: OrreryCamera = { focus: 0, offset: none, distance: 1, yaw: 0, pitch: 35 };
	private view: Lens | undefined;
	private viewport: Viewport = { width: 1, height: 1 };
	private sized = false;
	private ratio = 1;
	private insets: Insets = { left: 0, top: 0, right: 0, bottom: 0 };
	/** The middle of the view follows the panels a little later. */
	private middle: ScreenPoint | undefined;
	private options = usualOptions;
	private selected = -1;
	private hovered = -1;
	private approach: Approach = { share: 0 };
	/** Whether somebody has said how far along the way it is. Nothing shows before that. */
	private placed = false;
	private shown = false;
	private flight: { path: Flight; start: number } | undefined;
	private shares = sharesOf(usualOptions.scale);
	private morph = { from: this.shares, to: this.shares, start: 0 };
	/** What the first view of the system is. */
	private start: Frame = { focus: 0, limit: Infinity };
	private appeared = 0;
	/** From 0 for the flat map to 1 for the orrery. */
	private open = { now: 1, to: 1 };
	/** Whether there is more than a name. */
	private known = false;
	/** From 0 to 1 while the star appears over that of the galaxy map, if that is on its way already. */
	private lit = 0;
	/** The direction at the system's end of the way from or to the galaxy map. */
	private slope = { yaw: 0, pitch: 30 };
	/** Where the only star that was known had been drawn, before the system arrived. */
	private arrival: { spots: Spots; start: number } | undefined;
	private map: { chart: Chart; view: MapView } | undefined;
	private spots: Spots | undefined;
	private clock: Clock = { time: held()?.time ?? Date.now(), rate: 1, playing: !held() };
	private frame = 0;
	private timer = 0;
	private last = 0;
	private readonly sharpness = new Sharpness();
	/** All that moves the picture, when that last changed, and whether it did so more than once in a row. */
	private motion = { pose: [] as readonly number[], at: -Infinity, goes: false };
	/** Whether it knows how often the screen shows a picture since something last moved. */
	private watched = false;
	private started = false;
	private reported = 0;
	private labels: Label[] = [];
	private readonly slots = new Map<number, number>();
	/** How much of what is below the names shows, which waits for the system to settle. */
	private notes = 0;
	private traces: Traces | undefined;
	private readonly fades = new Map<number, number>();
	private readonly widths = new Map<string, number>();
	private readonly pointers = new Map<number, ScreenPoint>();
	private gesture: { start: ScreenPoint; moved: boolean; pan: boolean } | undefined;
	private clicked = { index: -1, at: 0 };
	private disposed = false;
	/** Where the camera was in the system when it began to leave. */
	private leaving: { distance: number; offset: Triple } | undefined;
	private warmed: Scene | undefined;
	private colors = { accent: "#ff9a3c", text: "#f4ece4", muted: "#b3a498", ground: "#0b0908" };
	private font = "system-ui, sans-serif";

	constructor(private readonly canvas: HTMLCanvasElement, private readonly overlay: HTMLCanvasElement, private readonly events: Events) {
		this.ink = overlay.getContext("2d");
		this.renderer = createRenderer(canvas);
		canvas.addEventListener("webglcontextlost", this.lost);
		canvas.addEventListener("webglcontextrestored", this.restored);
	}

	/**
	 * Draws one of everything where nobody sees it. A browser completes its programs only
	 * when it draws with them, and a way that goes on meanwhile would skip a part of itself.
	 */
	async prepare() {
		const { renderer } = this;
		if (!renderer) return;
		const until = performance.now() + longestPreparation;
		const right = await renderer.compiled(until);
		// It can be gone by now.
		if (this.renderer !== renderer) return;
		if (!right) {
			renderer.dispose();
			this.renderer = undefined;
			return;
		}
		const scene = new Scene(readSystem(sample)), viewport = { width: 640, height: 400 };
		// At true scale the ring would be too small to draw.
		scene.rescale(sharesOf("larger"));
		scene.move(0);
		const { focus, limit } = scene.frame(this.home, viewport);
		const camera = { ...this.camera, focus, distance: scene.tight(this.camera, viewport, { focus, limit }) };
		// One program for bodies after the other, so that the page can show something between them.
		for (const only of [-1, ...bodyFragments.keys()]) {
			// On slow graphics the rest is prepared when it is first drawn.
			if (performance.now() > until) return;
			renderer.draw({
				scene, camera, view: scene.view(camera, viewport, { x: 320, y: 200 }), viewport, ratio: 1, time: 0, only,
				backdrop: 1, star: 1, grown: 1, detail: 1, grid: 1, measured: false, stalks: true, plane: 0, selected: -1, hovered: -1, flat: { share: 0 },
			});
			await renderer.finish(until);
			if (this.renderer !== renderer) return;
		}
	}

	get working() {
		return this.renderer !== undefined;
	}

	dispose() {
		this.disposed = true;
		window.cancelAnimationFrame(this.frame);
		window.clearTimeout(this.timer);
		this.canvas.removeEventListener("webglcontextlost", this.lost);
		this.canvas.removeEventListener("webglcontextrestored", this.restored);
		this.renderer?.dispose();
		this.renderer = undefined;
	}

	private readonly lost = (event: Event) => {
		event.preventDefault();
		this.renderer = undefined;
		this.shown = false;
		this.events.lost();
	};
	private readonly restored = () => {
		this.renderer = createRenderer(this.canvas);
		this.warmed = undefined;
		if (this.renderer) this.events.restored();
		this.draw();
	};

	// What to show.

	/** `known` is false for a system of which only the star's name is there, and `more` says that its star shows already. */
	setSystem(model: SystemModel, known = true, more = false) {
		if (known && this.known && this.scene?.model.address === model.address) return this.renew(model);
		this.known = known;
		this.sharpness.startOver();
		const before = more && this.approach.share > 0 && this.view ? this.scene : undefined;
		this.scene = new Scene(model);
		const { main } = model;
		if (before && main >= 0 && !stillMotion()) {
			const { screen, pixels } = before.shown, { root } = before.model.orrery;
			const at = new Float64Array(this.scene.count * 3).fill(NaN);
			at.set([screen[root * 3]!, screen[root * 3 + 1]!, pixels[root]!], main * 3);
			this.arrival = { spots: { at, star: new Int32Array(this.scene.count).fill(-1), down: false }, start: performance.now() };
		} else this.arrival = undefined;
		this.shares = sharesOf(this.options.scale);
		this.morph = { from: this.shares, to: this.shares, start: 0 };
		this.scene.rescale(this.shares);
		this.scene.move(this.clock.time);
		this.start = this.scene.frame(this.home, this.free);
		this.selected = this.hovered = -1;
		this.flight = undefined;
		this.labels = [];
		this.slots.clear();
		this.fades.clear();
		this.widths.clear();
		this.appeared = stillMotion() ? appearMs : 0;
		this.camera = { ...this.camera, focus: this.start.focus, offset: none, distance: this.whole };
		this.draw();
	}

	/** Newer facts about the same system, which leave the view, the time and what is selected as they are. */
	private renew(model: SystemModel) {
		const { nodes } = this.scene!.model.orrery;
		const now = (index: number) => index < 0 ? -1 : model.orrery.indexOf.get(nodes[index]!.body.body_id) ?? -1;
		if (this.flight) this.camera = this.flight.path.at(this.flight.path.duration);
		const focus = now(this.camera.focus);
		this.selected = now(this.selected);
		this.hovered = now(this.hovered);
		this.flight = this.arrival = undefined;
		this.scene = new Scene(model);
		this.scene.rescale(this.shares);
		this.scene.move(this.clock.time);
		this.start = this.scene.frame(this.home, this.free);
		this.camera = focus < 0 ? { ...this.camera, focus: this.start.focus, offset: none, distance: this.whole } : { ...this.camera, focus };
		this.labels = [];
		this.slots.clear();
		this.fades.clear();
		this.draw();
	}

	setOptions(options: Options) {
		const before = this.options;
		this.options = options;
		if (options.scale !== before.scale) {
			this.morph = { from: this.shares, to: sharesOf(options.scale), start: performance.now() };
			// Only the compressed scale has anything in another place.
			if (this.scene && (options.scale === "compressed" || before.scale === "compressed")) {
				// Look at the same thing in the other scale.
				const { focus, distance } = this.camera;
				const before = focus === this.start.focus || focus === this.home;
				const { extent } = this.scene.layout;
				this.scene.rescale(this.morph.to);
				this.scene.move(this.clock.time);
				this.start = this.scene.frame(this.home, this.free);
				const to = before ? { focus: this.start.focus, distance: this.whole } : { focus, distance: distance * this.scene.layout.extent[focus]! / Math.max(1e-30, extent[focus]!) };
				this.scene.rescale(this.shares);
				this.scene.move(this.clock.time);
				this.fly({ ...this.camera, ...to, offset: none }, morphMs, true);
			}
		}
		this.draw();
	}

	setStyle(colors: Engine["colors"], font: string) {
		[this.colors, this.font] = [colors, font];
		this.widths.clear();
		this.draw();
	}

	resize(viewport: Viewport, ratio: number) {
		this.ratio = ratio;
		this.sized = true;
		this.refit(() => { this.viewport = viewport; });
	}

	/** Changes the room for the view, which goes on showing the whole system or both orbits of a pair if it did. */
	private refit(change: () => void) {
		const { fitted, paired } = this;
		change();
		if (this.scene) this.start = this.scene.frame(this.home, this.free);
		if (fitted) this.camera = { ...this.camera, focus: this.start.focus, offset: none, distance: this.whole };
		else if (paired) this.visit(this.selected);
		this.draw();
	}

	/** Whether the view shows the selected pair, or is on its way there, and nobody has changed it. */
	private get paired() {
		const { scene, selected, flight, approach } = this;
		const both = selected >= 0 && approach.share === 1 ? scene?.pairFrame(selected) : undefined;
		if (!both) return false;
		const { focus, offset, distance } = flight ? flight.path.at(flight.path.duration) : this.camera;
		return focus === selected && offset.every(value => value === 0) && Math.abs(distance / this.framed(both) - 1) < 0.02;
	}

	/** Whether this is the first view of the system, and nobody has changed it. */
	private get fitted() {
		return !!this.scene && !this.flight && this.camera.focus === this.start.focus
			&& this.camera.offset.every(value => value === 0) && Math.abs(this.camera.distance / this.whole - 1) < 0.02;
	}

	/** Moves what is in the middle out from under the panels. */
	setInsets(insets: Insets) {
		const { left, top, right, bottom } = this.insets;
		if (left === insets.left && top === insets.top && right === insets.right && bottom === insets.bottom) return;
		this.refit(() => { this.insets = insets; });
	}

	/** Moves the bodies to their places on the flat map, or back onto their orbits. */
	setOpen(open: boolean) {
		this.open.to = open ? 1 : 0;
		// Nothing moves that nobody has seen yet.
		if (stillMotion() || !this.view) this.open.now = this.open.to;
		this.draw();
	}

	/** Where the flat map is, for the pictures of the bodies on it. `now` is for a picture that belongs to this frame. */
	setMap(chart: Chart, view: MapView, now?: number) {
		this.map = { chart, view };
		if (now === undefined || !this.scene) return this.draw();
		window.cancelAnimationFrame(this.frame);
		this.frame = 0;
		this.paint(now);
	}

	private spotsOf(scene: Scene): Spots | undefined {
		if (!this.map) return undefined;
		const { chart: { bodies, down }, view: { x, y, zoom: by } } = this.map;
		if (this.spots?.star.length !== scene.count) this.spots = undefined;
		const { at, star } = this.spots ?? { at: new Float64Array(scene.count * 3), star: new Int32Array(scene.count) };
		at.fill(NaN);
		for (const body of bodies.values()) {
			at.set([body.x * by + x, body.y * by + y, body.r * by], body.index * 3);
			star[body.index] = body.star;
		}
		return this.spots = { at, star, down };
	}

	setApproach(approach: Approach, direction?: { yaw: number; pitch: number }) {
		const { scene } = this;
		if (approach.share === 0) this.leaving = undefined;
		else if (scene && approach.share < 1 && this.approach.share === 1) {
			// Leave from wherever the camera is.
			const { focus, distance, offset } = this.camera;
			this.leaving = { distance, offset: refocus({ ...this.camera, offset }, this.start.focus, scene.placeOf(focus) ?? none, scene.placeOf(this.start.focus) ?? none).offset };
		}
		if (direction && this.approach.share === 1 && approach.share < 1) this.slope = { yaw: this.camera.yaw, pitch: this.camera.pitch };
		else if (direction && this.approach.share === 0) this.slope = { yaw: direction.yaw, pitch: this.slant };
		const arrived = scene && approach.share === 1 && this.approach.share < 1, returned = !!this.leaving;
		if (arrived) {
			this.camera = { ...this.camera, focus: this.start.focus, offset: this.leaving?.offset ?? none, distance: this.leaving?.distance ?? this.whole };
			this.leaving = undefined;
		}
		this.approach = approach;
		this.placed = true;
		if (direction) {
			// The galaxy map can be seen from straight above, but a system is best seen at a slant.
			const by = mixAt(approach.share).turn;
			const yaw = ((this.slope.yaw - direction.yaw) % 360 + 540) % 360 - 180;
			this.camera = { ...this.camera, yaw: normalizeYaw(direction.yaw + yaw * by), pitch: direction.pitch + (this.slope.pitch - direction.pitch) * by };
		}
		if (approach.share < 1) {
			this.flight = undefined;
			this.camera = { ...this.camera, focus: this.start.focus, offset: none };
		}
		// A link can lead to a body, which was selected before there was a view to fly from.
		if (arrived && this.selected >= 0 && !returned) this.visit(this.selected);
		// The galaxy map draws right now, too. A picture later in the frame would show a frame apart from it.
		if (approach.share > 0 && approach.share < 1) this.paint(performance.now());
		else this.draw();
	}

	/** The tilt at which orbits fill the view: the wider it is, the flatter. */
	private get slant() {
		const { width, height } = this.free;
		return clamp(Math.asin(Math.min(1, height / width * 1.05)) * 180 / Math.PI, 20, 48);
	}

	/** Turns the view, which still shows the whole system if it did. */
	look(yaw: number) {
		const { fitted } = this;
		this.camera = { ...this.camera, yaw, pitch: this.slant };
		if (fitted) this.camera = { ...this.camera, distance: this.whole };
		this.draw();
	}

	/** The direction in which the galaxy map goes on. */
	get direction() {
		return { yaw: this.camera.yaw, pitch: clampPitch(this.camera.pitch) };
	}

	get playing() {
		return this.clock.playing;
	}

	setClock(change: Partial<Clock>) {
		this.clock = { ...this.clock, ...change };
		this.last = 0;
		this.reported = 0;
		this.draw();
	}

	/** Selects a body, and flies to it unless it already is in the middle. */
	select(index: number, travel = true) {
		const again = index === this.selected;
		this.selected = index;
		if (travel) this.visit(index, again);
		this.draw();
	}

	/** Flies to a body and what orbits it, or to the body alone. */
	visit(index: number, near = false) {
		const { scene } = this;
		if (!scene) return;
		if (index < 0) return this.fly({ ...this.camera, focus: this.home, offset: none, distance: this.everything }, undefined, true);
		const anchor = scene.anchorOf(index);
		const both = anchor === index ? scene.pairFrame(index) : undefined;
		if (both) return this.fly({ ...this.camera, focus: index, offset: none, distance: this.framed(both) }, undefined, true);
		// Nobody knows where it is: show all of its orbit.
		const node = scene.model.orrery.nodes[index]!;
		const distance = anchor === index ? scene.fit(index, this.free, near)
			: scene.fit(anchor, this.free) * Math.max(0.2, node.semiMajorAxis * scene.layout.orbit[index]! * 1.4 / scene.reach(anchor) || 1);
		this.fly({ ...this.camera, focus: anchor, offset: none, distance });
	}

	private get home() {
		return Math.max(0, this.scene?.model.orrery.root ?? 0);
	}

	/** The part of the canvas that no panel covers. */
	private get free(): Viewport {
		const { left, right, top, bottom } = this.insets;
		return { width: Math.max(80, this.viewport.width - left - right), height: Math.max(80, this.viewport.height - top - bottom) };
	}

	/** Where a view of the whole system has its middle, or undefined as long as nobody said how much room there is. */
	get rest(): ScreenPoint | undefined {
		return this.sized ? this.center : undefined;
	}
	private get center(): ScreenPoint {
		const { left, top } = this.insets;
		const free = this.free;
		return { x: left + free.width / 2, y: top + free.height / 2 };
	}

	/** The distance of a frame from the current direction. */
	private framed(frame: Frame) {
		// The focal length belongs to the whole canvas, so a covered part of it needs a larger distance.
		return this.scene ? this.scene.tight(this.camera, this.free, frame) * this.viewport.height / this.free.height : 1;
	}
	/** The distance of the first view of the system, and of a view of all of it. */
	private get whole() {
		return this.known ? this.framed(this.start) : usualEnd;
	}
	private get everything() {
		return this.framed({ focus: this.home, limit: Infinity });
	}
	/** About how far a view of everything is, but the same from all directions, so that nothing depends on turning. */
	private get around() {
		return this.scene ? this.scene.fit(this.home, this.free) * this.viewport.height / this.free.height : 1;
	}

	/** How far away the system is at its end of the way from the galaxy map, or undefined while nobody knows what is in it. */
	get end() {
		return this.known ? this.leaving?.distance ?? this.whole : undefined;
	}

	/** Farther than this, the system is left. The same from all directions, so that turning never leaves it. */
	private get farthest() {
		return this.scene ? Math.max(this.everything, this.around) * leaveFactor : 1;
	}

	/** `exact` says that the distance allows for the panels already. */
	private fly(to: OrreryCamera, duration?: number, exact = false) {
		const { scene } = this;
		if (!scene) return;
		const from = refocus(this.camera, to.focus, scene.placeOf(this.camera.focus) ?? none, scene.placeOf(to.focus) ?? none);
		to = { ...to, distance: Math.max(to.distance * (exact ? 1 : this.viewport.height / this.free.height), scene.nearest(to.focus)) };
		if (stillMotion()) this.camera = to;
		else {
			const path = flight(from, to);
			this.flight = { path: duration ? { duration, at: elapsed => path.at(elapsed / duration * path.duration) } : path, start: performance.now() };
			this.camera = from;
		}
		this.draw();
	}

	// Pointers and keys. `at` is in CSS pixels of the canvas.

	stop() {
		this.flight = undefined;
	}

	/** Zooms by a factor of `exp(amount)`. */
	zoomBy(amount: number, pixel?: ScreenPoint) {
		const { scene, view } = this;
		if (this.approach.share < 1 || !scene || !view) return this.events.leave(amount);
		this.stop();
		const { farthest } = this;
		let under: Triple = none;
		if (amount > 0) {
			const near = pixel ? this.at(pixel, 44) : -1;
			if (near >= 0 && scene.placeOf(near)) {
				this.focusOn(near);
				const at = near * 3;
				under = [scene.shown.place[at]!, scene.shown.place[at + 1]!, scene.shown.place[at + 2]!];
			} else if (pixel) under = pointAt(view, pixel);
		} else {
			if (this.camera.focus === this.home && this.camera.distance >= farthest * 0.999) return this.events.leave(amount);
			// Out of sight of the moons, the view belongs to what the planet orbits.
			while (this.camera.focus !== this.home && this.camera.distance > scene.fit(this.camera.focus, this.viewport) * 1.6) this.focusOn(scene.parentView(this.camera.focus));
		}
		const nearest = this.camera.focus === this.home && under !== none ? Math.min(scene.nearest(this.home), scene.extent * 1e-4) : scene.nearest(this.camera.focus);
		this.camera = zoom(this.camera, Math.exp(amount), { nearest, farthest }, under);
		this.draw();
	}

	private focusOn(index: number) {
		const { scene } = this;
		if (scene) this.camera = refocus(this.camera, index, scene.placeOf(this.camera.focus) ?? none, scene.placeOf(index) ?? none);
	}

	/** Sample the last drawn frame only while the map sound is on. */
	listeningFocus() {
		const { scene, view, camera } = this;
		if (!scene || !this.known || !this.shown || !view || this.approach.share !== 1) return;
		const { yaw, pitch } = camera;
		if (!this.open.to) {
			const entry = scene.model.entries[this.selected];
			if (entry && (entry.kind === "planet" || entry.kind === "star")) return { entry, amount: 1, yaw, pitch };
			return;
		}
		if (this.fitted || this.open.now < 1) return { amount: 0, yaw, pitch };
		const { width, height } = this.free;
		const extent = Math.min(width, height);
		const { screen, pixels, visible } = scene.shown;
		const ease = (x: number) => x <= 0 ? 0 : x >= 1 ? 1 : x * x * (3 - 2 * x);
		let best = -1, amount = 0;
		for (const i of scene.model.order) {
			if (visible[i] < .9 || !(pixels[i] > 0)) continue;
			const kind = scene.model.entries[i].kind;
			if (kind !== "star" && kind !== "planet") continue;
			const offset = Math.hypot(screen[3 * i] - view.cx, screen[3 * i + 1] - view.cy) / extent;
			const framed = 1 - ease((offset - .13) / .43);
			if (framed <= amount) continue;
			// A ringed planet can fill the view while its disk is still small.
			const near = camera.focus === i ? scene.fit(i, this.free, true) * this.viewport.height / height : 0;
			const close = near > 0 ? ease(1 - Math.log2(camera.distance / near) / 4) : 0;
			const strength = framed * Math.max(close, ease((pixels[i] / extent - .026) / .125));
			if (strength > amount) {
				amount = strength;
				best = i;
			}
		}
		return { entry: scene.model.entries[best], amount, yaw, pitch };
	}

	/** The barycenters that have a mark on the screen, and how much of it. */
	private marks(scene: Scene, view: Lens) {
		return scene.model.entries.flatMap(({ index, pair }) => {
			const shows = pair ? scene.markShows(index, view) : 0;
			return shows > 0.02 ? [{ index, shows, x: scene.shown.screen[index * 3]!, y: scene.shown.screen[index * 3 + 1]! }] : [];
		});
	}

	/** The body or pair of stars at a pixel, or -1. */
	private at(pixel: ScreenPoint, slack: number) {
		const { scene } = this;
		if (!scene) return -1;
		const { screen, pixels, visible } = scene.shown;
		const targets: Target[] = [];
		for (const index of scene.model.order) {
			if (pixels[index]! > 0 && visible[index]! > 0.4) targets.push({ id: index, x: screen[index * 3]!, y: screen[index * 3 + 1]!, radius: pixels[index]!, depth: screen[index * 3 + 2]! });
		}
		if (this.view) for (const { index, shows, x, y } of this.marks(scene, this.view)) {
			if (shows > 0.4) targets.push({ id: index, x, y, radius: markPixels, depth: screen[index * 3 + 2]! });
		}
		const found = pick(targets, this.labels, pixel, slack);
		return found < 0 ? found : scene.meant(found);
	}

	pointerDown(id: number, pixel: ScreenPoint, shifted: boolean) {
		this.pointers.set(id, pixel);
		this.stop();
		if (this.pointers.size === 1) this.gesture = { start: pixel, moved: false, pan: shifted };
		else if (this.gesture) this.gesture.moved = true;
	}

	pointerMove(id: number, pixel: ScreenPoint, mouse: boolean) {
		const before = this.pointers.get(id);
		if (!before) {
			if (mouse) this.hover(this.at(pixel, 10));
			return;
		}
		const { gesture, view } = this;
		if (!gesture || !view) return;
		if (!gesture.moved && Math.hypot(pixel.x - gesture.start.x, pixel.y - gesture.start.y) <= clickReach) return;
		gesture.moved = true;
		if (this.pointers.size === 1) {
			this.pointers.set(id, pixel);
			const [dx, dy] = [pixel.x - before.x, pixel.y - before.y];
			this.camera = gesture.pan ? pan(this.camera, view, dx, dy) : turn(this.camera, -dx * 0.25, dy * 0.25);
			return this.draw();
		}
	}

	/** An embedded drag may become a browser scroll after the first few pixels. */
	rememberPan() {
		const { offset } = this.camera;
		return () => {
			this.camera = { ...this.camera, offset };
			this.draw();
		};
	}

	touch(motion: TouchMotion) {
		if (this.view && this.approach.share === 1) {
			this.camera = moveByTouch(this.camera, this.view, motion);
			this.draw();
		}
		if (motion.factor !== 1) this.zoomBy(Math.log(motion.factor), motion.to);
	}

	pointerUp(id: number, pixel: ScreenPoint, click: boolean) {
		const known = this.pointers.delete(id);
		const { gesture } = this;
		if (!known || !gesture || this.pointers.size) return;
		this.gesture = undefined;
		if (!gesture.moved && click) this.tap(pixel);
	}

	/** Selects what is there. A finger is less exact than a mouse. */
	tap(pixel: ScreenPoint, finger = false) {
		const index = this.at(pixel, finger ? fingerReach : 14);
		const twice = this.clicked.index === index && performance.now() - this.clicked.at < doubleClickMs;
		this.clicked = { index, at: performance.now() };
		if (index >= 0) this.events.select(index);
		else if (twice) this.visit(-1);
	}

	hover(index: number) {
		if (index === this.hovered) return;
		this.hovered = index;
		this.events.hover(index);
		this.draw();
	}

	/** Whether the key means something here. */
	key(name: string): boolean {
		const { view } = this;
		if (!view) return false;
		const move = (camera: OrreryCamera) => {
			this.stop();
			this.camera = camera;
			this.draw();
			return true;
		};
		switch (name) {
			case "ArrowLeft": return move(pan(this.camera, view, panStep, 0));
			case "ArrowRight": return move(pan(this.camera, view, -panStep, 0));
			case "ArrowUp": return move(pan(this.camera, view, 0, panStep));
			case "ArrowDown": return move(pan(this.camera, view, 0, -panStep));
			case "+": case "=": this.zoomBy(keyZoom); return true;
			case "-": case "−": case "_": this.zoomBy(-keyZoom); return true;
			case "q": case "Q": return move(turn(this.camera, -yawStep, 0));
			case "e": case "E": return move(turn(this.camera, yawStep, 0));
			case "r": case "R": return move(turn(this.camera, 0, pitchStep));
			case "v": case "V": return move(turn(this.camera, 0, -pitchStep));
			case "0": this.visit(-1); return true;
			default: return false;
		}
	}

	// Drawing.

	draw() {
		if (this.disposed || this.frame) return;
		this.frame = window.requestAnimationFrame(now => {
			this.frame = 0;
			this.paint(now);
		});
	}

	private paint(now: number) {
		const { scene, renderer } = this;
		window.clearTimeout(this.timer);
		window.cancelAnimationFrame(this.frame);
		this.frame = 0;
		if (!renderer || this.disposed || !this.placed) return;
		// Loading takes a while, and nothing counts it.
		if (!this.started && !held()) this.clock.time = Date.now();
		this.started = true;
		const elapsed = this.last ? now - this.last : 0;
		this.last = now;
		let moving = false;
		const { clock } = this;
		if (clock.playing) {
			clock.time = clock.rate === 1 ? clock.time + elapsed : clock.time + Math.min(elapsed, 100) * clock.rate;
			moving = clock.rate > 1;
			if (Math.abs(clock.time) > lastTime) [clock.time, clock.playing] = [Math.sign(clock.time) * lastTime, false];
		}
		if (!scene) return;
		if (this.approach.share <= 0) {
			this.lit = 1;
			return this.warm(scene, renderer);
		}
		if (this.lit < 1) {
			this.lit = this.approach.share === 1 || stillMotion() ? 1 : Math.min(1, this.lit + clamp(elapsed, 8, 17) / litMs);
			moving = true;
		}
		if (this.shares !== this.morph.to) {
			const share = stillMotion() ? 1 : clamp((performance.now() - this.morph.start) / morphMs, 0, 1);
			const eased = share * share * (3 - 2 * share);
			const { from, to } = this.morph;
			const part = (key: keyof typeof from) => from[key] + (to[key] - from[key]) * eased;
			this.shares = share >= 1 ? to : { larger: part("larger"), compressed: part("compressed") };
			scene.rescale(this.shares);
			moving = true;
		}
		scene.setPace(clock.playing ? clock.rate : 0, stillMotion());
		scene.move(clock.time);
		if (this.flight) {
			const since = performance.now() - this.flight.start;
			this.camera = this.flight.path.at(since);
			if (since >= this.flight.path.duration) this.flight = undefined;
			moving = true;
		}
		if (this.open.now !== this.open.to) {
			this.open.now = clamp(this.open.now + Math.sign(this.open.to - this.open.now) * clamp(elapsed, 8, 50) / flattenMs, 0, 1);
			moving = true;
		}
		if (this.appeared < appearMs) {
			this.appeared += Math.max(8, Math.min(elapsed, 50));
			moving = true;
		}
		const { share, star } = this.approach;
		const { whole } = this;
		const mix = mixAt(share);
		let { camera } = this;
		if (share < 1) {
			const end = this.leaving?.distance ?? whole;
			camera = cameraOnWay(scene, camera, share, this.approach.distance?.(end) ?? end, this.leaving?.offset);
		}
		const center = this.center;
		const settling = share < 1 || stillMotion() ? 1 : 1 - Math.exp(-Math.min(elapsed, 50) / 110);
		let middle = this.middle ?? center;
		middle = { x: middle.x + (center.x - middle.x) * settling, y: middle.y + (center.y - middle.y) * settling };
		if (Math.hypot(center.x - middle.x, center.y - middle.y) < 0.3) middle = center;
		else moving = true;
		this.middle = middle;
		if (share < 1 && star) {
			middle = middleOnWay(share, star, middle);
		}
		// On the way the star has the size that it ends up with, rather than one that shrinks again to make room for its planets.
		const focal = this.viewport.height / 2 / tanHalf;
		const most = !this.known ? unknownStar : share === 1 ? Infinity : scene.starPixels(focal / whole, this.viewport);
		let view = scene.view(camera, this.viewport, middle, mix.grown, most, this.known ? this.around * grownBy : usualEnd);
		// On the way to the galaxy the bodies leave the map for their orbits.
		const spots = this.open.now < 1 ? this.spotsOf(scene) : undefined;
		const eased = this.open.now * this.open.now * (3 - 2 * this.open.now);
		const flat = spots ? (1 - eased) * clamp((share - 0.45) / 0.55, 0, 1) ** 2 : 0;
		if (flat > 0) view = scene.flatten(view, spots!, flat);
		let arrived = 1;
		if (this.arrival) {
			arrived = clamp((performance.now() - this.arrival.start) / arriveMs, 0, 1);
			if (arrived < 1) {
				view = scene.flatten(view, this.arrival.spots, 1 - arrived * arrived * (3 - 2 * arrived), 1);
				moving = true;
			} else this.arrival = undefined;
		}
		this.view = view;
		const appear = Math.min(1, this.appeared / appearMs);
		const detail = mix.detail * appear * arrived;
		const host = hostOf(scene.model, camera.focus);
		const ground = scene.placeOf(host) ?? none;
		const { yaw, pitch, distance } = camera;
		const goes = this.moves(now, [yaw, pitch, distance, ...camera.offset, middle.x, middle.y, share, flat, arrived, this.shares.larger, this.shares.compressed, clock.playing && clock.rate > 1 ? clock.time : 0]);
		const sharp = goes ? this.sharpness.share : 1;
		const drawn = renderer.draw({
			scene, camera, view, viewport: this.viewport, ratio: this.ratio, sharp, time: clock.time,
			backdrop: mix.backdrop * (1 - flat), star: mix.star * this.lit, grown: mix.grown, detail, flat: { share: flat, spots },
			// Beside a body, the grid would be in front of what somebody came for. It comes with the orbits, and not before.
			grid: this.options.grid && this.known ? 0.3 + 0.55 * clamp(1 + Math.log10(view.distance / whole) / 1.5, 0, 1) : 0, measured: this.shares.compressed < 0.02, stalks: this.options.stalks,
			plane: ground[2] - scene.middle(camera)[2], selected: this.selected, hovered: this.hovered,
		});
		if (!drawn) {
			this.renderer = undefined;
			this.shown = false;
			this.events.lost();
			return;
		}
		if (!this.shown) {
			this.shown = true;
			this.events.drawn();
		}
		if (this.write(scene, view, detail * Math.max(0, 1 - 4 * flat), elapsed, share === 1 && arrived === 1)) moving = true;
		if (share < 1 || now - this.reported > reportMs || !moving) {
			this.reported = now;
			this.events.report(this.reportOf(scene, camera, view));
		}
		if (goes) {
			void renderer.timed().then(ms => { if (ms !== undefined) this.sharpness.note(ms, elapsed, sharp); });
			// In full again as soon as it rests.
			this.timer = window.setTimeout(() => this.draw(), stillMs);
			this.watched = false;
		}
		// On the way, every step of it draws.
		if (share > 0 && share < 1) return;
		if (!moving && !goes && !this.watched) this.watch();
		if (moving) this.draw();
		else if (!goes && clock.playing && flat < 1) this.timer = window.setTimeout(() => this.draw(), idleMs);
	}

	/** Whether the picture has been changing for more than a moment. */
	private moves(now: number, pose: readonly number[]) {
		const { motion } = this, moved = pose.some((value, index) => value !== motion.pose[index]);
		const goes = !held() && (motion.goes || moved) && now - motion.at < (motion.goes && moved ? lateMs : stillMs);
		this.motion = { pose, at: moved ? now : motion.at, goes };
		return goes;
	}

	/** Finds out how often the screen shows a new picture, as long as nothing is drawn. It can change, for example to save power. */
	private watch() {
		const { last: drawn } = this;
		const gaps: number[] = [];
		let before = 0;
		const look = (now: number) => {
			if (this.disposed || this.last !== drawn) return;
			if (before) gaps.push(now - before);
			before = now;
			if (gaps.length < screenGaps) return void window.requestAnimationFrame(look);
			this.watched = true;
			this.sharpness.screen(gaps);
		};
		window.requestAnimationFrame(look);
	}

	private reportOf(scene: Scene, { focus, distance, pitch }: OrreryCamera, view: Lens): Report {
		const { left, top, right, bottom } = this.insets;
		const wide = this.approach.share === 1 && !this.flight && (focus === this.start.focus || focus === this.home) && distance > this.whole * 0.7;
		return {
			limits: {
				"+": distance <= scene.nearest(focus), "-": focus === this.home && distance >= this.farthest * 0.999,
				r: Math.abs(pitch) >= 89.9, v: Math.abs(pitch) <= 0.1,
			},
			cell: gridCell(distance).ls * 10, clock: { ...this.clock },
			// Beside the flat map, which is not to scale, there is none, nor while that turns into the orrery.
			bar: this.shares.compressed < 0.001 && this.open.now === 1 ? barOf(view.focal / distance) : undefined,
			estimated: scene.model.order.some(index => placeAt(scene.model.orrery.nodes[index]!, this.clock.time) === "approximate" && scene.shown.visible[index]! > 0.9),
			real: scene.lifelike(this.viewport),
			left: { any: scene.leavesOut, selected: scene.away[this.selected] === 1 },
			outside: wide ? scene.outside({ left, top, right: this.viewport.width - right, bottom: this.viewport.height - bottom }) : 0,
		};
	}

	/** Gets the graphics card ready while nobody sees it, so that the way into the system doesn't start with a pause. */
	private warm(scene: Scene, renderer: Renderer) {
		if (this.warmed === scene) return;
		this.warmed = scene;
		scene.move(this.clock.time);
		const camera = { ...this.camera, focus: this.start.focus, offset: none, distance: this.whole };
		renderer.draw({
			scene, camera, view: scene.view(camera, this.viewport, this.center), viewport: this.viewport, ratio: this.ratio, time: this.clock.time,
			backdrop: 1, star: 1, grown: 1, detail: 1, grid: 1, measured: false, stalks: true, plane: 0, selected: -1, hovered: -1, flat: { share: 0 },
		});
	}

	/** Where names must not be: on bodies, nor on the brightest light around a star. */
	private drawnBodies(scene: Scene, marks: readonly { index: number; x: number; y: number }[]) {
		const { screen, pixels, visible } = scene.shown;
		const bodies = scene.model.order.filter(index => pixels[index]! > 0 && visible[index]! > 0.05).map(index => ({
			id: index, x: screen[index * 3]!, y: screen[index * 3 + 1]!, radius: scene.model.entries[index]!.kind === "star" ? pixels[index]! * 1.7 + 4 : pixels[index]!,
		}));
		return [...bodies, ...marks.map(({ index, x, y }) => ({ id: index, x, y, radius: markPixels }))];
	}

	/** Writes names next to their bodies. True while some of them fade. */
	private write(scene: Scene, view: Lens, detail: number, elapsed: number, settled: boolean): boolean {
		const { ink, overlay, viewport, colors, options } = this;
		if (!ink) return false;
		const [width, height] = [Math.round(viewport.width * this.ratio), Math.round(viewport.height * this.ratio)];
		if (overlay.width !== width || overlay.height !== height) [overlay.width, overlay.height] = [width, height];
		ink.setTransform(this.ratio, 0, 0, this.ratio, 0, 0);
		ink.clearRect(0, 0, viewport.width, viewport.height);
		if (detail <= 0.01) {
			this.labels = [];
			return false;
		}
		const { entries, order, orrery: { nodes } } = scene.model;
		const { screen, pixels, visible } = scene.shown;
		const fonts = { name: `600 12px ${this.font}`, note: `11px ${this.font}` };
		const measure = (text: string, font: keyof typeof fonts) => {
			const key = `${font}${text}`;
			let known = this.widths.get(key);
			if (known === undefined) {
				ink.font = fonts[font];
				this.widths.set(key, known = ink.measureText(text).width);
			}
			return known;
		};
		const texts = new Map<number, { name: string; notes: string[] }>();
		const requests: LabelRequest[] = [];
		for (const index of order) {
			// Two stars that are too close to tell apart have the name of both.
			const as = index === this.selected ? index : scene.meant(index);
			const chosen = [index, as].some(one => one === this.selected || one === this.hovered);
			if (!entries[as]!.name || !(pixels[index]! > 0) || visible[index]! < 0.9 || !options.names && !chosen) continue;
			const { body, kind, moon, stations } = entries[index]!, { name } = entries[as]!;
			const notes: string[] = [];
			if (body.arrival_ls != null && body.arrival_ls > 0 && (!moon || chosen || pixels[index]! > 9)) notes.push(lightSeconds(body.arrival_ls));
			const hidden = hiddenAt(scene.model, visible, index);
			for (const [one, count] of [["star", hidden.filter(at => entries[at]!.kind === "star" && !(as !== index && inPair(scene.model, as, at))).length], ["planet", hidden.filter(at => entries[at]!.kind !== "star" && !entries[at]!.moon).length], ["moon", hidden.filter(at => entries[at]!.moon).length]] as const) {
				if (count) notes.push(`+${count} ${one}${count === 1 ? "" : "s"}`);
			}
			if (stations.length && pixels[index]! <= 26 && !chosen) notes.push(portCount(stations));
			const lines = notes.length ? [notes.join("  ")] : [];
			if (pixels[index]! > 26 || chosen) lines.push(...stations.slice(0, 4).map(station => `${isOnGround(station) ? "▲" : station.guess ? "◇" : "◆"} ${stationName(station)}`), ...(stations.length > 4 ? [`and ${stations.length - 4} more`] : []));
			const shown = placeAt(nodes[index]!, this.clock.time) === "approximate" ? `${name} ≈` : name;
			texts.set(index, { name: shown, notes: lines });
			requests.push({
				id: index, x: screen[index * 3]!, y: screen[index * 3 + 1]!, radius: pixels[index]! * (kind === "star" ? 1.4 : scene.drawnReach(index) / scene.shown.size[index]!),
				width: Math.max(measure(shown, "name"), ...lines.map(line => measure(line, "note"))) + 4, height: 17,
				below: lines.length * 14, together: hidden.length > 0 && (kind === "star" || index === this.selected), nameWidth: measure(shown, "name") + 4,
				weight: (kind === "star" ? 200 : moon ? 0 : 100) + Math.min(90, pixels[index]!) + (index === this.hovered ? 500 : 0), always: index === this.selected,
			});
		}
		const marks = this.marks(scene, view);
		for (const { index, shows, x, y } of marks) {
			const chosen = index === this.selected || index === this.hovered, { name } = entries[index]!;
			if (shows < 0.9 || !options.names && !chosen) continue;
			texts.set(index, { name, notes: ["barycenter"] });
			requests.push({
				id: index, x, y, radius: markPixels, width: Math.max(measure(name, "name"), measure("barycenter", "note")) + 4, height: 17,
				// Without the word, the name could be that of one more star.
				below: 14, together: true, weight: 250 + (index === this.hovered ? 500 : 0), always: index === this.selected,
			});
		}
		const { left, top, right, bottom } = this.insets;
		const bounds = { left: left + 6, top: top + 6, right: viewport.width - right - 6, bottom: viewport.height - bottom - 6 };
		if (this.traces?.width !== viewport.width || this.traces.height !== viewport.height) this.traces = new Traces(viewport.width, viewport.height);
		this.traces.clear();
		scene.trace(view, (x0, y0, x1, y1) => this.traces!.add(x0, y0, x1, y1));
		this.labels = placeLabels(requests, bounds, { previous: this.slots, traces: this.traces, bodies: this.drawnBodies(scene, marks), most: settled ? undefined : earlyLabels });
		this.slots.clear();
		let fading = false;
		const now = new Set<number>();
		const notes = this.notes;
		this.notes = !settled ? 0 : stillMotion() ? 1 : Math.min(1, notes + Math.max(elapsed, 8) / 1000 * labelFade / 2);
		if (this.notes < 1 && settled) fading = true;
		for (const { id, slot } of this.labels) {
			this.slots.set(id, slot);
			now.add(id);
		}
		for (const id of this.fades.keys()) if (!now.has(id)) this.fades.delete(id);
		ink.lineJoin = "round";
		ink.textBaseline = "alphabetic";
		for (const { id, line: [x0, y0, x1, y1, x2], box, full } of this.labels) {
			const before = this.fades.get(id) ?? 0;
			const fade = stillMotion() ? 1 : Math.min(1, before + Math.max(elapsed, 8) / 1000 * labelFade);
			this.fades.set(id, fade);
			if (fade < 1) fading = true;
			const chosen = [id, scene.meant(id)].some(one => one === this.selected || one === this.hovered);
			ink.globalAlpha = fade * detail * Math.min(1, visible[id]! * 1.4 - 0.4) * (entries[id]!.moon && !chosen ? 0.85 : 1);
			ink.beginPath();
			ink.moveTo(x0, y0);
			ink.lineTo(x1, y1);
			ink.lineTo(x2, y1);
			ink.strokeStyle = chosen ? colors.accent : colors.muted;
			const alpha = ink.globalAlpha;
			ink.globalAlpha = alpha * (chosen ? 1 : 0.5);
			ink.lineWidth = 1;
			ink.stroke();
			ink.globalAlpha = alpha;
			const text = texts.get(id)!;
			const write = (words: string, y: number, font: keyof typeof fonts, color: string) => {
				ink.font = fonts[font];
				ink.lineWidth = 3;
				ink.strokeStyle = colors.ground;
				const x = x2 >= x1 ? box.left + 3 : box.right - 3 - measure(words, font);
				ink.strokeText(words, x, y);
				ink.fillStyle = color;
				ink.fillText(words, x, y);
			};
			write(text.name, y1 - 5, "name", chosen ? colors.accent : colors.text);
			if (!full) continue;
			ink.globalAlpha = alpha * this.notes;
			text.notes.forEach((note, place) => write(note, y1 + 12 + place * 14, "note", colors.muted));
		}
		for (const { index, shows, x, y } of marks) {
			const chosen = index === this.selected || index === this.hovered;
			ink.globalAlpha = detail * shows;
			ink.strokeStyle = chosen ? colors.accent : colors.text;
			ink.lineWidth = 1.4;
			ink.beginPath();
			ink.moveTo(x - markPixels, y);
			ink.lineTo(x + markPixels, y);
			ink.moveTo(x, y - markPixels);
			ink.lineTo(x, y + markPixels);
			ink.stroke();
		}
		ink.globalAlpha = detail;
		for (const held of [this.hovered, this.selected]) {
			if (held < 0) continue;
			const mark = marks.find(({ index }) => index === held), index = mark ? held : scene.standIn(scene.away[held] ? scene.meant(held) : held);
			if (!mark && !(pixels[index]! > 0) || scene.away[index] && !scene.shown.visible[index]) continue;
			const [x, y] = [screen[index * 3]!, screen[index * 3 + 1]!];
			const radius = (mark ? markPixels : pixels[index]!) + 7;
			ink.strokeStyle = colors.accent;
			ink.lineWidth = held === this.selected ? 1.6 : 1;
			ink.beginPath();
			for (let quarter = 0; quarter < 4; quarter++) {
				const from = quarter * Math.PI / 2 + 0.35;
				ink.moveTo(x + radius * Math.cos(from), y + radius * Math.sin(from));
				ink.arc(x, y, radius, from, from + Math.PI / 2 - 0.7);
			}
			ink.stroke();
		}
		ink.globalAlpha = 1;
		return fading;
	}
}

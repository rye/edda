/**
 * Zooming from the galaxy map into a system and back. `handoff.ts` has the rules of
 * the way; this moves the galaxy camera and the orrery along it, together.
 *
 * The URL says where the user is: `view` is there only inside a system, so a link
 * opens there and Back leaves again.
 */
import { lazy, Suspense, useCallback, useEffect, useLayoutEffect, useRef, useState, type ComponentProps, type ReactNode, type RefObject } from "react";
import type { Camera, ScreenPoint, Vec3, Viewport } from "../explorer/camera";
import type { Toggle } from "../explorer/toolbar";
import { FeedHttpError } from "../feeds";
import type { Engine } from "./engine";
import {
	aimed, aimLy, along, approach, atClosest, auPerLy, besideStar, closerTo, depthOf, destination, distanceAt, inGalaxy, inSystem, mixAt, noAim, patience, starOnScreen, starPlace, target, usualEnd, waitShare, zoomed, type Handoff,
} from "./handoff";
import { held } from "./held";
import { loadEngine } from "./load";
import type { EngineState, OrreryLayer as Layer } from "./orrery-layer";
import { readPlace, stillMotion, type View } from "./settings";
import type { OrreryRecord } from "./system";

const loadLayer = () => import("./orrery-layer");
/** Like the drawing code, only for those who look at a system. */
const OrreryLayer = lazy(() => loadLayer().then(({ OrreryLayer }) => ({ default: OrreryLayer }), () => ({ default: NoLayer })));

function NoLayer({ root, onEngine, leave, phase }: ComponentProps<typeof Layer>) {
	useEffect(() => onEngine("no-script"), [onEngine]);
	return <div ref={root} className="orr" data-phase={phase} data-view="map" inert={phase === "galaxy"}>
		<div className="orr-ground" />
		<header className="orr-head">
			<button type="button" className="orr-back" onClick={leave}><span aria-hidden="true">‹</span> Galaxy</button>
			<div className="orr-title"><p className="orr-missing" role="alert">The system view couldn't be loaded. Reload the page to try again.</p></div>
		</header>
	</div>;
}

export type Change = { view?: View; body?: number };
type Props = {
	mapButtons: Toggle;
	/** The share on screen, which can trail the animation while the galaxy draws. */
	systemShare: RefObject<number>;
	engine: RefObject<Engine | undefined>;
	tuner?: ReactNode;
	audio: ComponentProps<typeof Layer>["audio"];
	/** Whether the server can say what is in a system. */
	available: boolean;
	address?: string;
	name?: string;
	/** Where the selected system is. */
	star?: Vec3;
	record: { data?: OrreryRecord; error: Error | null; refetch: () => unknown };
	/** `view` and `body` of the URL. */
	search: Record<string, unknown>;
	camera: Camera;
	cameraRef: RefObject<Camera>;
	viewport: Viewport;
	stage: RefObject<HTMLElement | null>;
	/** Moves the galaxy map at once, wherever to. */
	setCamera: (camera: Camera) => void;
	flyTo: (star: Vec3, ms?: number) => void;
	/** The camera of the URL, or the same one as `from` if the URL has the same or none. */
	linked: (from: Camera) => Camera;
	/** Moves the galaxy map to the selected system, as after any selection. */
	focusStar: () => void;
	/** The system at a pixel of the galaxy map, or near it. */
	starAt: (pixel: ScreenPoint) => { address: string; position: Vec3 } | undefined;
	/** Selects a system that somebody zooms in on, which asks for its record. */
	choose: (star: { address: string; position: Vec3 }) => void;
	/** Puts the way's end into the URL. `camera` is that of the galaxy map there. */
	commit: (change: Change, how: { camera?: Camera; replace?: boolean }) => void;
	/** Gives the galaxy map the keyboard again. */
	focusMap: () => void;
};

/** Within this distance the zoom may go on into the system, so get ready. */
const nearLy = 24;
const openWaitMs = 4_000;
/** How long the flight to a star takes while its record is still on its way, which mostly arrives in that time. */
const openFlightMs = 850;
/** In how many seconds the real distance of a system takes over from `usualEnd`. */
const endSettles = 0.12;
/** Zooming in within this many pixels of the selected star is meant for it. */
const nearStar = 110;

export function useOrrery(props: Props) {
	const { available, address, record, search, camera } = props;
	const { view: asked, body } = readPlace(search);
	const url = JSON.stringify(search);
	const view = available ? asked : undefined;
	const [phase, setPhase] = useState<"galaxy" | "between" | "system">(view && address ? "system" : "galaxy");
	/** The system that zooming selected. */
	const [aimedAt, setAimedAt] = useState<string>();
	const latest = useRef(props);
	latest.current = props;
	const root = useRef<HTMLDivElement>(null);
	const engine = props.engine;
	const [engineState, setEngineState] = useState<EngineState>("loading");
	const way = useRef({
		at: view && address ? inSystem : inGalaxy, base: camera, star: undefined as Vec3 | undefined, forced: undefined as 0 | 1 | undefined,
		input: 0, last: 0, frame: 0, end: 0, ended: 0, rest: undefined as ScreenPoint | undefined, view: "orrery" as View, opening: 0,
		/** The system at the end of the way, and the camera that the way gave to the galaxy map last. */
		address, map: camera,
		/** The end that the way itself is putting into the URL. */
		writes: undefined as 0 | 1 | undefined,
	});

	const data = record.data?.address === address ? record.data : undefined;
	// Without its record a system is a star, which is enough to go there.
	const ready = engineState !== "loading";
	const readyRef = useRef(ready);
	readyRef.current = ready;

	/** What the orrery shows as soon as the galaxy map draws the camera that belongs to it, so that the star is in one place on both. */
	const steps = useRef<{ map: Camera; present: () => void }[]>([]);
	useLayoutEffect(() => {
		const index = steps.current.findIndex(({ map }) => map === camera);
		// The next step can be there already, before the map draws this one.
		if (index >= 0) steps.current.splice(0, index + 1).at(-1)!.present();
	}, [camera]);

	/** Shows a part of the way: the galaxy camera, the orrery, and how much of its frame there is. */
	const show = useCallback((share: number) => {
		const { current } = way;
		const { viewport, stage, setCamera } = latest.current;
		const { star } = current;
		let at: ScreenPoint | undefined;
		const depth = star ? depthOf(current.base, star, viewport) : 1;
		// The size of a system and the room for it can become known on the way, which must not move the stars at once.
		const seconds = Math.min(0.1, (performance.now() - current.ended) / 1000);
		current.ended = performance.now();
		const stays = held() || share === 0 ? 0 : Math.exp(-seconds / endSettles);
		const late = Math.max(0, share - 0.6) / 0.4;
		const distance = (end: number) => {
			current.end = current.end ? end * (current.end / end) ** stays : end;
			return distanceAt(share, depth * auPerLy, end * (current.end / end) ** (1 - late));
		};
		const settle = ({ x, y }: ScreenPoint): ScreenPoint => {
			const before = current.rest ?? { x, y };
			current.rest = { x: x + (before.x - x) * stays, y: y + (before.y - y) * stays };
			return { x: x + (current.rest.x - x) * (1 - late), y: y + (current.rest.y - y) * (1 - late) };
		};
		let near = depth, map: Camera | undefined;
		const center = engine.current?.rest;
		if (star) {
			const [outer, inner] = [root.current?.getBoundingClientRect(), stage.current?.getBoundingClientRect()];
			const [left, top] = outer && inner ? [inner.left - outer.left, inner.top - outer.top] : [0, 0];
			const rest = settle(center ? { x: center.x - left, y: center.y - top } : { x: viewport.width / 2, y: viewport.height / 2 });
			if (share > 0 && share < 1) near = distance(engine.current?.end ?? usualEnd) / auPerLy;
			map = share <= 0 ? current.base : share >= 1 ? besideStar(current.base, star) : approach(current.base, star, share, near, viewport, rest);
			if (share < 1) {
				current.map = map;
				setCamera(map);
			}
			at = starPlace(map, viewport, star);
			if (at) at = { x: at.x + left, y: at.y + top };
		}
		const { mode, yaw, pitch } = current.base;
		const present = () => {
			latest.current.systemShare.current = share;
			engine.current?.setApproach({ share, distance: () => near * auPerLy, star: at }, share < 1 ? { yaw: mode === "2d" ? 0 : yaw, pitch: mode === "2d" ? 89.9 : pitch } : undefined);
			const { backdrop, detail, away } = mixAt(share);
			const { x, y } = (share < 1 ? at : center) ?? {};
			root.current?.style.setProperty("--orr-x", x === undefined ? "50%" : `${x.toFixed(1)}px`);
			root.current?.style.setProperty("--orr-y", y === undefined ? "50%" : `${y.toFixed(1)}px`);
			root.current?.parentElement?.style.setProperty("--orr-away", away.toFixed(3));
			root.current?.style.setProperty("--orr-detail", detail.toFixed(3));
			root.current?.style.setProperty("--orr-backdrop", backdrop.toFixed(4));
		};
		if (map && share > 0 && share < 1) steps.current.push({ map, present });
		else {
			steps.current = [];
			present();
		}
	}, []);

	const apply = useCallback((next: Handoff) => {
		const { current } = way;
		const before = current.at;
		current.at = next;
		const cut = stillMotion();
		if (!cut || next.share === 0 || next.share === 1) show(next.share);
		setPhase(next.share === 0 ? "galaxy" : next.share === 1 ? "system" : cut ? before.from === "galaxy" ? "galaxy" : "system" : "between");
		if (next.share === before.share) return;
		const { commit, search } = latest.current;
		if (next.share === 1 && current.star) {
			current.forced = undefined;
			const beside = besideStar(current.base, current.star);
			if (readPlace(search).view) latest.current.setCamera(latest.current.linked(beside));
			else {
				current.writes = 1;
				commit({ view: current.view }, { camera: beside });
			}
		} else if (next.share === 0) {
			current.forced = undefined;
			if (readPlace(search).view) {
				current.writes = 0;
				commit({}, { camera: current.base });
			}
		}
	}, [show]);

	// Marks of the keyboard, such as the frame here and the ring in the middle of the map, are only for somebody who uses it.
	// Browsers show them for any focus that a script gives. They are back with the next key.
	const keyed = useRef(false);
	useEffect(() => {
		const key = ({ key }: globalThis.KeyboardEvent) => {
			if (["Shift", "Control", "Alt", "Meta"].includes(key)) return;
			keyed.current = true;
			for (const place of [root, latest.current.stage]) place.current?.removeAttribute("data-quiet");
		};
		const other = () => { keyed.current = false; };
		const how = { capture: true, passive: true };
		window.addEventListener("keydown", key, how);
		for (const type of ["pointerdown", "wheel"]) window.addEventListener(type, other, how);
		return () => {
			window.removeEventListener("keydown", key, how);
			for (const type of ["pointerdown", "wheel"]) window.removeEventListener(type, other, how);
		};
	}, []);

	// The keyboard goes along, unless something outside of the map has it. What was pressed to go in can't have it any more.
	const settledIn = useRef(phase);
	useEffect(() => {
		if (phase === "between" || phase === settledIn.current) return;
		settledIn.current = phase;
		const { focusMap, stage } = latest.current, has = document.activeElement;
		if (has && has !== document.body && !stage.current?.contains(has) && !root.current?.contains(has)) return;
		(phase === "system" ? root : stage).current?.toggleAttribute("data-quiet", !keyed.current);
		if (phase === "system") root.current?.querySelector<HTMLElement>(root.current.querySelector(".orr-map") ? ".orr-map [data-index][tabindex='0']" : ".orr-ink")?.focus({ preventScroll: true });
		else focusMap();
	}, [phase]);

	const tick = useCallback((now: number) => {
		const { current } = way;
		current.frame = 0;
		const elapsed = Math.min(50, now - current.last);
		current.last = now;
		if (!held() && (current.forced !== undefined || performance.now() - current.input >= patience(current.at))) {
			const end = current.forced ?? destination(current.at);
			if (stillMotion()) {
				if (end === 0 || readyRef.current) apply(end ? inSystem : inGalaxy);
			} else {
				apply(along(current.at, elapsed, end, readyRef.current));
			}
		}
		if (current.at.share > 0 && current.at.share < 1 || current.forced !== undefined && current.at.share !== current.forced) run();
	}, [apply]);
	const run = () => {
		const { current } = way;
		if (!current.frame) {
			current.last = performance.now();
			current.frame = window.requestAnimationFrame(tick);
		}
	};
	useEffect(() => () => window.cancelAnimationFrame(way.current.frame), []);

	/** Leaves an end of the way. `there` is for a galaxy camera that already is where it has to end. */
	const begin = (star: Vec3, there = false) => {
		const { current } = way;
		current.star = star;
		current.opening = 0;
		current.address = latest.current.address;
		current.map = latest.current.cameraRef.current;
		if (current.at.share === 1) {
			const { yaw, pitch } = engine.current?.direction ?? latest.current.cameraRef.current;
			const from = latest.current.cameraRef.current;
			current.base = there ? from : besideStar(from.mode === "3d" ? { ...from, yaw, pitch } : from, star);
		} else {
			current.base = latest.current.cameraRef.current;
			current.view = "orrery";
		}
	};
	const push = (amount: number) => {
		const { current } = way;
		// Back can have taken the system away, and there is nothing to go into then.
		if (!latest.current.address) return;
		let next = zoomed(current.at, amount);
		if (!readyRef.current && next.share > waitShare) next = { ...next, share: Math.max(Math.min(current.at.share, 0.999), waitShare) };
		current.forced = undefined;
		current.input = performance.now();
		apply(next);
		run();
	};
	useEffect(() => {
		const test = held();
		if (test) test.show = share => {
			const { current } = way;
			const { star } = latest.current;
			if (!star) return;
			if (current.at.share === 0 || current.at.share === 1) begin(star);
			apply(share <= 0 ? inGalaxy : share >= 1 ? inSystem : { share, from: current.at.from });
		};
	}, [apply]);
	const go = (end: 0 | 1, there = false) => {
		const { current } = way;
		const { star } = latest.current;
		if (current.at.share === end) return;
		if (!star) {
			current.star = undefined;
			return apply(end ? inSystem : inGalaxy);
		}
		if (current.at.share === 0 || current.at.share === 1) begin(star, there);
		current.forced = end;
		run();
	};

	/** Zooming on the galaxy map, as the logarithm of the factor. False if the map should zoom itself. */
	const [hint, setHint] = useState(false);
	const aim = useRef(noAim);
	const zoom = useCallback((amount: number, pixel?: ScreenPoint): boolean => {
		const { at } = way.current;
		way.current.opening = 0;
		if (at.share === 0) {
			const { available, address, star, cameraRef, viewport, starAt, choose } = latest.current;
			if (amount <= 0 || !available) {
				aim.current = noAim;
				return false;
			}
			const at = address && star ? starOnScreen(cameraRef.current, viewport, star) : undefined;
			// Its record then has the rest of the way to arrive.
			const { x, y } = pixel ?? { x: viewport.width / 2, y: viewport.height / 2 };
			if (!at || Math.hypot(at.x - x, at.y - y) > nearStar) {
				const { distance } = cameraRef.current;
				const hit = distance <= aimLy ? starAt({ x, y }) : undefined;
				aim.current = aimed(aim.current, distance, hit?.address, amount, performance.now());
				if (hit && hit.address !== address && target(aim.current) === hit.address) {
					setAimedAt(hit.address);
					choose(hit);
				}
			}
			if (!atClosest(cameraRef.current)) {
				// Near the selected star, the map comes closer to that and not to what is behind it.
				if (!at || Math.hypot(at.x - x, at.y - y) > nearStar) return false;
				latest.current.setCamera(closerTo(cameraRef.current, star!, Math.exp(amount)));
				return true;
			}
			// Only into the selected system, whose record is on its way. Others would need a request each.
			if (!at || !star) {
				// The place of a selected one can still be on its way.
				setHint(!address || !!star);
				return false;
			}
			begin(star);
		}
		push(amount);
		return true;
	}, []);

	/** Goes to the selected system from anywhere on the map: first to its star, then in. */
	const open = useCallback((chosen: View = "orrery", star = latest.current.star) => {
		if (!star || way.current.at.share !== 0) return;
		const { cameraRef, flyTo } = latest.current;
		way.current.opening = performance.now() + openWaitMs;
		if (stillMotion() || atClosest(cameraRef.current) && way.current.star === star) return enter(chosen, star);
		way.current.view = chosen;
		way.current.star = star;
		flyTo(star, latest.current.record.data ? undefined : openFlightMs);
	}, []);
	const enter = (chosen: View, star: Vec3) => {
		begin(star);
		way.current.view = chosen;
		way.current.forced = 1;
		run();
	};
	useEffect(() => {
		const { opening, star, view } = way.current;
		if (!opening || !star) return;
		if (performance.now() > opening) way.current.opening = 0;
		else if (atClosest(camera) && Math.hypot(camera.target.x - star.x, camera.target.y - star.y, camera.target.z - star.z) < 0.05) enter(view, star);
	}, [camera]);

	// The URL: Back, forward and links.
	const wanted = !!view && !!address;
	const first = useRef(true);
	const seen = useRef({ wanted, address });
	useEffect(() => {
		const { current } = way;
		const { share } = current.at;
		const { cameraRef, linked, star, focusStar } = latest.current;
		if (!address) current.opening = 0;
		const own = current.writes === (wanted ? 1 : 0);
		const before = seen.current;
		seen.current = { wanted, address };
		current.writes = undefined;
		if (own || !(share > 0 && share < 1)) return;
		// The way was for a star of which only the place was known.
		current.address ??= address;
		const other = address !== undefined && address !== current.address;
		if (!other && wanted === before.wanted && address === before.address && cameraRef.current === current.map) return;
		if (other) {
			// The way was to a system that is not the one of the URL any more.
			window.cancelAnimationFrame(current.frame);
			current.frame = 0;
			current.forced = undefined;
			current.address = address;
			if (wanted) {
				current.star = star;
				current.view = view;
				apply(inSystem);
			} else {
				current.base = linked(current.base);
				apply(inGalaxy);
				focusStar();
			}
			return;
		}
		// Back or forward on the way: it turns around, or goes on, from the very place where it is.
		if (wanted) current.view = view;
		else current.base = linked(current.base);
		current.forced = wanted ? 1 : 0;
		if (!stillMotion()) show(share);
		run();
	}, [url]);
	useEffect(() => {
		const { current } = way;
		const opened = first.current;
		first.current = false;
		if (wanted && current.at.share === 0) {
			current.view = view;
			if (opened || !props.star) apply(inSystem);
			else go(1);
			// Back has put the galaxy map where it was.
		} else if (!wanted && current.at.share === 1) go(0, true);
	}, [wanted, address]);
	// Another system without leaving, or one whose place was still unknown.
	useEffect(() => {
		if (way.current.at.share === 1) {
			way.current.star = props.star;
			show(1);
			const { mode, yaw } = latest.current.cameraRef.current;
			engine.current?.look(mode === "3d" ? yaw : 0);
		} else if (way.current.at.share === 0) engine.current?.setApproach({ share: 0 });
		else show(way.current.at.share);
	}, [props.star?.x, props.star?.y, props.star?.z, engineState]);
	const { error } = record;
	useEffect(() => { setHint(false); }, [address, atClosest(camera)]);
	const near = available && !!address && camera.distance <= nearLy;
	const chosen = available && !!address;
	useEffect(() => { if (chosen) for (const load of [loadLayer, loadEngine]) load().catch(() => {}); }, [chosen]);
	const mounted = near || phase !== "galaxy" || way.current.opening > 0;

	const leave = useCallback(() => go(0), []);
	const zoomOut = useCallback((amount: number) => {
		const { star } = latest.current;
		if (way.current.at.share === 1) {
			if (amount >= 0) return;
			if (!star) return leave();
			begin(star);
		}
		push(amount);
	}, []);
	const setView = useCallback((next: View) => latest.current.commit({ view: next, body: currentBody.current }, {}), []);
	const currentBody = useRef(body);
	currentBody.current = body;
	const currentView = useRef(view);
	currentView.current = view;
	const setBody = useCallback((next?: number, step = false) => {
		if (next !== currentBody.current) latest.current.commit({ view: currentView.current ?? "orrery", body: next }, { replace: step });
	}, []);

	// Back can take the system out of the URL before the way out of it ends.
	const kept = useRef({ name: props.name, data });
	if (address || phase === "galaxy") kept.current = { name: props.name, data };

	const layer: ReactNode = mounted && <Suspense><OrreryLayer mapButtons={props.mapButtons} audio={props.audio} tuner={props.tuner} root={root} engine={engine} phase={phase} name={kept.current.name} record={kept.current.data}
		trouble={error && (error instanceof FeedHttpError && error.status === 404 ? "Nobody has reported this system yet."
			: <>This system can't be read right now. <button type="button" onClick={() => void record.refetch()}>Try again</button></>)}
		view={view ?? way.current.view} body={phase === "system" ? body : undefined} setView={setView} setBody={setBody} leave={leave} zoomOut={zoomOut} onEngine={setEngineState} /></Suspense>;
	return {
		zoom, open, layer,
		/** What to do to get closer, for somebody who tried. */
		hint: hint && atClosest(camera) && phase === "galaxy" ? "Select a system here to go into it." : undefined,
		/** Zooming selected the system, and probably goes on. What tells about it must leave room for two fingers. */
		aimed: !!address && aimedAt === address,
		/** On the way: the galaxy map must not write its URL, nor move on its own. */
		moving: phase === "between",
		/** The system covers the galaxy map. */
		covered: phase === "system",
		/** Goes back to the galaxy map from anywhere on the way. */
		leave,
	};
}

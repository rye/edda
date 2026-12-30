// The full-screen galaxy explorer (docs/design/GALAXY-EXPLORER.md,
// "Interaction model"): an orbit camera over explorer tiles, or over the
// coverage snapshot's grid while no tile generation is built.
import { useQuery } from "@tanstack/react-query";
import { useRouter, useRouterState } from "@tanstack/react-router";
import {
	lazy, Suspense, useCallback, useContext, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type ComponentProps,
	type KeyboardEvent as ReactKeyboardEvent, type PointerEvent as ReactPointerEvent,
} from "react";
import { sessionContext } from "./access";
import { bookmarkMarks, drawBookmarks, nameBookmarks } from "./bookmarks/map";
import { useBookmarks } from "./bookmarks/state";
import { FeedHttpError, forCommander, mapFeed, ReaderRefused, number, readJson, useFeed, type CoverageFeed, type Credentials, type Revision } from "./feeds";
import { CellSystems, SystemInspector, systemPosition, useSystemRecord, useSystemSelection, type MapCell } from "./system-directory";
import {
	cameraAt, clamp, clampCamera, flyDurationMs, flyTo, homeCamera, keyStep, minDistance, orbit, orbitPixels, panPixels, projection, systemDistance, toggleMode,
	unproject, zoomAt, type Camera, type Mode, type Projection, type ScreenPoint, type Vec3, type Viewport,
} from "./explorer/camera";
import { usePageLocation } from "./page-location";
import { runSearch } from "./search-api";
import { starClasses, stellarResults } from "./explorer/stellar";
import { useMapAudio, type MapCues } from "./explorer/audio/controls";
import { SystemTuning, TuningPanel, useTuning } from "./explorer/audio/tuning";
import { commanderLocation, commanderRefetchMs, flightText, unavailableText, type CommanderContext } from "./explorer/commander";
import { HeightGrip, type GripContact } from "./explorer/height-grip";
import { ControlsHelp } from "./explorer/controls-help";
import { Legend, LegendBox, type Reading } from "./explorer/legend";
import { Icon } from "./ui";
import { ExplorerToolbar, MapButtons, useLegendParts, useMapButtons, useRemembered } from "./explorer/toolbar";
import { useClearView } from "./explorer/clear-view";
import { drawRoute, type Route } from "./explorer/expedition/draw";
import type { Lead } from "./explorer/expedition/leads";
import { ExpeditionPanel } from "./explorer/expedition/panel";
import { isMissing, useExpeditions } from "./explorer/expedition/progress";
import { ExpeditionProgress } from "./explorer/expedition/progress-panel";
import { TourPanel } from "./explorer/expedition/tour-panel";
import { drawPotential, pickCube, planCubes, type Plan, type Potential, type SizeClass } from "./explorer/potential";
import { cubeText, PotentialPanel, usePotential } from "./explorer/potential-panel";
import { areaOf, knowsScans, spanOf, withoutScan, type Near, type Unscanned } from "./explorer/unscanned";
import { UnscannedPanel } from "./explorer/unscanned-panel";
import { RegionChoice, type RegionControl } from "./explorer/region-choice";
import { holdSelection } from "./explorer/hold-selection";
import { LandingTimer } from "./explorer/landing";
import { useProfile } from "./explorer/profile";
import { createGalaxyGL } from "./explorer/webgl";
import { cellCenter, layerFromAggregate, unscannedCounts, type CellLayer } from "./explorer/layers";
import { drawOverlay, landmarks, pickMark, pressReach, scaleBar, type Mark } from "./explorer/overlay";
import { boxFrom, manifestSteps, snapshotChoice, snapshotSteps, staleCells, stepFor, viewBox, type AgeStep, type SnapshotChoice } from "./explorer/region";
import { diskBudgets, diskMoving, drawSignature, flatMotionBudgets, hazeBudgets, movingBudgets, selectTiles, type Selection } from "./explorer/select";
import type { TargetSystem } from "./explorer/targets";
import {
	buildFrame, createFrame, createSplatState, deviceSize, frameMode, frameSources, gridSource, pickCell, pickSystem, renderFrame, type FrameMode, type FrameSource, type PickedCell,
} from "./explorer/splat";
import { formatAge, formatDay, searchStale, stepThreshold, type Box, type StaleResult, type StaleRow } from "./explorer/stale";
import { slowTileMs, tileNotice } from "./explorer/tile-notice";
import { TileCache } from "./explorer/tile-cache";
import { canvasTileImages, maxFadePixels, TileFade } from "./explorer/tile-fade";
import { readExplorerFeed, tileFetcher } from "./explorer/tile-fetch";
import { type ExplorerFeed, type Manifest } from "./explorer/tile-format";
import { MapTouch, tapSlack } from "./explorer/touch";
import { keyZoom } from "./orrery/settings";
import type { Engine } from "./orrery/engine";
import { useOrrery, type Change } from "./orrery/use-orrery";
import { decodeViewState, encodeViewSearch, maxCoordinate, validAddress, viewKeys, type Layer, type ViewState } from "./explorer/url-state";

export const commanderContextPath = "/v1/dashboard/commander/context";
/** Viewport used until the stage has been measured (and in tests without layout). */
export const fallbackViewport: Viewport = { width: 960, height: 640 };
/** The known galaxy, for the home view. */
export const galaxyRoot = { x0: -45_000, z0: -20_000, edgeLy: 90_000 };
const maxPixelRatio = 2;
/** With all the searches, which most visits to the map don't need. */
const TargetsPanel = lazy(() => import("./explorer-targets").then(({ TargetsPanel }) => ({ default: TargetsPanel }),
	() => ({ default: ({ close }: ComponentProps<typeof import("./explorer-targets")["TargetsPanel"]>) =>
		<section className="panel explorer-targets"><p role="alert">The searches did not load. Reload the page to try again.</p><button type="button" onClick={close}>Close</button></section> })));
const urlThrottleMs = 250;
/** Two presses within this time belong together. */
const doublePressMs = 400;
const clickRadius = 4;
const orbitApproachMs = 1200;
const orbitDegreesPerSecond = 3;
const cameraKeys = ["m", "t", "d", "yaw", "pitch"] as const;

type Available = Extract<ExplorerFeed, { status: "available" }>;
type Source =
	| { kind: "tiles"; feed: Available; manifest: Manifest; cache: TileCache }
	| { kind: "snapshot"; choice: SnapshotChoice }
	| { kind: "none" };

export function ExplorerRoute() {
	const credentials = useContext(sessionContext);
	const explorer = useExplorerFeed(credentials);
	// The coverage snapshot is only the stand-in for tiles. It is megabytes of JSON, and reading it every few
	// seconds stalls the map for tens of milliseconds, so it is polled only while no tile generation is published.
	// People who are not administrators get only the map that is in it.
	const coverage = useFeed<CoverageFeed>(mapFeed(credentials), credentials, explorer.feed ? explorer.feed.status !== "available" : explorer.failed);
	return <Explorer coverage={coverage.data} explorer={explorer} credentials={credentials} />;
}

function useExplorerFeed({ token, revision, onRefused }: Credentials) {
	const last = useRef<{ revision: Revision; feed: Available }>(undefined);
	const query = useQuery({
		queryKey: ["explorer-manifest", revision],
		queryFn: ({ signal }) => readExplorerFeed(signal, token, last.current?.revision === revision ? last.current.feed.format : undefined),
		refetchInterval: query => query.state.error instanceof ReaderRefused ? false : 30_000,
		retry: false,
	});
	const refused = query.error instanceof ReaderRefused;
	useEffect(() => {
		if (refused) onRefused?.();
	}, [refused, onRefused]);
	// A transient "unavailable" keeps the published generation and its tile cache;
	// a definite state (not built, migration required, a newer generation) replaces it.
	const data = query.data;
	if (data?.status === "available") last.current = { revision, feed: data };
	else if (data && data.status !== "unavailable") last.current = undefined;
	const kept = last.current?.revision === revision ? last.current.feed : undefined;
	return { feed: data?.status === "unavailable" && kept ? kept : data, failed: query.isError };
}

const commanderStringKeys = new Set(["system_address", "sequence", "received_through", "processed_through"]);

/** A refused reader is shown nothing, not even an answer from before the refusal. */
const commanderAnswer = (data: CommanderContext | undefined, error: Error | null) =>
	({ location: error instanceof ReaderRefused ? undefined : commanderLocation(data), error });

/** Polls the commander's location; `latest` re-reads it so a fly-to uses the newest position. */
function useCommanderLocation({ token, commander, revision }: Credentials) {
	const query = useQuery({
		queryKey: ["explorer-commander", revision],
		queryFn: async ({ signal, client, queryKey }) => {
			try {
				return await readJson<CommanderContext>(forCommander(commanderContextPath, commander), signal, token, commanderStringKeys);
			} catch (error) {
				// A later failed retry must never fall back to a position from before a refusal.
				if (error instanceof ReaderRefused && !signal.aborted) client.setQueryData(queryKey, null);
				throw error;
			}
		},
		refetchInterval: query => commanderRefetchMs(query.state.error),
		refetchOnWindowFocus: query => !(query.state.error instanceof ReaderRefused),
		refetchOnReconnect: query => !(query.state.error instanceof ReaderRefused),
		retry: false,
	});
	const current = useMemo(() => commanderAnswer(query.data, query.error), [query.data, query.error]);
	const { refetch } = query;
	// A failed read keeps the last answer as its data, so a brief outage still flies to the last known position.
	const latest = useCallback(async () => {
		const { data, error } = await refetch();
		return commanderAnswer(data, error);
	}, [refetch]);
	return { ...current, latest };
}

const sameCameraKeys = (a: Record<string, unknown>, b: Record<string, unknown>, keys: readonly string[]) =>
	keys.every(key => String(a[key] ?? "") === String(b[key] ?? ""));

const reducedMotion = () => window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;

const clampTarget = (camera: Camera): Camera => {
	const limit = (value: number) => clamp(value, -maxCoordinate, maxCoordinate);
	return clampCamera({ ...camera, target: { x: limit(camera.target.x), y: limit(camera.target.y), z: limit(camera.target.z) } });
};

const complete = (point: { x?: number; y?: number; z?: number }): Vec3 | undefined =>
	point.x !== undefined && point.y !== undefined && point.z !== undefined ? { x: point.x, y: point.y, z: point.z } : undefined;

const plural = (value: number, unit: string) => `${number(value)} ${unit}${value === 1 ? "" : "s"}`;
const ly = (value: number) => `${number(Math.round(value * 10) / 10, 1)} ly`;

const noStars: readonly Unscanned[] = [];

function Explorer({ coverage, explorer, credentials }: {
	coverage?: CoverageFeed;
	explorer: ReturnType<typeof useExplorerFeed>;
	credentials: Credentials;
}) {
	const router = useRouter();
	const location = usePageLocation();
	const path = useRouterState({ select: state => state.location.pathname });
	/** The map may still write its view when somebody has opened another page, which it must not call off. */
	const setSearch = useCallback((search: Record<string, unknown>, replace: boolean) => {
		if (router.latestLocation.pathname.startsWith("/explorer")) void router.navigate({ to: "/explorer", search, replace });
	}, [router]);
	const { available: directory, address, invalid, summary, select } = useSystemSelection();
	const record = useSystemRecord(directory ? address : undefined);
	const commander = useCommanderLocation(credentials);
	const rootRef = useRef<HTMLElement>(null);
	const stageRef = useRef<HTMLDivElement>(null);
	const canvasRef = useRef<HTMLCanvasElement>(null);
	const glRef = useRef<HTMLCanvasElement>(null);
	const overlayRef = useRef<HTMLCanvasElement>(null);
	const description = useId();
	const [viewport, setViewport] = useState(fallbackViewport);
	const [dpr, setDpr] = useState(1);

	// Data source: tiles when a generation is built, else the coverage grid.
	const [tileVersion, setTileVersion] = useState(0);
	const tileBump = useRef(0);
	const feed = explorer.feed;
	const generation = feed?.status === "available" ? feed.generation : undefined;
	const format = feed?.status === "available" ? feed.format : undefined;
	const refusedRef = useRef(credentials.onRefused);
	refusedRef.current = credentials.onRefused;
	const { token, revision } = credentials;
	// One cache per generation, format and credential; the context object itself changes identity on every render.
	const cache = useMemo(() => generation && format ? new TileCache(generation, format, tileFetcher(token, () => refusedRef.current?.()), () => {
		if (tileBump.current) return;
		tileBump.current = window.requestAnimationFrame(() => {
			tileBump.current = 0;
			setTileVersion(version => version + 1);
		});
	}) : undefined, [generation, format, token, revision]);
	useEffect(() => () => cache?.dispose(), [cache]);
	useEffect(() => () => window.cancelAnimationFrame(tileBump.current), []);
	// Each coverage poll parses new grid objects; keep the layer while the snapshot is the same one.
	const choiceRef = useRef<SnapshotChoice>(undefined);
	const choice = useMemo(() => {
		const next = snapshotChoice(coverage);
		if (!next || next.layer.key !== choiceRef.current?.layer.key) choiceRef.current = next;
		return choiceRef.current;
	}, [coverage]);
	const snapshotLayer = choice?.layer;
	const source: Source = useMemo(() => {
		if (feed?.status === "available" && cache) return { kind: "tiles", feed, manifest: feed.manifest, cache };
		if (choice) return { kind: "snapshot", choice };
		return { kind: "none" };
	}, [feed, cache, choice]);
	const manifest = source.kind === "tiles" ? source.manifest : undefined;
	const steps: AgeStep[] = useMemo(() => manifest ? manifestSteps(manifest) : snapshotLayer ? snapshotSteps(snapshotLayer) : [],
		[manifest, snapshotLayer]);

	// View state, initialized from the URL once.
	const [initial] = useState(() => {
		const defaults: ViewState = { camera: homeCamera({ root: galaxyRoot }, fallbackViewport), age: null, layer: "realistic", system: null };
		return decodeViewState(location.search, defaults).state;
	});
	const [camera, setCameraState] = useState(initial.camera);
	const [layer, setLayer] = useState<Layer>(initial.layer);
	const [age, setAge] = useState(initial.age);
	const cues = useRef<MapCues | null>(null);
	/** The class of a system's main star, if a search or its record has said so by now. */
	const starClassOf = useRef<(address: string) => string | undefined>(() => undefined);
	/** What the chime of a system depends on. */
	const chosen = useCallback((address?: string) => address ? { address, starClass: starClassOf.current(address) } : undefined, []);
	const cameraRef = useRef(camera);
	const commitFrame = useRef(0);
	const flight = useRef(0);
	/** How many CSS pixels the glide after a flick still has to go. */
	const gliding = useRef(0);
	const projectionGoal = useRef<Camera | undefined>(undefined);
	const mapButtons = useMapButtons();
	const { shown: legendShown, folded: legendFolded } = useLegendParts();
	const [orbitEnabled, setOrbitEnabled] = useState(false);
	const orbitAddress = useRef<string | undefined>(undefined);
	const [orbitAnchor, setOrbitAnchor] = useState<Camera>();
	const step = stepFor(steps, age);
	useEffect(() => {
		if (step && step.months !== age) setAge(step.months);
	}, [step, age]);
	// What the hue shows. A threshold always means the stale share, so the control and the map cannot disagree.
	const colorMode = frameMode({ layer, threshold: step?.threshold ?? null });
	const showsPotential = colorMode === "potential";
	/** Both are drawn as volumes of light with single systems in them, and with less detail while the view moves. */
	const volume = colorMode === "realistic" || showsPotential;
	const lastAge = useRef(initial.age);
	useEffect(() => {
		if (age !== null) lastAge.current = age;
	}, [age]);
	const chooseColor = (mode: FrameMode) => {
		if (mode === "stale") setAge(stepFor(steps, lastAge.current ?? 12)?.months ?? null);
		else {
			setLayer(mode);
			setAge(null);
		}
	};
	const home = useMemo(() => homeCamera({ root: galaxyRoot }, viewport, camera.mode), [viewport, camera.mode]);

	const commit = useCallback(() => {
		commitFrame.current = 0;
		setCameraState(cameraRef.current);
	}, []);
	const cancelFlight = useCallback(() => {
		if (projectionGoal.current) {
			cameraRef.current = projectionGoal.current;
			projectionGoal.current = undefined;
			setCameraState(cameraRef.current);
		}
		cues.current?.cancel();
		if (flight.current) window.cancelAnimationFrame(flight.current);
		flight.current = 0;
		gliding.current = 0;
		if (orbitAddress.current) {
			orbitAddress.current = undefined;
			setOrbitAnchor(undefined);
		}
	}, []);
	useEffect(() => {
		if (orbitAddress.current && orbitAddress.current !== address) cancelFlight();
	}, [address, cancelFlight]);
	const applyPose = useCallback((next: Camera) => {
		cancelFlight();
		if (commitFrame.current) window.cancelAnimationFrame(commitFrame.current);
		cameraRef.current = next;
		commit();
	}, [cancelFlight, commit]);
	const profile = useProfile(camera, applyPose,
		`${viewport.width}×${viewport.height} @${dpr} · ${colorMode}${step ? " " + step.months + "m" : ""} · ${generation ? "gen " + generation : snapshotLayer ? "snapshot" : "no data"}`, source.kind === "tiles");
	const { cancel: cancelReplay, painted, landed } = profile;
	const [cpuOnly, setCpuOnly] = useState(false);
	const [glUnavailable, setGlUnavailable] = useState(false);
	const moveCamera = useCallback((next: Camera, immediate = false) => {
		cancelReplay();
		cancelFlight();
		cameraRef.current = clampTarget(next);
		if (immediate) {
			if (commitFrame.current) window.cancelAnimationFrame(commitFrame.current);
			commit();
		} else if (!commitFrame.current) commitFrame.current = window.requestAnimationFrame(commit);
	}, [cancelFlight, cancelReplay, commit]);
	const fly = useCallback((to: Camera, around?: string, ms = flyDurationMs, system = around) => {
		cancelReplay();
		cancelFlight();
		const from = cameraRef.current;
		const target = clampTarget(to);
		if (reducedMotion()) {
			moveCamera(target, true);
			if (from.mode === target.mode) cues.current?.select(chosen(system));
			return;
		}
		if (from.mode !== target.mode) projectionGoal.current = target;
		else cues.current?.depart();
		orbitAddress.current = around;
		const start = performance.now();
		const duration = around ? orbitApproachMs : ms;
		let arrived = false;
		const tick = (now: number) => {
			const elapsed = Math.max(0, now - start);
			if (elapsed >= duration) projectionGoal.current = undefined;
			if (around && elapsed >= duration) {
				if (!arrived) setOrbitAnchor(target);
				cameraRef.current = orbit(target, (elapsed - duration) * orbitDegreesPerSecond / 1000, 0);
			} else cameraRef.current = flyTo(from, target, elapsed / duration);
			if (!arrived && elapsed >= duration) {
				arrived = true;
				cues.current?.arrive(chosen(system));
			}
			setCameraState(cameraRef.current);
			flight.current = around || elapsed < duration ? window.requestAnimationFrame(tick) : 0;
		};
		flight.current = window.requestAnimationFrame(tick);
	}, [cancelFlight, cancelReplay, moveCamera, chosen]);
	useEffect(() => () => {
		cancelFlight();
		window.cancelAnimationFrame(commitFrame.current);
	}, [cancelFlight]);

	// URL state: one write once the view has been still for `urlThrottleMs`, so a moving camera does not also
	// navigate the router several times a second; one entry is pushed per settled view.
	// During automatic rotation settle the destination once for history and nearby searches.
	const viewCamera = orbitAnchor ?? camera;
	const view = useMemo(() => ({ camera: viewCamera, layer, age, system: address ?? null }), [viewCamera, layer, age, address]);
	const encoded = useMemo(() => encodeViewSearch(view), [view]);
	const sync = useRef({ written: encodeViewSearch(initial) as Record<string, unknown>, first: true, open: false, timer: 0, settle: 0 });
	const locationRef = useRef(location);
	locationRef.current = location;
	/** The way into a system and back is one entry in the history. The map writes nothing in between. */
	const [entering, setEntering] = useState(false);
	const viewRef = useRef(view);
	viewRef.current = view;
	useEffect(() => {
		const state = sync.current;
		if (profile.playing || entering) {
			window.clearTimeout(state.timer);
			return;
		}
		const current = locationRef.current.search as Record<string, unknown>;
		if (sameCameraKeys(encoded, current, viewKeys)) {
			// A write that still waits is from a view on the way here.
			window.clearTimeout(state.timer);
			state.written = encoded;
			return;
		}
		const write = () => {
			state.timer = 0;
			// The latest view, not this effect's: later changes may arrive while the write waits.
			const search = encodeViewSearch({ ...viewRef.current, camera: cameraRef.current });
			const replace = state.first || state.open;
			state.first = false;
			state.open = true;
			state.written = search;
			const others = Object.fromEntries(Object.entries(locationRef.current.search as Record<string, unknown>)
				.filter(([key]) => !(viewKeys as readonly string[]).includes(key)));
			setSearch({ ...others, ...search }, replace);
		};
		window.clearTimeout(state.settle);
		state.settle = window.setTimeout(() => { state.open = false; }, 600);
		window.clearTimeout(state.timer);
		state.timer = window.setTimeout(write, urlThrottleMs);
	}, [encoded, setSearch, profile.playing, entering]);
	useEffect(() => () => {
		window.clearTimeout(sync.current.timer);
		window.clearTimeout(sync.current.settle);
	}, []);
	// Back, forward and links: apply URL values that differ from what was last written.
	useEffect(() => {
		const search = location.search as Record<string, unknown>;
		const written = sync.current.written;
		const decoded = decodeViewState(search, { camera: cameraRef.current, age, layer, system: null }, steps.length ? steps.map(s => s.months) : undefined).state;
		if (!sameCameraKeys(search, written, cameraKeys) && cameraKeys.some(key => search[key] !== undefined)) {
			sync.current.written = { ...written, ...Object.fromEntries(cameraKeys.map(key => [key, search[key]])) };
			moveCamera(decoded.camera, true);
		}
		if (String(search.age ?? "") !== String(written.age ?? "") && decoded.age !== age) setAge(decoded.age);
		if (String(search.layer ?? "") !== String(written.layer ?? "") && decoded.layer !== layer) setLayer(decoded.layer);
	}, [location.searchStr]);

	// Stage size and pixel ratio.
	useLayoutEffect(() => {
		const stage = stageRef.current!;
		const measure = (width: number, height: number) => {
			if (width > 0 && height > 0) setViewport(previous => previous.width === width && previous.height === height ? previous : { width, height });
		};
		measure(stage.clientWidth, stage.clientHeight);
		setDpr(Math.min(maxPixelRatio, window.devicePixelRatio || 1));
		const observer = new window.ResizeObserver(([entry]) => measure(Math.round(entry.contentRect.width), Math.round(entry.contentRect.height)));
		observer.observe(stage);
		return () => observer.disconnect();
	}, []);

	// The tile format has no class column. Ask once near a settled target,
	// joining only exact addresses. Unavailable searches leave ordinary stars.
	const captureMotion = useRef<(() => void) | undefined>(undefined);
	const settled = useSettled(viewCamera, 200, captureMotion);
	const { x, y, z } = settled.target;
	const nearby = useQuery({
		queryKey: ["explorer-stars", revision, generation, x, y, z],
		enabled: !!generation && colorMode === "realistic" && settled.mode === "3d" && settled.distance <= 250,
		queryFn: async ({ signal }) => stellarResults(await runSearch({
			path: "/v1/dashboard/search/galaxy/systems",
			body: { center: [x, y, z], radius_ly: 250, limit: 100, filter: { star_classes: starClasses } },
		}, signal, credentials)),
		staleTime: 300_000, retry: false, refetchOnWindowFocus: false,
	});
	starClassOf.current = wanted => (record.data?.address === wanted ? record.data.star_class : undefined)
		?? (validAddress(wanted) ? nearby.data?.get(BigInt(wanted))?.starClass : undefined);
	const lights = camera.mode === "3d" && camera.distance <= 250 && colorMode === "realistic" ? nearby.data : undefined;

	// Scene: tiles chosen by level of detail, or the snapshot grid.
	const measured = format !== undefined && format >= 2;
	const moving = volume && !orbitAnchor && (!!projectionGoal.current || diskMoving(camera, settled, measured));
	const budget = !volume ? undefined : camera.mode === "2d" ? (moving ? flatMotionBudgets : hazeBudgets)
		: moving ? movingBudgets(camera.distance, measured) : cpuOnly || glUnavailable || orbitAnchor ? undefined : diskBudgets;
	// A new camera always selects against the latest cache. Hold the last
	// moving map still during the debounce, even as more tiles arrive.
	const selectionVersion = moving ? -1 : tileVersion;
	const scene = useMemo((): { sources: FrameSource[]; requests: string[]; signature: string; selection?: Selection; dust?: CellLayer } => {
		if (source.kind === "tiles") {
			const selection = selectTiles(source.manifest, camera, viewport, source.cache.lookup, budget, volume);
			const root = source.cache.lookup("0/0/0");
			return {
				dust: root !== "absent" && root?.kind === "aggregate" ? layerFromAggregate(source.manifest, root) : undefined,
				sources: frameSources(source.manifest, selection.draws), requests: selection.requests, selection,
				signature: drawSignature(selection.draws),
			};
		}
		if (source.kind === "snapshot") return { sources: [gridSource(source.choice.layer)], requests: [], signature: source.choice.layer.key };
		return { sources: [], requests: [], signature: "" };
	}, [source, camera, viewport, selectionVersion, budget, volume]);
	useEffect(() => {
		if (source.kind !== "tiles") return;
		source.cache.want(scene.requests, moving);
		if (moving) return;
		const delay = source.cache.retryDelay(scene.requests);
		if (delay === undefined) return;
		const timer = window.setTimeout(() => setTileVersion(version => version + 1), delay);
		return () => window.clearTimeout(timer);
	}, [source, scene, moving]);
	const threshold = step?.threshold ?? null;
	const [frameBuffer] = useState(createFrame);
	// The signature names the sources; their objects change identity on every camera move.
	const built = useMemo(() => ({ frame: buildFrame(frameBuffer, scene.sources, { layer, threshold, yRange: manifest?.y, lights }) }),
		[scene.signature, layer, threshold, manifest, cache, lights]);
	// Only the per-source visibility changes between tile selections.
	// Keep the packed positions and the GPU upload across those changes.
	const frame = useMemo(() => ({ ...built.frame, sources: scene.sources }), [built, scene.sources]);

	// Selection.
	const [picked, setPicked] = useState<{ address: string; position: Vec3 }>();
	const [cell, setCell] = useState<MapCell>();
	const recordPosition = complete(systemPosition(record.data, summary));
	const selectedPosition = picked && picked.address === address ? picked.position : recordPosition;
	// Flying to a newly selected system rewrites the entry that selected it
	// rather than pushing a second one, so one Back undoes both.
	const focusSelection = useCallback((next: string, point: Vec3, travel: boolean, autoOrbit = orbitEnabled) => {
		const from = projectionGoal.current ?? cameraRef.current;
		const around = autoOrbit && from.mode === "3d";
		if (!travel && !around) {
			cues.current?.select(chosen(next));
			return;
		}
		const state = sync.current;
		state.first = false;
		state.open = true;
		window.clearTimeout(state.settle);
		state.settle = window.setTimeout(() => { state.open = false; }, (around ? orbitApproachMs : flyDurationMs) + 600);
		const distance = around ? Math.min(systemDistance, from.distance * 0.6) : systemDistance;
		fly(cameraAt(from, point, distance), around ? next : undefined, undefined, next);
	}, [fly, orbitEnabled, chosen]);
	const toggleOrbit = () => {
		setOrbitEnabled(!orbitEnabled);
		if (orbitEnabled && orbitAddress.current) cancelFlight();
		if (!orbitEnabled && address && selectedPosition) focusSelection(address, selectedPosition, true, true);
	};
	// A shared link that names both a view and a system keeps the view.
	const flown = useRef<string | null>((location.search as Record<string, unknown>).t !== undefined ? initial.system : null);
	useEffect(() => {
		if (!address || flown.current === address || !selectedPosition) return;
		flown.current = address;
		focusSelection(address, selectedPosition, true);
	}, [address, selectedPosition?.x, selectedPosition?.y, selectedPosition?.z, focusSelection]);
	const selectAddress = useCallback((next: string, position: Vec3, travel: boolean, replace = false) => {
		setPicked({ address: next, position });
		flown.current = next;
		const search = locationRef.current.search as Record<string, unknown>;
		setSearch({ ...search, system: next }, replace);
		focusSelection(next, position, travel);
	}, [focusSelection, setSearch]);
	const openCell = useCallback((layerOf: CellLayer, index: number, cellSource: string, observed?: string) => {
		const minX = layerOf.originX + layerOf.cellX[index] * layerOf.cellLy;
		const minZ = layerOf.originZ + layerOf.cellZ[index] * layerOf.cellLy;
		const ages = layerOf.ages ? Array.from({ length: layerOf.scheme.buckets }, (_, b) => layerOf.ages![b * layerOf.count + index]) : undefined;
		setCell({
			minX, maxX: minX + layerOf.cellLy, minZ, maxZ: minZ + layerOf.cellLy, systems: layerOf.systems[index], populated: layerOf.populated[index],
			ages, ageLabels: layerOf.scheme.bucketLabels, source: cellSource, observed,
		});
	}, []);
	const cellSource = source.kind === "tiles" || credentials.canMaintain === false ? "On the map" : "Snapshot";
	const observedAt = source.kind === "tiles" ? source.feed.startedAt : source.kind === "snapshot" ? source.choice.snapshot.observed_at : undefined;
	const openPickedCell = useCallback((hit: PickedCell) => {
		const found = frame.sources.find(candidate => candidate.key === hit.key);
		if (found?.kind === "cells") openCell(found.layer, hit.index, cellSource, observedAt);
	}, [frame, openCell, cellSource, observedAt]);
	/** Where the overlay last drew its marks. */
	const spots = useRef<Mark[]>([]);
	const pickedAt = useRef(-Infinity);
	const systemAt = useCallback((pixel: ScreenPoint, reach: number, names = true) => {
		const star = source.kind === "tiles" ? pickSystem(frame, cameraRef.current, viewport, pixel, reach) : undefined;
		const marks = names ? spots.current : spots.current.map(({ name: _, ...mark }) => mark);
		return pickMark(marks, pixel, reach, star?.distancePx, performance.now() - pickedAt.current < doublePressMs) ?? star;
	}, [source, frame, viewport]);
	/** The cube of the exploration potential that is selected, and the one at a point. */
	const [cubeId, setCubeId] = useState<string>();
	const cubeAt = useRef<(pixel: ScreenPoint) => Potential | undefined>(() => undefined);
	/** Where the list of the exploration potential begins. */
	const [spot, setSpot] = useState<Vec3>();
	// A link to a star is about what is around that star, and not around the commander.
	const [near, setNear] = useState<Near | undefined>(() => initial.layer === "potential" && initial.system ? "view" : undefined);
	const activate = useCallback((pixel: ScreenPoint, reach = pressReach.mouse, names = true) => {
		const system = systemAt(pixel, reach, names);
		if (system) {
			selectAddress(system.address, system.position, false);
			pickedAt.current = performance.now();
			return system;
		}
		const cube = cubeAt.current(pixel);
		if (cube) return void setCubeId(cube.id);
		const hit = pickCell(frame, cameraRef.current, viewport, pixel);
		if (frame.mode === "potential") {
			const { mode, target } = cameraRef.current, point = unproject(projection(cameraRef.current, viewport), pixel);
			// Flat, the map has no height of its own, so the list begins in the middle of the systems there.
			if (point) setSpot({ x: point.x, y: mode === "2d" && hit ? hit.center.y : target.y, z: point.z });
			return void setNear("spot");
		}
		if (hit) openPickedCell(hit);
	}, [systemAt, frame, viewport, selectAddress, openPickedCell]);

	// Closer than the map can come: into the system itself.
	const commitOrrery = useCallback((change: Change, { camera, replace = false }: { camera?: Camera; replace?: boolean }) => {
		const state = sync.current;
		if (camera) moveCamera(camera, true);
		const view = encodeViewSearch({ ...viewRef.current, camera: cameraRef.current });
		window.clearTimeout(state.timer);
		window.clearTimeout(state.settle);
		// A write that is already on its way belongs to the same entry.
		Object.assign(state, { written: view, first: false, open: true, settle: window.setTimeout(() => { state.open = false; }, 600) });
		const { view: _, body: __, ...search } = locationRef.current.search as Record<string, unknown>;
		setSearch({ ...search, ...view, ...change }, replace);
	}, [setSearch, moveCamera]);
	const setOrreryCamera = useCallback((next: Camera) => {
		cancelReplay();
		cancelFlight();
		cameraRef.current = next;
		if (!commitFrame.current) commitFrame.current = window.requestAnimationFrame(commit);
	}, [cancelReplay, cancelFlight, commit]);
	const systemEngine = useRef<Engine>(undefined);
	const systemShare = useRef(0);
	const maintains = credentials.canMaintain !== false;
	const [tuningOpen, setTuningOpen] = useState(() => (location.search as Record<string, unknown>).tune === "sound");
	const settings = useTuning(maintains);
	const audio = useMapAudio({ engine: systemEngine, camera: cameraRef, selected: selectedPosition, cues, systemShare, tuning: settings.tuning });
	const orrery = useOrrery({
		mapButtons, systemShare, engine: systemEngine, audio,
		tuner: maintains && tuningOpen ? <SystemTuning settings={settings} /> : undefined,
		available: directory, address, name: record.data?.name ?? summary?.name, star: selectedPosition, record, search: location.search as Record<string, unknown>,
		camera, cameraRef, viewport, stage: stageRef, setCamera: setOrreryCamera, commit: commitOrrery,
		flyTo: useCallback((star: Vec3, ms?: number) => fly(cameraAt(cameraRef.current, star, minDistance), undefined, ms, address), [fly, address]),
		starAt: useCallback((pixel: ScreenPoint) => source.kind === "tiles" ? pickSystem(frame, cameraRef.current, viewport, pixel, 24) ?? undefined : undefined, [source, frame, viewport]),
		linked: useCallback((from: Camera) => {
			const { age, layer } = viewRef.current, search = locationRef.current.search as Record<string, unknown>;
			const same = !cameraKeys.some(key => search[key] !== undefined) || sameCameraKeys(encodeViewSearch({ camera: from, age, layer, system: null }), search, cameraKeys);
			return same ? from : decodeViewState(search, { camera: from, age, layer, system: null }).state.camera;
		}, []),
		focusStar: () => { if (address && selectedPosition) focusSelection(address, selectedPosition, true); },
		choose: useCallback(({ address, position }: { address: string; position: Vec3 }) => selectAddress(address, position, false, true), [selectAddress]),
		focusMap: useCallback(() => canvasRef.current?.focus({ preventScroll: true }), []),
	});
	const { zoom: zoomInto, open: openOrrery } = orrery;
	useEffect(() => setEntering(orrery.moving), [orrery.moving]);
	// Region for the staleness search and the exploration potential.
	const [region, setRegion] = useState<"view" | "box">("view");
	const [box, setBox] = useState<Box>();
	const [drawing, setDrawing] = useState(false);
	const [draft, setDraft] = useState<Box>();

	const searchBox = useMemo(() => region === "box" && box ? box : viewBox(settled, viewport), [region, box, settled, viewport]);
	const [sizeClass, setSizeClass] = useState<SizeClass>();
	const covered = orrery.covered || orrery.moving;
	/** The area of the expedition that somebody plans, which stays the same wherever the map goes, and the trip through it. */
	const [expedition, setExpedition] = useState<Plan>();
	/** The stars that it is planned to, if they are from the list of those without a scan. */
	const [goals, setGoals] = useState<readonly Lead[]>();
	const estimates = useRemembered("estimates", false);
	const [unscanned, setUnscanned] = useState(noStars);
	const [planned, setPlanned] = useState<Route>();
	/** The trip that the commander follows. Nobody asks for it on a first visit, so an active one shows by itself. */
	const trips = useExpeditions(credentials);
	const [tripAsked, setTripAsked] = useState((location.search as Record<string, unknown>).trip === "open" ? true : undefined as boolean | undefined);
	/** The planner of a Grand Tour, and what it found. */
	const [touring, setTouring] = useState((location.search as Record<string, unknown>).trip === "plan"), [toured, setToured] = useState<Route>();
	const tripShown = !expedition && !touring && (tripAsked ?? !!trips.feed?.selected);
	const [followed, setFollowed] = useState<{ revision: Revision; route: Route }>();
	const follow = useCallback((route?: Route) => setFollowed(route && { revision, route }), [revision]);
	// Not even one frame may show a stop of the commander who was chosen before.
	const route = expedition ? planned : touring ? toured : tripShown && followed?.revision === revision ? followed.route : undefined;
	const plan = useMemo(() => {
		if (!showsPotential || !estimates.on || covered || goals) return;
		if (expedition) return expedition;
		const drawn = region === "box" && box;
		return planCubes(searchBox, settled.target.y, drawn ? { x: (box.minX + box.maxX) / 2, z: (box.minZ + box.maxZ) / 2 } : settled.target, sizeClass);
	}, [showsPotential, covered, searchBox, region, box, settled, sizeClass, expedition, estimates.on, goals]);
	const potential = usePotential(plan, credentials);
	const cube = potential.cubes.find(({ id }) => id === cubeId);
	cubeAt.current = pixel => pickCube(potential.cubes, projection(cameraRef.current, viewport), pixel);
	const paintPotential = useMemo(() => !plan ? undefined : (ctx: CanvasRenderingContext2D, p: Projection) =>
		drawPotential(ctx, p, p.mode, { cubes: potential.cubes, plan, selected: cube, waiting: potential.waiting }),
		[plan, potential.cubes, potential.waiting, cube]);
	const paintUnder = useMemo(() => !route ? paintPotential : (ctx: CanvasRenderingContext2D, p: Projection) => {
		paintPotential?.(ctx, p);
		return drawRoute(ctx, p, route);
	}, [paintPotential, route]);
	const centerPoint = selectedPosition ?? settled.target;
	const center = useMemo(() => centerPoint, [centerPoint.x, centerPoint.y, centerPoint.z]);

	// Keep the CPU pyramid and GPU buffers across camera moves.
	const [splat] = useState(createSplatState);
	const marker = address && selectedPosition
		? { position: selectedPosition, address, label: record.data?.name ?? summary?.name ?? `System ${address}` } : undefined;
	// Nearest targets: the panel owns the search; the map marks what it found.
	const [targetsOpen, setTargetsOpen] = useState(false);
	const [targets, setTargets] = useState<readonly TargetSystem[]>([]);
	// From far away, the numbers of stars next to each other would only cover the map.
	const numbered = showsPotential && !expedition && unscanned.length > 0 && settled.distance < 40 * spanOf(unscanned);
	const listed = numbered ? unscanned : noStars;
	const targetMarks = useMemo(() => [
		...targets.map(({ position, address }, index) => ({ position, address, label: String(index + 1) })),
		...listed.map(({ position, address }, index) => ({ position, address, label: String(index + 1), unscanned: true })), ...route?.marks ?? [],
	], [targets, listed, route]);
	const bookmarks = useBookmarks()?.bookmarks;
	const bookmarksShown = useRemembered("bookmarks", true);
	const kept = useMemo(() => bookmarksShown.on ? bookmarkMarks(bookmarks ?? []) : [], [bookmarks, bookmarksShown.on]);
	const commanderAt = commander.location?.position;
	const pressed = showsPotential && near === "spot" ? spot : undefined;
	const marks = useMemo(() => [...landmarks, ...pressed ? [{ name: "Chosen spot", priority: true, position: pressed }] : [], ...commanderAt ? [{ name: "Commander (last confirmed)", priority: true, position: commanderAt, address: commander.location?.address }] : []],
		[pressed, commanderAt?.x, commanderAt?.y, commanderAt?.z, commander.location?.address]);
	const gpu = useRef<ReturnType<typeof createGalaxyGL>>(undefined);
	const [landing] = useState(() => new LandingTimer());
	const [tileFade] = useState(() => new TileFade());
	// Only tile arrivals for this exact pose can share a pair of images.
	const fadeView = useMemo(() => ({}), [camera, viewport, dpr, cache, colorMode, threshold, lights, cpuOnly, glUnavailable]);
	useLayoutEffect(() => {
		const canvas = glRef.current!;
		const lost = (event: Event) => {
			event.preventDefault();
			tileFade.reset();
			gpu.current = undefined;
			setGlUnavailable(true);
		};
		const restored = () => setGlUnavailable(false);
		canvas.addEventListener("webglcontextlost", lost);
		canvas.addEventListener("webglcontextrestored", restored);
		return () => {
			canvas.removeEventListener("webglcontextlost", lost);
			canvas.removeEventListener("webglcontextrestored", restored);
			tileFade.reset();
			gpu.current?.dispose();
			gpu.current = undefined;
		};
	}, [tileFade]);
	// Camera commits are already paced by RAF. Drawing on commit avoids
	// cancelling a queued paint whenever another pose or tile arrives.
	useLayoutEffect(() => {
		const start = performance.now();
		const canvas = canvasRef.current!, glCanvas = glRef.current!;
		const size = deviceSize(viewport, dpr);
		const canFade = scene.selection && frame.count && volume
			&& size.width * size.height <= maxFadePixels && !reducedMotion();
		const fade = canFade && camera === settled;
		tileFade.before(fade ? fadeView : undefined, scene.signature, start);
		let accelerated = false;
		if (!cpuOnly && !glUnavailable) {
			gpu.current ??= createGalaxyGL(glCanvas);
			accelerated = gpu.current?.draw(frame, camera, viewport, dpr, scene.dust, moving) ?? false;
			if (!accelerated) {
				tileFade.reset();
				gpu.current?.dispose();
				gpu.current = undefined;
				setGlUnavailable(true);
			}
		}
		glCanvas.style.display = accelerated ? "block" : "none";
		const ctx = !accelerated && canvas.getContext("2d");
		if (ctx && typeof ImageData !== "undefined") {
			if (canvas.width !== size.width || canvas.height !== size.height) {
				canvas.width = size.width;
				canvas.height = size.height;
			}
			const state = renderFrame(splat, frame, camera, viewport, dpr, scene.dust);
			ctx.putImageData(new ImageData(state.image, state.width, state.height), 0, 0);
		}
		const createImages = () => accelerated ? gpu.current?.tileImages() : ctx ? canvasTileImages(ctx) : undefined;
		// WebGL discards the framebuffer after presentation. Repaint once
		// at rest, before buildFrame reuses the moving frame's storage.
		captureMotion.current = moving && canFade ? () => {
			if (cameraRef.current !== camera || reducedMotion()) return;
			if (accelerated && !gpu.current?.draw(frame, camera, viewport, dpr, scene.dust, true)) return;
			tileFade.fromMotion(fadeView, createImages);
		} : undefined;
		if (fade) tileFade.after(scene.signature, scene.requests.length > 0, createImages);
		const overlay = overlayRef.current;
		const context = overlay?.getContext("2d");
		if (overlay && context) {
			if (overlay.width !== size.width || overlay.height !== size.height) {
				overlay.width = size.width;
				overlay.height = size.height;
			}
			const tokens = window.getComputedStyle(overlay);
			const token = (name: string, fallback: string) => tokens.getPropertyValue(name).trim() || fallback;
			const halo = token("--background", "#050403"), text = token("color", "#f6eee4");
			let ribbons: ReturnType<typeof drawBookmarks> = [];
			const others = drawOverlay(context, {
				before: spots.current, camera, viewport, dpr, landmarks: marks, targets: targetMarks, selected: marker, box: draft ?? (region === "box" ? box : undefined),
				under: (ctx, p) => {
					const pressable = paintUnder?.(ctx, p);
					if (kept.length) ribbons = drawBookmarks(ctx, p, viewport, kept, halo, dpr);
					return pressable;
				},
				colors: {
					text, halo, grid: token("--explorer-grid", "rgb(48 71 90 / 60%)"),
					marker: token("--marker", "#ffc857"), box: token("--accent", "#ff9a2e"),
				},
			});
			spots.current = ribbons.length ? [...others, ...nameBookmarks(context, viewport, ribbons, others, { text, halo })] : others;
		}
		painted(camera, {
			renderer: accelerated ? "WebGL2" : "CPU", draw: performance.now() - start,
			points: frame.count, systems: frame.count - frame.cells, tiles: scene.selection?.tiles ?? 0, pending: scene.requests.length,
		});
		const full = camera === settled && !!scene.selection;
		if (landing.draw(fadeView, performance.now(), full, scene.signature, scene.requests.length)) {
			tileFade.whenFinished(() => {
				const result = landing.finish(fadeView, performance.now());
				if (result) landed(camera, result);
			});
		}
	}, [frame, scene.dust, camera, viewport, dpr, moving, settled, tileFade, fadeView, landing, landed, marker?.position.x, marker?.position.y, marker?.position.z, marker?.label,
		marks, targetMarks, kept, draft, box, region, paintUnder, cpuOnly, glUnavailable, painted]);

	// Hover readout.
	const [hover, setHover] = useState<string>();
	const hoverFrame = useRef(0);
	const hoverPixel = useRef<ScreenPoint>(null);
	const describe = useCallback((pixel: ScreenPoint) => {
		const current = cameraRef.current;
		const point = unproject(projection(current, viewport), pixel);
		if (!point) return undefined;
		const where = `X ${number(Math.round(point.x))} · Z ${number(Math.round(point.z))} ly`;
		if (source.kind === "tiles") {
			const hit = pickSystem(frame, current, viewport, pixel, pressReach.mouse);
			const mark = pickMark(spots.current, pixel, pressReach.mouse, hit?.distancePx);
			if (mark && mark.address !== hit?.address) {
				const { x, y, z } = mark.position;
				return `System ${mark.address} · X ${number(x)} Y ${number(y)} Z ${number(z)}`;
			}
			if (hit) {
				const found = frame.sources.find(candidate => candidate.key === hit.key);
				const day = found?.kind === "points" ? found.tile.seenDays[hit.index] : undefined;
				const seen = day === undefined ? "" : ` · last seen ${formatDay(day, source.manifest.dayEpochMs) ?? "unknown"} (${formatAge(day, source.manifest.dayEpochMs, Date.now())})`;
				const light = lights?.get(BigInt(hit.address));
				const spectral = light ? ` · ${light.label}${light.observed ? " (system observed " + light.observed.slice(0, 10) + ")" : ""}` : "";
				const scan = frame.mode !== "potential" || found?.kind !== "points" || found.tile.format < 3 ? "" : withoutScan(found.tile, hit.index) ? " · no scan on file" : " · scanned";
				return `System ${hit.address}${spectral}${scan} · X ${number(hit.position.x)} Y ${number(hit.position.y)} Z ${number(hit.position.z)}${seen}`;
			}
		}
		const estimated = cubeAt.current(pixel);
		if (estimated) return `${where} · ${cubeText(estimated)}`;
		const hit = pickCell(frame, current, viewport, pixel);
		if (!hit) return where;
		const found = frame.sources.find(candidate => candidate.key === hit.key);
		const stale = threshold && found?.kind === "cells" && found.layer.ages
			? ` · ${number(threshold.older.reduce((total, b) => total + found.layer.ages![b * found.layer.count + hit.index], 0))} not seen in ${threshold.label}` : "";
		if (frame.mode === "potential" && found?.kind === "cells")
			return `${where} · ${number(unscannedCounts(found.layer)[hit.index])} of ${number(hit.systems)} systems without a scan in ${ly(hit.sizeLy)} cell`;
		return `${where} · ${number(hit.systems)} systems in ${ly(hit.sizeLy)} cell${stale}`;
	}, [source, frame, viewport, threshold, lights]);
	const queueHover = (pixel: ScreenPoint | null) => {
		hoverPixel.current = pixel;
		if (hoverFrame.current) return;
		hoverFrame.current = window.requestAnimationFrame(() => {
			hoverFrame.current = 0;
			setHover(hoverPixel.current ? describe(hoverPixel.current) : undefined);
		});
	};
	useEffect(() => () => window.cancelAnimationFrame(hoverFrame.current), []);

	// Pointer, wheel and touch input.
	const [touch] = useState(() => new MapTouch());
	const grip = useRef<GripContact | null>(null);
	const touchFrame = useRef(0);
	const touchOrigin = useRef({ left: 0, top: 0 });
	const returning = useRef(new Map<number, { source: Element; clientX: number; clientY: number }>());
	const touchPixel = ({ clientX, clientY }: { clientX: number; clientY: number }) =>
		({ x: clientX - touchOrigin.current.left, y: clientY - touchOrigin.current.top });
	const pointers = useRef(new Map<number, ScreenPoint>());
	const clearInput = useCallback(() => {
		window.cancelAnimationFrame(touchFrame.current);
		touchFrame.current = 0;
		touch.clear();
		pointers.current.clear();
		returning.current.clear();
		if (gliding.current) cancelFlight();
	}, [touch, cancelFlight]);
	useLayoutEffect(() => {
		window.addEventListener("popstate", clearInput);
		window.addEventListener("pagehide", clearInput);
		return () => {
			window.removeEventListener("popstate", clearInput);
			window.removeEventListener("pagehide", clearInput);
			clearInput();
		};
	}, [path, clearInput]);
	useLayoutEffect(() => {
		// Both system views keep the pinch through reversals. Transfer only
		// once the galaxy has taken over, even if the flat map just unmounted.
		if (returning.current.size && (orrery.moving || orrery.covered)) return;
		if (orrery.covered) return clearInput();
		const canvas = canvasRef.current;
		// The transition may remove the source in this same commit, releasing
		// capture. Pointer up and cancel already remove ended contacts.
		if (canvas && returning.current.size === 2 && [...returning.current].every(([id, { source }]) =>
			!source.isConnected || source.hasPointerCapture(id))) {
			const contacts = new Map<number, ScreenPoint>();
			touchOrigin.current = canvas.getBoundingClientRect();
			for (const [id, contact] of returning.current) {
				try {
					canvas.setPointerCapture(id);
				} catch (error) {
					// A removed button may have lost the release outside the explorer.
					if (!(error instanceof Error) || error.name !== "NotFoundError") throw error;
					for (const captured of contacts.keys()) canvas.releasePointerCapture(captured);
					return returning.current.clear();
				}
				contacts.set(id, touchPixel(contact));
			}
			touch.resumePinch(contacts, performance.now());
		}
		returning.current.clear();
	}, [orrery.covered, orrery.moving, clearInput, touch]);
	const flushTouch = () => {
		window.cancelAnimationFrame(touchFrame.current);
		touchFrame.current = 0;
		const next = touch.frame(cameraRef.current, viewport, zoomInto);
		if (!next) return;
		if (orrery.moving) {
			if (touch.dragged) orrery.leave();
			return;
		}
		moveCamera(next, true);
	};
	const gesture = useRef<{ moved: boolean; pan: boolean; start: ScreenPoint; boxStart?: Vec3 }>(null);
	const pixelOf = (event: { clientX: number; clientY: number }) => {
		const rect = canvasRef.current!.getBoundingClientRect();
		return { x: event.clientX - rect.left, y: event.clientY - rect.top };
	};
	const addContact = (event: ReactPointerEvent, select: boolean) => {
		flushTouch();
		const canvas = canvasRef.current!;
		if (!touch.active) touchOrigin.current = canvas.getBoundingClientRect();
		const held = grip.current?.take();
		if (held) {
			canvas.setPointerCapture?.(held.pointerId);
			touch.down(held.pointerId, touchPixel(held), event.timeStamp, false);
		}
		canvas.setPointerCapture?.(event.pointerId);
		touch.down(event.pointerId, touchPixel(event), event.timeStamp, select);
	};
	const onPointerDown = (event: ReactPointerEvent<HTMLCanvasElement>) => {
		if (event.button !== 0 && event.button !== 2) return;
		if (drawing && pointers.current.size) return;
		// A touch that stops a glide does not select, unless the map had all but stopped.
		const select = event.button === 0 && gliding.current < tapSlack;
		const pixel = pixelOf(event);
		cancelReplay();
		cancelFlight();
		if (!drawing && (event.pointerType === "touch" || event.pointerType === "pen")) {
			return addContact(event, select);
		}
		event.currentTarget.setPointerCapture?.(event.pointerId);
		pointers.current.set(event.pointerId, pixel);
		if (pointers.current.size === 1) {
			const plane = drawing ? unproject(projection(cameraRef.current, viewport), pixel) : undefined;
			gesture.current = {
				moved: false, start: pixel, boxStart: plane,
				pan: cameraRef.current.mode === "2d" || event.shiftKey || event.button === 2,
			};
		} else if (gesture.current) gesture.current.moved = true;
	};
	const onPointerMove = (event: ReactPointerEvent<HTMLCanvasElement>) => {
		const pixel = pixelOf(event);
		if (touch.has(event.pointerId)) {
			touch.move(event.pointerId, touchPixel(event), event.timeStamp);
			if (!touchFrame.current) touchFrame.current = window.requestAnimationFrame(flushTouch);
			return;
		}
		const previous = pointers.current.get(event.pointerId);
		if (!previous) {
			if (event.pointerType === "mouse") queueHover(pixel);
			return;
		}
		const current = gesture.current;
		if (!current) return;
		if (!current.moved) {
			if (Math.hypot(pixel.x - current.start.x, pixel.y - current.start.y) <= clickRadius) return;
			current.moved = true;
		}
		if (pointers.current.size === 1 && current.boxStart) {
			const end = unproject(projection(cameraRef.current, viewport), pixel);
			if (end) setDraft(boxFrom(current.boxStart, end));
			pointers.current.set(event.pointerId, pixel);
			return;
		}
		if (orrery.moving && pointers.current.size === 1) return orrery.leave();
		if (pointers.current.size === 1) {
			const camera = cameraRef.current;
			moveCamera(current.pan ? panPixels(camera, viewport, previous, pixel) : orbitPixels(camera, pixel.x - previous.x, pixel.y - previous.y));
			pointers.current.set(event.pointerId, pixel);
			return;
		}
	};
	const glide = (step: (now: number) => { camera: Camera; left: number; done: boolean }) => {
		gliding.current = Infinity;
		const tick = (now: number) => {
			const next = step(now);
			moveCamera(next.camera, true);
			gliding.current = next.done ? 0 : next.left;
			if (!next.done) flight.current = window.requestAnimationFrame(tick);
		};
		flight.current = window.requestAnimationFrame(tick);
	};
	/** The last tap that selected, in case a second one follows it. */
	const lastTap = useRef<{ address: string; position: Vec3; time: number; x: number; y: number }>(undefined);
	const onPointerEnd = (event: ReactPointerEvent<HTMLCanvasElement>) => {
		if (touch.has(event.pointerId)) {
			flushTouch();
			const { tap, coast } = touch.end(event.pointerId, touchPixel(event), event.timeStamp, event.type !== "pointerup", reducedMotion());
			if (tap) {
				canvasRef.current?.focus({ preventScroll: true, focusVisible: false } as FocusOptions);
				const system = activate(tap, pressReach.finger);
				const again = system && lastTap.current?.address === system.address && event.timeStamp - lastTap.current.time < doublePressMs;
				lastTap.current = system && !again ? { address: system.address, position: system.position, time: event.timeStamp, x: event.clientX, y: event.clientY } : undefined;
				if (again && directory) openOrrery("orrery", system.position);
			}
			if (coast && !orrery.moving) {
				const from = cameraRef.current;
				glide(now => coast(from, viewport, now));
			}
			return;
		}
		const known = pointers.current.delete(event.pointerId);
		event.currentTarget.releasePointerCapture?.(event.pointerId);
		const current = gesture.current;
		if (!known || !current || pointers.current.size) return;
		gesture.current = null;
		if (current.boxStart) {
			const end = unproject(projection(cameraRef.current, viewport), pixelOf(event));
			setDraft(undefined);
			setDrawing(false);
			if (current.moved && end) {
				setBox(boxFrom(current.boxStart, end));
				setRegion("box");
			}
			return;
		}
		if (!current.moved && event.type === "pointerup" && event.button === 0) {
			const pixel = pixelOf(event);
			if (Math.hypot(pixel.x - current.start.x, pixel.y - current.start.y) <= clickRadius) activate(current.start);
		}
	};
	useEffect(() => {
		const canvas = canvasRef.current!;
		const stage = stageRef.current!;
		const wheel = (event: WheelEvent) => {
			if (event.target !== canvas && !(event.target as Element).closest(".explorer-height, .explorer-legend")) return;
			event.preventDefault();
			const rect = canvas.getBoundingClientRect();
			const pixel = { x: event.clientX - rect.left, y: event.clientY - rect.top };
			const scale = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? 400 : 1;
			const amount = -event.deltaY * scale * 0.0015;
			// While the map turns between 2D and 3D, it zooms the view that it turns to.
			if (projectionGoal.current || !zoomInto(amount, pixel)) moveCamera(zoomAt(projectionGoal.current ?? cameraRef.current, viewport, pixel, Math.exp(amount)));
		};
		stage.addEventListener("wheel", wheel, { passive: false });
		return () => stage.removeEventListener("wheel", wheel);
	}, [viewport, moveCamera, zoomInto]);
	useEffect(() => {
		// A tap opens a panel, perhaps under the finger. Without this, the browser
		// then clicks whatever is there, such as a link in that panel.
		const canvas = canvasRef.current!;
		const touchEnd = (event: TouchEvent) => { if (event.cancelable) event.preventDefault(); };
		canvas.addEventListener("touchend", touchEnd, { passive: false });
		return () => canvas.removeEventListener("touchend", touchEnd);
	}, []);

	// Full screen, with the filled viewport as the fallback.
	const [fullscreen, setFullscreen] = useState<"none" | "native" | "filled">("none");
	useEffect(() => {
		const change = () => setFullscreen(document.fullscreenElement === rootRef.current ? "native" : "none");
		document.addEventListener("fullscreenchange", change);
		return () => document.removeEventListener("fullscreenchange", change);
	}, []);
	const toggleFullscreen = useCallback(() => {
		const root = rootRef.current;
		if (document.fullscreenElement) void document.exitFullscreen?.();
		else if (fullscreen === "filled") setFullscreen("none");
		else if (root?.requestFullscreen && document.fullscreenEnabled) root.requestFullscreen().catch(() => setFullscreen("filled"));
		else setFullscreen("filled");
	}, [fullscreen]);

	const [commanderNotice, setCommanderNotice] = useState<string>();
	const refreshError = commander.error;
	// A missing optional feed stays quiet until asked for, unless a cached marker remains visible.
	const missingFeed = refreshError instanceof FeedHttpError && refreshError.status === 404;
	const failedPoll = refreshError && (!missingFeed || commander.location);
	const positionNotice = failedPoll
		? commander.location ? flightText(commander.location, true) : unavailableText(refreshError)
		: commanderNotice;
	useEffect(() => {
		if (refreshError && !missingFeed) setCommanderNotice(undefined);
	}, [refreshError, missingFeed]);
	useEffect(() => {
		if (!commanderNotice) return;
		const timer = window.setTimeout(() => setCommanderNotice(undefined), 10_000);
		return () => window.clearTimeout(timer);
	}, [commanderNotice]);
	/** Flies to the commander's newest confirmed position and selects that system when its address is known. */
	const flyToCommander = useCallback(async () => {
		const { location, error } = await commander.latest();
		if (!location) return setCommanderNotice(!error || error instanceof FeedHttpError && error.status === 404
			? unavailableText(error) : undefined);
		if (!error) setCommanderNotice(flightText(location, false));
		if (location.address && directory) selectAddress(location.address, location.position, true);
		else fly(cameraAt(projectionGoal.current ?? cameraRef.current, location.position), undefined, undefined, location.address);
	}, [commander.latest, directory, selectAddress, fly]);
	/** Selects a target's system and flies to it; without the directory there is no inspector to open. */
	const chooseTarget = useCallback((system: Pick<TargetSystem, "address" | "position">) => {
		if (directory) selectAddress(system.address, system.position, true);
		else fly(cameraAt(projectionGoal.current ?? cameraRef.current, system.position), undefined, undefined, system.address);
	}, [directory, selectAddress, fly]);
	const viewCenter = useCallback(() => cameraRef.current.target, []);
	const closeTargets = useCallback(() => setTargetsOpen(false), []);
	const planTrip = (area?: Plan, leads?: readonly Lead[]) => {
		setExpedition(area);
		setGoals(area && leads);
		setTouring(false);
	};
	const closeExpedition = () => {
		planTrip();
		window.requestAnimationFrame(() => {
			const opener = stageRef.current?.querySelector<HTMLElement>("[data-plan-trip]");
			(opener?.checkVisibility() ? opener : canvasRef.current)?.focus({ preventScroll: opener === null });
		});
	};
	const planTour = () => {
		planTrip();
		setTouring(true);
	};
	const forgetTrip = () => {
		const { trip, ...search } = locationRef.current.search as Record<string, unknown>;
		if (trip !== undefined) setSearch(search, true);
		canvasRef.current?.focus({ preventScroll: true });
	};
	const closeTour = () => {
		setTouring(false);
		forgetTrip();
	};
	const hideTrip = () => {
		setTripAsked(false);
		forgetTrip();
	};
	const flyToPlace = (to: Vec3, distance = Math.min(cameraRef.current.distance, 400)) => fly(cameraAt(projectionGoal.current ?? cameraRef.current, to, distance));
	/** The part of the help that was asked for. */
	const [help, setHelp] = useState<"controls" | "legend">();
	const explain = { on: help === "legend", toggle: () => setHelp(open => open === "legend" ? undefined : "legend") };
	const optionsButton = useRef<HTMLButtonElement>(null);
	const closedHelp = useRef<typeof help>(undefined);
	const closeHelp = () => {
		closedHelp.current = help;
		setHelp(undefined);
	};
	useLayoutEffect(() => {
		// Only now is the panel gone, which may have had the legend's place.
		const part = closedHelp.current;
		closedHelp.current = undefined;
		if (!part) return;
		// The legend has a button of its own, unless it is folded or hidden or the window has no room for it.
		const own = part === "legend" ? stageRef.current?.querySelector<HTMLElement>(".explorer-legend-help") : undefined;
		(own?.checkVisibility() ? own : optionsButton.current)?.focus();
	}, [help]);
	const { bar: toolbar, find, notice: toolbarNotice, popup } = useClearView({
		searches: directory, away: covered, options: optionsButton,
		focusMap: useCallback((focusVisible: boolean) => {
			const system = rootRef.current?.querySelector<HTMLElement>("[data-orrery=open] .orr-map [data-index][tabindex='0']")
				?? rootRef.current?.querySelector<HTMLElement>("[data-orrery=open] .orr-ink");
			(system ?? canvasRef.current)?.focus({ preventScroll: true, focusVisible } as FocusOptions);
		}, []),
	});
	const setMode = (mode: Mode) => {
		cancelFlight();
		const from = cameraRef.current;
		if (mode !== from.mode) fly(toggleMode(from, mode));
	};
	const stepAge = (direction: 1 | -1) => setAge(stepThreshold(steps.map(s => s.months), step?.months ?? null, direction));
	const onKeyDown = (event: ReactKeyboardEvent<HTMLElement>) => {
		if (event.altKey || event.ctrlKey || event.metaKey) return;
		const handled = () => event.preventDefault();
		if (event.key === "Escape") {
			if (orrery.moving) return handled(), orrery.leave();
			if (profile.playing) return handled(), cancelReplay();
			if (drawing) {
				setDrawing(false);
				setDraft(undefined);
			} else if (help) setHelp(undefined);
			else if (address || invalid) select();
			else if (cell) setCell(undefined);
			else if (cube) setCubeId(undefined);
			else if (targetsOpen) setTargetsOpen(false);
			else if (expedition) closeExpedition();
			else if (touring) closeTour();
			else if (tripShown) hideTrip();
			else if (fullscreen === "filled") setFullscreen("none");
			else return;
			return handled();
		}
		if (event.key === "2" || event.key === "3") return handled(), setMode(event.key === "2" ? "2d" : "3d");
		if (event.key === "f" || event.key === "F") return handled(), toggleFullscreen();
		if (event.key === "c" || event.key === "C") return handled(), void flyToCommander();
		if (event.key === "t" || event.key === "T") return handled(), setTargetsOpen(open => !open);
		if (!event.shiftKey && (event.key === "h" || event.key === "H")) return handled(), event.repeat || legendShown.toggle();
		if (event.key === "?") return handled(), setHelp(open => open ? undefined : "controls");
		if (event.key === "[" || event.key === "]") return handled(), stepAge(event.key === "]" ? 1 : -1);
		if (event.key === "Enter" || event.key === " ") return handled(), activate({ x: viewport.width / 2, y: viewport.height / 2 }, pressReach.mouse, false);
		if (event.key === "o" || event.key === "O") return handled(), openOrrery();
		if (!projectionGoal.current && ("+=".includes(event.key) && zoomInto(keyZoom) || "-−_".includes(event.key) && zoomInto(-keyZoom))) return handled();
		const next = keyStep(projectionGoal.current ?? cameraRef.current, viewport, event.key, home);
		if (next) {
			handled();
			moveCamera(next, true);
		}
	};

	// The galaxy may put another control under a held or repeatedly tapped
	// system button. Wait for release and a quiet interval before accepting it.
	const leavingButton = useRef(false);
	const blockedUntil = useRef(0);
	const heldButton = useRef<number | undefined>(undefined);
	useLayoutEffect(() => {
		if (!orrery.covered && !orrery.moving && leavingButton.current) {
			leavingButton.current = false;
			blockedUntil.current = performance.now() + 600;
		}
	}, [orrery.covered, orrery.moving]);
	useEffect(() => {
		const released = (event: PointerEvent) => {
			if (heldButton.current !== event.pointerId) return;
			heldButton.current = undefined;
			blockedUntil.current = performance.now() + 600;
		};
		window.addEventListener("pointerup", released, true);
		window.addEventListener("pointercancel", released, true);
		return () => {
			window.removeEventListener("pointerup", released, true);
			window.removeEventListener("pointercancel", released, true);
		};
	}, []);
	const blocked = () => heldButton.current !== undefined || performance.now() < blockedUntil.current;

	const status = sourceStatus(source, explorer, maintains, choice);
	const about = maintains ? `${status.details}${scene.selection ? ` · ${plural(scene.selection.tiles, "tile")} · ${plural(frame.count, "point")}${scene.selection.limited ? " · budget reached" : ""}` : ""}` : undefined;
	const pxPerLy = projection(camera, viewport).scale;
	const bar = scaleBar(pxPerLy);
	const announce = useMemo(() => `${settled.mode.toUpperCase()} view centered at X ${number(Math.round(settled.target.x))}, Z ${number(Math.round(settled.target.z))}, ${number(Math.round(settled.distance))} ly away.`, [settled]);
	const loading = source.kind === "tiles" && scene.requests.length > 0;
	const specks = !cpuOnly && !glUnavailable && !!scene.dust && (!scene.dust.heights || camera.mode === "3d") && camera.distance > 3000
		&& (camera.mode === "3d" || scene.dust.cellLy * projection(camera, viewport).scale < 60);
	const reading: Reading = { specks, camera, points: frame.count > frame.cells, classified: frame.lights.size, mode: colorMode, scans: knowsScans(manifest), step, steps };
	const trouble = source.kind === "tiles" ? source.cache.trouble(scene.requests) : undefined;
	// Time only a view that stands still. A moving one asks for new tiles all the time.
	const slow = useOverdue(loading && viewCamera === settled, slowTileMs, settled);
	const tileText = tileNotice(trouble, slow);
	const recenterBox = () => {
		setBox(viewBox(cameraRef.current, viewport));
		setRegion("box");
	};

	const regionControl: RegionControl = { region, setRegion, boxed: !!box, drawing, startDrawing: () => setDrawing(true), boxView: recenterBox };

	return <section ref={rootRef} className="explorer" aria-label="Galaxy explorer" data-fullscreen={fullscreen} data-clear={!toolbar.on || undefined}
		onPointerDownCapture={event => {
			holdSelection(event);
			const target = event.target as Element;
			if (orrery.covered) {
				leavingButton.current = !!target.closest('.orr [data-map-controls] button[aria-label="Zoom out"]');
				if (leavingButton.current) heldButton.current = event.pointerId;
			} else if (blocked() && target.closest(".explorer-stage [data-map-controls]")) {
				heldButton.current = event.pointerId;
				event.preventDefault();
				event.stopPropagation();
				return;
			}
			if (!orrery.covered || event.pointerType === "mouse") return;
			if (!target.closest(".orr-ink, .orr-map") || target.closest(".orr-map-more")) return;
			returning.current.set(event.pointerId, { source: target, clientX: event.clientX, clientY: event.clientY });
		}}
		onPointerMoveCapture={event => {
			const contact = returning.current.get(event.pointerId);
			if (contact) Object.assign(contact, { clientX: event.clientX, clientY: event.clientY });
		}}
		onClickCapture={event => {
			// Opening a panel can put it or a repositioned camera control under the second tap.
			const tap = lastTap.current;
			if (!tap || event.timeStamp - tap.time > doublePressMs || Math.hypot(event.clientX - tap.x, event.clientY - tap.y) > 2 * pressReach.finger
				|| !(event.target as Element).closest(".explorer-panels, .explorer-stage [data-map-controls]")) return;
			lastTap.current = undefined;
			event.preventDefault();
			event.stopPropagation();
			if (directory) openOrrery("orrery", tap.position);
		}}
		onPointerUpCapture={event => returning.current.delete(event.pointerId)}
		onPointerCancelCapture={event => returning.current.delete(event.pointerId)}
		data-orrery={orrery.covered ? "open" : orrery.moving ? "between" : undefined} data-aimed={orrery.aimed || undefined}>
		<h1 className="visually-hidden">Galaxy explorer</h1>
		<ExplorerToolbar inert={orrery.covered} mode={camera.mode} setMode={setMode} mapButtons={mapButtons} color={colorMode} setColor={chooseColor} steps={steps} step={step} setAge={setAge}
			commander={commander} flyToCommander={() => void flyToCommander()} flyTo={position => fly(cameraAt(projectionGoal.current ?? cameraRef.current, position, 400))} reset={() => fly(home)}
			targets={{ on: targetsOpen, toggle: () => setTargetsOpen(open => !open) }} orbit={{ on: orbitEnabled, toggle: toggleOrbit }} bookmarks={bookmarks && bookmarksShown}
			trip={isMissing(trips.error) ? undefined : { on: tripShown, toggle: () => {
				if (tripShown) return hideTrip();
				planTrip();
				setTripAsked(true);
			} }} tour={{ on: touring, toggle: () => touring ? closeTour() : planTour() }}
			fullscreen={{ on: fullscreen !== "none", toggle: toggleFullscreen }}
			performance={{ on: profile.open, toggle: () => profile.setOpen(!profile.open), busy: !!profile.active }}
			help={{ on: !!help, toggle: () => setHelp(open => open ? undefined : "controls") }} legend={legendShown} explain={explain} bar={toolbar} find={find} options={{
				button: optionsButton, audio, about, tuning: maintains ? { on: tuningOpen, toggle: () => setTuningOpen(open => !open) } : undefined,
			}} />
		<div ref={stageRef} className="explorer-stage" inert={orrery.covered}
			onClickCapture={event => {
				if (event.detail && blocked() && (event.target as Element).closest("[data-map-controls]")) event.stopPropagation();
			}}>
			<canvas ref={canvasRef} className="explorer-map" tabIndex={0} role="application" aria-roledescription="galaxy map"
				aria-label="Galaxy map. X increases to the right and Z increases upward in 2D." aria-describedby={description}
				data-drawing={drawing || undefined}
				onPointerDown={onPointerDown} onPointerMove={onPointerMove} onPointerUp={onPointerEnd} onPointerCancel={onPointerEnd}
				onLostPointerCapture={event => { if (touch.has(event.pointerId)) onPointerEnd(event); }}
				onPointerLeave={event => {
					if (!pointers.current.has(event.pointerId)) queueHover(null);
				}}
				onContextMenu={event => event.preventDefault()} onKeyDown={onKeyDown}
				onDoubleClick={event => {
					const hit = !drawing && systemAt(pixelOf(event), pressReach.mouse);
					if (hit && directory) openOrrery("orrery", hit.position);
				}} />
			<canvas ref={glRef} className="explorer-overlay" aria-hidden="true" />
			<canvas ref={overlayRef} className="explorer-overlay" aria-hidden="true" />
			<p id={description} className="visually-hidden">
				Mouse drag pans in 2D and orbits in 3D. Shift-drag or right-drag pans in 3D. Scroll to zoom.
				With a finger or pen, tap to select, drag to pan or flick to glide. Touch to stop.
				Pinch to zoom and, at the closest view, enter a system. In 3D, twist to turn around the midpoint or slide two fingers side by side up toward the horizon and down for an overhead view. Lift before switching between tilt and other gestures. Turn on Map buttons in Options to zoom, turn and tilt with a single pointer.
				In 3D, drag the height grip to move vertically. Double-tap it to return to the galactic plane.
				Keys: arrows pan, Page Up and Page Down change height, plus and minus zoom, Q and E turn, R and V tilt, 2 and 3 switch projection, 0 resets, F toggles full screen, H hides or shows the legend and scale, Shift and H the toolbar,
				C flies to the commander, T opens the nearest targets, O goes into the selected system,
				left and right brackets change the age threshold, Enter selects at the center, Escape closes the selection, slash searches, question mark shows these controls.
			</p>
			{/* Marks the point that Enter selects. The style sheet shows it only while the map has keyboard focus. */}
			<span className="explorer-reticle" aria-hidden="true" />
			{/* One live region that outlives its notices, so each new one is announced. */}
			<div className="explorer-corner">
				<div className="explorer-notices" role="status" aria-atomic="false">
					{status.notice && <p className="explorer-notice">{status.notice}</p>}
					{tileText && <p className="explorer-notice explorer-tile-notice">{tileText}</p>}
					{drawing && <p className="explorer-notice">Drag on the map to draw a box. Escape cancels.</p>}
					{orrery.hint && <p className="explorer-notice">{orrery.hint}</p>}
					{toolbarNotice && <div className="explorer-notice explorer-toolbar-notice">
						<p>The button at the top right shows the toolbar again<span className="explorer-key">, as does Shift+H</span>.</p>
						<button type="button" aria-label="Close this notice" onClick={toolbarNotice}><Icon name="x" /></button>
					</div>}
					{positionNotice && <p className="explorer-notice explorer-commander-notice">{positionNotice}</p>}
				</div>
				{loading && !tileText && <p className="readout explorer-loading">Loading more detail…</p>}
			</div>
			<div className="explorer-panels">
				{help && <ControlsHelp part={help} close={closeHelp}>
					<Legend {...reading} />
				</ControlsHelp>}
				{profile.open && <div className="panel explorer-performance">
					<label>Renderer <select aria-label="Explorer renderer" value={cpuOnly ? "cpu" : "auto"} disabled={profile.playing}
						onChange={event => setCpuOnly(event.target.value === "cpu")}>
						<option value="auto">{glUnavailable ? "Auto · CPU fallback" : "Auto · WebGL2"}</option>
						<option value="cpu">CPU</option>
					</select></label>
					{profile.panel}
				</div>}
				{(address || invalid) && directory && <SystemInspector address={address} summary={summary} record={record} close={() => select()}
					open={selectedPosition && (() => openOrrery())} />}
				{cell && (directory ? <CellSystems cell={cell} select={select} close={() => setCell(undefined)} />
					: <section className="panel" aria-label="Systems in cell"><p role="status">System directory unavailable.</p></section>)}
				{targetsOpen && <Suspense fallback={<p className="panel" role="status">Loading…</p>}><TargetsPanel credentials={credentials} commanderKnown={commander.location !== undefined}
					selected={marker} viewCenter={viewCenter} onTargets={setTargets} choose={chooseTarget} close={closeTargets} /></Suspense>}
				{expedition && <ExpeditionPanel key={credentials.revision} area={expedition} goals={goals} reading={potential} credentials={credentials} commander={commander.location} selected={marker} show={setPlanned}
					fly={flyToPlace} started={() => { planTrip(); setTripAsked(true); }} close={closeExpedition} />}
				{touring && <TourPanel key={credentials.revision} credentials={credentials} commander={commander.location} selected={marker} show={setToured} fly={flyToPlace}
					started={() => { setTouring(false); setTripAsked(true); }} close={closeTour} />}
				{tripShown && <ExpeditionProgress key={revision} credentials={credentials} asked={!!tripAsked} selected={marker} show={follow} fly={flyToPlace}
					choose={(address, at) => at ? chooseTarget({ address, position: at }) : setSearch({ ...locationRef.current.search, system: address }, false)} planTour={planTour} close={hideTrip} />}
				{showsPotential && <div hidden={!!expedition}><UnscannedPanel tiles={source.kind === "tiles" ? { generation: source.feed.generation, manifest: source.manifest, cache: source.cache } : undefined}
					places={{ spot, commander: commanderAt, view: settled.target }} near={near} setNear={setNear} credentials={credentials} covered={!!expedition} show={setUnscanned} fly={chooseTarget}
					plan={stars => planTrip(areaOf(stars), stars)} estimates={estimates} /></div>}
				{showsPotential && estimates.on && <div hidden={!!expedition}><PotentialPanel plan={plan} reading={potential} credentials={credentials} region={{ ...regionControl, planTrip: plan && (() => planTrip(plan)) }} choice={sizeClass} choose={setSizeClass}
					selected={cube} select={found => setCubeId(found?.id)} mapSource={source.kind === "tiles" ? `generation ${source.feed.generation} of ${source.feed.startedAt.slice(0, 10)}` : "a coarse snapshot"}
					changeHeight={by => {
						const from = projectionGoal.current ?? cameraRef.current;
						moveCamera({ ...from, target: { ...from.target, y: from.target.y + by } });
					}}
					fly={({ low, high }) => {
						const from = projectionGoal.current ?? cameraRef.current;
						const middle = (axis: 0 | 1 | 2) => (low[axis] + high[axis]) / 2;
						fly(cameraAt(from, { x: middle(0), y: middle(1), z: middle(2) }, Math.min(from.distance, 8 * (high[0] - low[0]))));
					}} /></div>}
				{step && <StalePanel source={source} step={step} control={regionControl} box={box} searchBox={searchBox}
					center={center} centerLabel={selectedPosition ? "the selected system" : "the view center"}
					selectRow={row => selectAddress(row.address, { x: row.x, y: row.y, z: row.z }, true)}
					openCell={(target, index) => {
						const point = cellCenter(target, index);
						fly(cameraAt(projectionGoal.current ?? cameraRef.current, point, target.cellLy * 2));
						openCell(target, index, cellSource, observedAt);
					}} />}
			</div>
			{legendShown.on && <LegendBox {...reading} folded={legendFolded} help={explain} />}
			{mapButtons.on && !orrery.covered && !orrery.moving && <MapButtons camera={camera} enter={!!selectedPosition && directory} step={key => {
				if (key === "+" && !projectionGoal.current && zoomInto(keyZoom)) return;
				const next = keyStep(projectionGoal.current ?? cameraRef.current, viewport, key, home);
				if (next) moveCamera(next, true);
			}} />}
			{camera.mode === "3d" && !orrery.covered && !orrery.moving && <HeightGrip ref={grip} camera={camera} viewport={viewport}
				start={() => { cancelFlight(); return cameraRef.current; }} move={next => moveCamera(next, true)} glide={glide}
				current={() => cameraRef.current} fly={fly} mapKey={onKeyDown} focusMap={() => canvasRef.current?.focus({ preventScroll: true })}
				join={event => {
					if (!touch.active && !grip.current?.active()) return false;
					addContact(event, false);
					return true;
				}} />}
			<div className="explorer-status">
				{legendShown.on && <p className="readout explorer-position">
					<span className="explorer-hover">{hover ?? <><span className="explorer-distance">{camera.mode.toUpperCase()} · {ly(camera.distance)} from </span>{`X ${number(Math.round(camera.target.x))} · Z ${number(Math.round(camera.target.z))}`}</>}</span>
					{bar && <span className="explorer-scale"><span style={{ width: bar.px }} aria-hidden="true" />{ly(bar.ly)}</span>}
				</p>}
				{legendShown.on && <p className="readout explorer-caption">{status.caption}</p>}
			</div>
			<p className="visually-hidden" aria-live="polite">{announce}</p>
		</div>
		{maintains && tuningOpen && <TuningPanel settings={settings} inert={orrery.covered || orrery.moving} live={{ distance: camera.distance, audio,
			fly: distance => fly({ ...cameraRef.current, distance }),
			close: () => { setTuningOpen(false); optionsButton.current?.focus(); },
		}} />}
		{orrery.layer}
		{popup}
	</section>;
}

/**
 * What the map says about itself. Only the `details`, and the notice for people who maintain the store (`maintains`), name tiles and snapshots.
 * A grid from the coverage snapshot, or from the density map in it, stands in for the tiles.
 */
function sourceStatus(source: Source, explorer: ReturnType<typeof useExplorerFeed>, maintains: boolean, choice?: SnapshotChoice) {
	const grid = choice && `the ${choice.kind} snapshot's ${number(choice.layer.cellLy, 0)} ly ${choice.grid === "galaxy" ? "galaxy" : "detail"} grid`;
	if (source.kind === "tiles") {
		const { feed, manifest } = source;
		const built = (feed.completedAt ?? feed.startedAt).slice(0, 10);
		return {
			caption: `${number(manifest.systems)} systems · updated ${built}`,
			details: `Tiles · generation ${feed.generation} · ${number(manifest.systems)} systems · scan started ${feed.startedAt.slice(0, 16).replace("T", " ")} UTC · built ${built}`,
			notice: undefined,
		};
	}
	const showing = !maintains ? grid ? " This is a coarser one, without heights or single systems." : ""
		: grid ? ` Showing ${grid}: cells only, with no heights or single systems.` : " No coverage snapshot grid is available yet.";
	const failed = ["The detailed map could not be loaded.", "The explorer feed is unavailable."] as const;
	const [reason, detail] = explorer.failed ? failed : ({
		not_built: ["The detailed map is not ready yet.", "Its tiles are not built."],
		migration_required: ["The detailed map is not ready yet.", "The tables for its tiles are not installed."],
		not_configured: ["The detailed map is not available.", "No explorer database is configured."],
		unavailable: failed,
	} as Record<string, readonly [string, string]>)[explorer.feed?.status ?? ""] ?? [];
	return {
		caption: grid ? `Coarse map · updated ${choice!.snapshot.observed_at.slice(0, 10)}` : "No data",
		details: grid ? `Snapshot grid · ${choice!.snapshot.observed_at}` : "No data",
		notice: reason ? `${reason}${maintains ? ` ${detail}` : ""}${showing}` : source.kind === "none" ? "Loading galaxy data…" : undefined,
	};
}

function useSettled<T>(value: T, delay: number, capture: { current: (() => void) | undefined }) {
	const [settled, setSettled] = useState(value);
	useEffect(() => {
		const timer = window.setTimeout(() => {
			capture.current?.();
			setSettled(value);
		}, delay);
		return () => window.clearTimeout(timer);
	}, [value, delay, capture]);
	return settled;
}

/** Whether `waiting` has lasted `delay` for the same `subject`. */
function useOverdue(waiting: boolean, delay: number, subject: unknown) {
	const [overdue, setOverdue] = useState(false);
	useEffect(() => {
		if (!waiting) return;
		const timer = window.setTimeout(() => setOverdue(true), delay);
		return () => {
			window.clearTimeout(timer);
			setOverdue(false);
		};
	}, [waiting, delay, subject]);
	return waiting && overdue;
}

type StaleSearchState = { key: string; running: boolean; rows: StaleRow[]; result?: StaleResult; error?: string };

function StalePanel({ source, step, control, box, searchBox, center, centerLabel, selectRow, openCell }: {
	source: Source;
	step: AgeStep;
	control: RegionControl;
	box?: Box;
	searchBox: Box;
	center: Vec3;
	centerLabel: string;
	selectRow: (row: StaleRow) => void;
	openCell: (layer: CellLayer, index: number) => void;
}) {
	const heading = useId();
	const regionText = control.region === "box" && box
		? `box X ${number(Math.round(box.minX))} to ${number(Math.round(box.maxX))}, Z ${number(Math.round(box.minZ))} to ${number(Math.round(box.maxZ))} ly`
		: "the current view";
	return <section className="panel explorer-stale" aria-labelledby={heading}>
		<h2 id={heading}>Not seen in {step.label}</h2>
		<RegionChoice {...control} />
		{source.kind === "tiles" ? <TileStaleList key={source.feed.generation + "/" + source.feed.format} manifest={source.manifest} cache={source.cache} step={step}
			box={searchBox} center={center} centerLabel={centerLabel} regionText={regionText} selectRow={selectRow} />
			: source.kind === "snapshot" ? <SnapshotStaleList layer={source.choice.layer} step={step} box={searchBox} center={center}
				regionText={regionText} openCell={openCell} /> : null}
	</section>;
}

function SnapshotStaleList({ layer, step, box, center, regionText, openCell }: {
	layer: CellLayer; step: AgeStep; box: Box; center: Vec3; regionText: string; openCell: (layer: CellLayer, index: number) => void;
}) {
	const result = useMemo(() => staleCells(layer, step.threshold, box, center), [layer, step, box, center]);
	return <>
		<p className="caption" role="status">{number(result.stale)} of {number(result.systems)} systems in {number(result.matched)} {result.matched === 1 ? "cell" : "cells"} · {regionText}</p>
		<p className="readout">Most stale first. Ages are from when the map was updated.</p>
		{result.cells.length ? <ul className="system-results explorer-stale-list">{result.cells.map(item => <li key={item.index}>
			<button type="button" onClick={() => openCell(layer, item.index)}>
				<strong>{number(item.stale)} of {number(item.systems)} systems</strong>
				<small>X {number(item.minX)} to {number(item.maxX)} · Z {number(item.minZ)} to {number(item.maxZ)} ly · {ly(item.distance)} away</small>
			</button>
		</li>)}</ul> : <p className="caption">No matching cells in this region.</p>}
		{result.matched > result.cells.length && <p className="readout">First {result.cells.length} of {number(result.matched)} cells.</p>}
	</>;
}

function TileStaleList({ manifest, cache, step, box, center, centerLabel, regionText, selectRow }: {
	manifest: Manifest; cache: TileCache; step: AgeStep; box: Box; center: Vec3; centerLabel: string; regionText: string;
	selectRow: (row: StaleRow) => void;
}) {
	const [state, setState] = useState<StaleSearchState>();
	const request = useRef(0);
	const key = JSON.stringify([step.months, box, center]);
	useEffect(() => () => { request.current++; }, []);
	const run = async (resume: boolean) => {
		const id = ++request.current;
		const previous = resume ? state : undefined;
		setState({ key: previous?.key ?? key, running: true, rows: previous?.rows ?? [], result: previous?.result });
		try {
			const result = await searchStale({
				center: previous ? previous.result!.frontier!.center : center, months: step.months, manifest,
				loadTile: tileKey => cache.load(tileKey), box: previous ? previous.result!.frontier!.box : box,
				frontier: previous?.result?.frontier ?? undefined,
			});
			if (id === request.current) setState({ key: previous?.key ?? key, running: false, rows: [...previous?.rows ?? [], ...result.rows], result });
		} catch (error) {
			if (id === request.current) setState({
				key, running: false, rows: previous?.rows ?? [],
				error: error instanceof ReaderRefused ? error.message : "The search could not read the map. Try again.",
			});
		}
	};
	const outdated = state && state.key !== key;
	const result = state?.result;
	const now = Date.now();
	return <>
		<p className="readout">Nearest to {centerLabel} in {regionText}. Last seen when the map was updated.</p>
		<div className="controls">
			<button type="button" disabled={state?.running} onClick={() => void run(false)}>{state ? "Search again" : "Find systems"}</button>
			{result?.frontier && !outdated && <button type="button" disabled={state?.running} onClick={() => void run(true)}>Continue search</button>}
		</div>
		<p className="caption" role="status">{state?.running ? "Searching…" : state?.error ? state.error : !state ? "Search the loaded region for stale systems."
			: `${number(state.rows.length)} ${state.rows.length === 1 ? "system" : "systems"}${result && Number.isFinite(result.coveredRadiusLy) ? ` · complete within ${ly(result.coveredRadiusLy)}` : ""}${outdated ? " · region or threshold changed" : ""}`}</p>
		{result && (result.truncated || result.absent.length > 0) && <p className="readout">Some of the map could not be read, so systems may be missing here.</p>}
		{state && state.rows.length > 0 && <ul className="system-results explorer-stale-list">{state.rows.map(row => <li key={row.address}>
			<button type="button" onClick={() => selectRow(row)}>
				<strong>System {row.address}</strong>
				<small>Last seen {formatDay(row.seenDay, manifest.dayEpochMs) ?? "unknown"} ({formatAge(row.seenDay, manifest.dayEpochMs, now)}) · {ly(row.distance)} away</small>
				<small>X {number(row.x)} · Y {number(row.y)} · Z {number(row.z)} ly</small>
			</button>
		</li>)}</ul>}
	</>;
}


/**
 * A system over the galaxy map: the orrery or the flat map, and everything around
 * them. `use-orrery.tsx` decides when it shows and how far along the way in it is.
 */
import {
	useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState,
	type KeyboardEvent, type PointerEvent, type ReactNode, type RefObject,
} from "react";
import type { MapAudio } from "../explorer/audio/controls";
import { holdSelection } from "../explorer/hold-selection";
import { MapButtons, type Toggle, type ButtonLimits } from "../explorer/toolbar";
import { pitchStep } from "../explorer/camera";
import { Link } from "@tanstack/react-router";
import { createPortal } from "react-dom";
import { ScaleBar, ScaleNote, TimeBar, ViewOptions, ViewSwitch, type Listen } from "./controls";
import type { Engine, Report } from "./engine";
import { census, gaps, kindName } from "./facts";
import { FactsPanel } from "./facts-panel";
import { CopyButton } from "../ui/copy";
import { loadEngine } from "./load";
import { keyZoom, rememberedOptions, rememberOptions, type View } from "./settings";
import { BodyStrip } from "./strip";
import { readSystem, type OrreryRecord } from "./system";
import { useSystemTouch } from "./use-system-touch";
import { MapLegend, SystemMap, type Frame } from "./system-map";

/** Why the 3D view can't show: the browser can't draw it, or its script didn't arrive. */
export type EngineState = "loading" | "ready" | "no-graphics" | "no-script";

export type LayerProps = {
	mapButtons: Toggle;
	audio?: MapAudio;
	tuner?: ReactNode;
	root: RefObject<HTMLDivElement | null>;
	engine: RefObject<Engine | undefined>;
	/** On the way in or out, or there. */
	phase: "galaxy" | "between" | "system";
	name?: string;
	record?: OrreryRecord;
	/** Why there is no record. */
	trouble?: ReactNode;
	view: View;
	/** The body in the URL. */
	body?: number;
	setView: (view: View) => void;
	setBody: (body?: number, step?: boolean) => void;
	leave: () => void;
	/** Zooming out of the system, as the logarithm of the factor. */
	zoomOut: (amount: number) => void;
	onEngine: (state: EngineState) => void;
	/** As a part of a page, with a title from there. There is nothing to go back to, and the time and the list of bodies are in an element outside. */
	embedded?: { title: ReactNode; controls: HTMLElement | null };
};

const maxPixelRatio = 2;
const clickButton = (event: PointerEvent) => event.button === 0 || event.button === 2;

export function OrreryLayer({ mapButtons, audio, tuner, root, engine, phase, name, record, trouble, view, body, setView, setBody, leave, zoomOut, onEngine, embedded }: LayerProps) {
	const model = useMemo(() => record && readSystem(record), [record]);
	/** The one to draw. A system of which nobody has reported anything has none. */
	const drawable = model?.order.length ? model : undefined;
	// Until the record arrives, the star is all there is to show.
	const stand = useMemo(() => readSystem({ address: "", name: name ?? "System", bodies: [{ body_id: 0, kind: "star", name: name ?? "" }] }), [name]);
	const gl = useRef<HTMLCanvasElement>(null);
	const ink = useRef<HTMLCanvasElement>(null);
	const head = useRef<HTMLElement>(null);
	const foot = useRef<HTMLDivElement>(null);
	const side = useRef<HTMLDivElement>(null);
	const [state, setState] = useState<EngineState>("loading");
	const [options, setOptions] = useState(rememberedOptions);
	const [mapNames, setMapNames] = useState(false);
	const [limits, setLimits] = useState<ButtonLimits>({});
	const [legend, setLegend] = useState(false);
	const [frame, setFrame] = useState<Frame>();
	const selected = body === undefined ? -1 : model?.orrery.indexOf.get(body) ?? -1;

	// What the engine calls is always the latest.
	const latest = useRef({ model, body, view, setBody, zoomOut, onEngine });
	latest.current = { model, body, view, setBody, zoomOut, onEngine };
	const select = useCallback((index: number) => {
		const { model, body, view, setBody } = latest.current;
		const chosen = model?.entries[index]?.body.body_id;
		// Nothing changes for one that is selected already, but it can be out of sight by now.
		if (chosen !== undefined && chosen === body && view === "orrery") engine.current?.visit(index);
		setBody(chosen);
	}, [engine]);
	const listeners = useRef(new Set<(report: Report) => void>());
	const listen = useCallback<Listen>(listener => {
		listeners.current.add(listener);
		return () => { listeners.current.delete(listener); };
	}, []);

	useEffect(() => {
		let gone = false;
		const tell = (next: EngineState) => {
			setState(next);
			latest.current.onEngine(next);
		};
		loadEngine().then(async ({ Engine }) => {
			if (gone || !gl.current || !ink.current) return;
			const made = new Engine(gl.current, ink.current, {
				select: index => {
					const chosen = latest.current.model?.entries[index]?.body.body_id;
					latest.current.setBody(chosen);
				},
				hover: index => ink.current?.toggleAttribute("data-over", index >= 0),
				report: report => listeners.current.forEach(listener => listener(report)),
				leave: amount => latest.current.zoomOut(amount),
				// The canvas takes over the dark of the sky with its first picture, and not a moment earlier.
				drawn: () => root.current?.toggleAttribute("data-drawn", true),
				lost: () => {
					root.current?.toggleAttribute("data-drawn", false);
					tell("no-graphics");
				},
				restored: () => {
					if (gone) return;
					engine.current = made;
					tell("ready");
				},
			});
			if (!made.working) {
				made.dispose();
				return tell("no-graphics");
			}
			await made.prepare();
			if (gone) return made.dispose();
			if (!made.working) return tell("no-graphics");
			engine.current = made;
			tell("ready");
		}, () => { if (!gone) tell("no-script"); });
		return () => {
			gone = true;
			engine.current?.dispose();
			engine.current = undefined;
		};
	}, [engine]);

	const noOrrery = state === "no-graphics" ? "This browser can't draw the orrery." : state === "no-script" ? "The orrery couldn't be loaded. Reload the page to try again."
		: drawable && !drawable.drawable ? drawable.orrery.root < 0 ? "Nobody has reported what is in the middle of this system, so its orbits can't be placed." : record?.body_count === 1 ? "Nothing orbits this star, so there is no orrery." : "Nobody has reported an orbit here yet." : undefined;
	const shown: View = noOrrery ? "map" : view;
	/** Whether the flat map is there, for whoever comes with keys or a screen reader. */
	const mapped = shown === "map" && !!drawable && !!frame;
	const waits = !trouble && !model || shown === "orrery" && state === "loading" && !!drawable;

	useEffect(() => listen(({ limits: next }) => {
		if (mapButtons.on && !mapped) setLimits(old => old["+"] === next["+"] && old["-"] === next["-"] && old.r === next.r && old.v === next.v ? old : next);
	}), [listen, mapButtons.on, mapped]);

	// Sizes first, so that the first picture of a system fits.
	useLayoutEffect(() => {
		const box = root.current!;
		const measure = () => {
			const { width, height, top, left } = box.getBoundingClientRect();
			if (!(width > 0 && height > 0)) return;
			engine.current?.resize({ width, height }, Math.min(maxPixelRatio, window.devicePixelRatio || 1));
			const above = (head.current?.getBoundingClientRect().bottom ?? top) - top;
			const low = embedded ? 0 : top + height - (foot.current?.getBoundingClientRect().top ?? top + height);
			// The panel stands on what is below it, so it has its place only now.
			box.style.setProperty("--orr-height", `${height}px`);
			box.style.setProperty("--orr-low", `${Math.round(low)}px`);
			box.style.setProperty("--orr-high", `${Math.round(above)}px`);
			const facts = side.current?.firstElementChild?.getBoundingClientRect();
			const wide = !facts || facts.width < width * 0.6;
			const below = Math.max(low, facts && !wide ? top + height - facts.top : 0);
			const right = facts && wide ? left + width - facts.left : 0;
			// Reserve the row above a bottom sheet, or a column beside a side panel.
			const pad = mapButtons.on && shown === "orrery" && facts && height - above - below >= 100;
			const row = height - above - below < 165 || height <= 480;
			engine.current?.setInsets({ left: 0, top: above, right: right + (pad && !row ? 118 : 0), bottom: below + (pad && row ? 72 : 0) });
			const next: Frame = { width, height, above: Math.round(above), below: Math.round(below), right: Math.round(right), low: Math.round(low) };
			setFrame(before => before && (Object.keys(next) as (keyof Frame)[]).every(key => before[key] === next[key]) ? before : next);
		};
		measure();
		const observer = new window.ResizeObserver(measure);
		for (const element of [box, head.current, foot.current, side.current]) if (element) observer.observe(element);
		return () => observer.disconnect();
	}, [root, engine, state, selected, shown, !embedded, mapButtons.on]);
	useEffect(() => {
		const style = root.current && window.getComputedStyle(root.current);
		if (!style || state !== "ready") return;
		const token = (key: string, fallback: string) => style.getPropertyValue(key).trim() || fallback;
		engine.current?.setStyle({
			accent: token("--orr-accent", "#ff9a3c"), text: token("--orr-text", "#f4ece4"), muted: token("--orr-muted", "#b3a498"), ground: token("--orr-ground", "#0b0908"),
		}, style.fontFamily || "system-ui, sans-serif");
	}, [root, engine, state]);
	const shownModel = useRef<unknown>(undefined);
	useEffect(() => {
		if (!engine.current) return;
		engine.current.setSystem(drawable ?? stand, !!drawable, !!drawable && shownModel.current === stand);
		shownModel.current = drawable ?? stand;
	}, [engine, drawable, stand, state]);
	useEffect(() => engine.current?.setOptions(options), [engine, options, state]);
	useEffect(() => rememberOptions(options), [options]);
	useEffect(() => engine.current?.setOpen(shown === "orrery"), [engine, shown, state]);
	// Newer facts about the same system leave the view where it is.
	const visited = useRef<unknown[]>([]);
	useEffect(() => {
		if (!drawable || !engine.current) return;
		const next = [engine.current, drawable.address, body];
		const again = next.every((part, index) => part === visited.current[index]);
		visited.current = next;
		engine.current.select(selected, selected >= 0 && !again);
	}, [engine, drawable, selected, state]);

	// The keyboard stays with what it was at, when that goes away or gets another form.
	const viaMap = useRef(false);
	const spot = () => root.current?.querySelector<HTMLElement>(".orr-map [data-index][tabindex='0']");
	useLayoutEffect(() => {
		const has = document.activeElement;
		if (mapped && (has === ink.current || viaMap.current)) spot()?.focus({ preventScroll: true });
		else if (!mapped && viaMap.current && (!has || has === document.body)) ink.current?.focus({ preventScroll: true });
		viaMap.current = false;
	}, [mapped]);
	const back = useRef<number>(undefined);
	const drop = () => {
		if (side.current?.contains(document.activeElement)) back.current = selected;
		setBody();
	};
	useEffect(() => {
		const { current: index } = back;
		if (index === undefined || selected >= 0) return;
		back.current = undefined;
		const button = foot.current?.querySelector<HTMLElement>(`[data-index="${index}"]`);
		(mapped ? root.current?.querySelector<HTMLElement>(`.orr-map [data-index="${index}"]`) ?? spot() : button ?? ink.current)?.focus({ preventScroll: true });
	}, [selected]);

	const step = (by: 1 | -1) => {
		if (!model?.tour.length) return;
		const { tour } = model, at = tour.indexOf(selected);
		const next = tour[at < 0 ? by > 0 ? 0 : tour.length - 1 : (at + by + tour.length) % tour.length]!;
		setBody(model.entries[next]!.body.body_id, true);
	};
	const touch = useSystemTouch(false, motion => {
		if (!touch.input.single) undoPan.current = undefined;
		engine.current?.touch(motion);
	}, phase !== "galaxy" && shown === "orrery");
	const pixelOf = (event: { clientX: number; clientY: number }) => {
		const rect = ink.current!.getBoundingClientRect();
		return { x: event.clientX - rect.left, y: event.clientY - rect.top };
	};
	useEffect(() => {
		const canvas = ink.current!;
		const wheel = (event: WheelEvent) => {
			touch.stop();
			event.preventDefault();
			const scale = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? 400 : 1;
			const amount = -event.deltaY * scale * 0.0015;
			if (engine.current) engine.current.zoomBy(amount, pixelOf(event));
			else latest.current.zoomOut(amount);
		};
		canvas.addEventListener("wheel", wheel, { passive: false });
		return () => canvas.removeEventListener("wheel", wheel);
	}, [engine]);
	const undoPan = useRef<() => void>(undefined);
	const pointerEnd = (event: PointerEvent<HTMLCanvasElement>) => {
		if (touch.input.has(event.pointerId)) {
			const tap = touch.end(event);
			if (event.type === "pointercancel") undoPan.current?.();
			if (!touch.input.active || event.type === "pointercancel") undoPan.current = undefined;
			if (tap) engine.current?.tap(tap, true);
			return;
		}
		if (event.type !== "lostpointercapture") event.currentTarget.releasePointerCapture?.(event.pointerId);
		engine.current?.pointerUp(event.pointerId, pixelOf(event), event.type === "pointerup" && event.button === 0);
	};
	const onKeyDown = (event: KeyboardEvent) => {
		touch.stop();
		if (event.altKey || event.ctrlKey || event.metaKey) return;
		if (phase !== "system") {
			const amount = "+=".includes(event.key) ? 1 : "-−_".includes(event.key) ? -1 : 0;
			if (amount) event.preventDefault(), zoomOut(amount * keyZoom);
			else if (event.key === "Escape") event.preventDefault(), event.stopPropagation(), leave();
			return;
		}
		const target = event.target as HTMLElement;
		const field = target.closest("input, select, textarea");
		const onCanvas = target === ink.current;
		const { key } = event;
		const handled = () => {
			event.preventDefault();
			event.stopPropagation();
		};
		if (key === "Escape") {
			if (embedded && selected < 0) return;
			handled();
			return selected >= 0 ? drop() : leave();
		}
		if (field) return;
		if (key === "[" || key === "]") return handled(), step(key === "]" ? 1 : -1);
		if (key === "m" || key === "M") {
			handled();
			if (noOrrery) return;
			viaMap.current = !!target.closest(".orr-map, [data-map-controls]");
			return setView(shown === "map" ? "orrery" : "map");
		}
		if (shown === "map") return;
		if (onCanvas && key === " ") {
			handled();
			return engine.current?.setClock({ playing: !engine.current.playing });
		}
		if ((onCanvas || !/^(Arrow| )/.test(key)) && engine.current?.key(key)) handled();
	};

	const missing = model ? gaps(model, record!, shown === "orrery") : [];
	const entry = model?.entries[selected];
	const there = phase === "system";
	// A system on its own page can be taller than the viewport. Keep the
	// buttons above the page navigation in the first screenful.
	const below = frame ? Math.max(frame.below, embedded ? frame.height - window.innerHeight + 128 : 0) : 0;
	const room = frame ? frame.height - frame.above - below : 0;
	const buttons = mapButtons.on && there && drawable && frame && (room >= (mapped || !entry ? 72 : 100))
		? { flat: mapped, compact: room < 165, right: frame.right, below, embedded: !!embedded } : undefined;
	const controls = <div ref={foot} className="orr-foot">
		{there && tuner}
		{shown === "orrery" && state === "ready" && engine.current && drawable && <div className="orr-bar">
			<TimeBar engine={engine.current} listen={listen} />
			<ScaleNote model={drawable} engine={engine.current} scale={options.scale} grid={options.grid} listen={listen} />
		</div>}
		{(shown === "orrery" || embedded) && drawable && <BodyStrip model={drawable} selected={selected} select={select} />}
	</div>;
	return <div ref={root} className="orr" data-phase={phase} data-view={shown} data-buttons={buttons ? true : undefined} data-embedded={embedded || undefined} inert={phase === "galaxy"} onKeyDown={onKeyDown}
		onPointerDownCapture={embedded && holdSelection}>
		<div className="orr-ground" />
		<canvas ref={gl} className="orr-canvas" aria-hidden="true" />
		<canvas ref={ink} className="orr-canvas orr-ink" tabIndex={shown === "orrery" ? 0 : -1} aria-hidden={mapped || undefined} role="application" aria-roledescription="orrery"
			aria-label={`Orrery of ${name ?? "the system"}. The list of bodies below has the same bodies.`} aria-describedby="orr-help"
			onPointerDown={event => {
				if (!clickButton(event)) return;
				event.currentTarget.setPointerCapture?.(event.pointerId);
				if (event.pointerType === "touch" || event.pointerType === "pen") {
					engine.current?.stop();
					if (embedded && !touch.input.active) undoPan.current = engine.current?.rememberPan();
					return touch.down(event);
				}
				touch.stop();
				engine.current?.pointerDown(event.pointerId, pixelOf(event), event.shiftKey || event.button === 2);
			}}
			onPointerMove={event => touch.input.has(event.pointerId) ? touch.move(event) : engine.current?.pointerMove(event.pointerId, pixelOf(event), event.pointerType === "mouse")}
			onPointerUp={pointerEnd} onPointerCancel={pointerEnd} onLostPointerCapture={pointerEnd} onPointerLeave={() => engine.current?.hover(-1)}
			onContextMenu={event => event.preventDefault()} />
		<p id="orr-help" className="visually-hidden">
			Mouse drag turns, shift-drag or right-drag moves, scroll or pinch zooms. Drag one finger to pan, flick to glide, twist to turn or slide two fingers together vertically to tilt.{!embedded && " Zooming out of the whole system goes back to the galaxy."}
			Keys: arrows move, plus and minus zoom, Q and E turn, R and V tilt, 0 shows the whole system, left and right brackets go through the bodies,
			Space stops the time, M switches to the flat map, Escape closes the selection{!embedded && " and then the system"}.
		</p>
		<header ref={head} className="orr-head">
			{!embedded && <button type="button" className="orr-back" onClick={leave}><span aria-hidden="true">‹</span> Galaxy</button>}
			{audio && <button type="button" onClick={audio.toggle}
				aria-label={audio.label} title={audio.error}>
				{({ on: "Mute", off: "Sound", failed: "Retry", reload: "Reload page", loading: "Cancel" })[audio.state]}
			</button>}
			<div className="orr-title">
				{embedded ? embedded.title : <h2>{record ? <Link to="/system/$address" params={{ address: record.address }} title="Everything about this system">{record.name}</Link> : name ?? "System"}{(record?.name ?? name) && <CopyButton text={(record?.name ?? name)!} />}</h2>}
				{model && <p>{census(model)}</p>}
				{noOrrery && (drawable || !model) && <p className="orr-missing">{noOrrery} This map shows what is known.</p>}
				{model && trouble && <p className="orr-missing" data-failed>This couldn't be refreshed. It shows what was loaded before.</p>}
				{missing.length > 0 && <p className="orr-missing">{missing.join(" · ")}</p>}
			</div>
			{(model ? drawable : !trouble) && <div className="orr-tools">
				<ViewSwitch view={shown} setView={setView} noOrrery={noOrrery} />
				{shown === "orrery" && <ViewOptions options={options} setOptions={setOptions} mapButtons={mapButtons} />}
				{shown === "map" && <div className="orr-toggles" role="group" aria-label="Show">
					<button type="button" aria-pressed={mapNames} title="The names of everything, with more room for them" onClick={() => setMapNames(!mapNames)}>Names</button>
					<button type="button" aria-pressed={mapButtons.on} onClick={mapButtons.toggle}>Map buttons</button>
					<button type="button" aria-pressed={legend} title="What the marks mean" onClick={() => setLegend(!legend)}>Legend</button>
				</div>}
			</div>}
		</header>
		{mapped && <SystemMap model={drawable} quiet={() => !!root.current?.hasAttribute("data-quiet")} selected={selected} select={select} engine={engine} drawn={state === "loading" ? undefined : state === "ready"}
			frame={frame} names={mapNames} zoomOut={zoomOut} moving={phase === "between"} buttons={buttons} />}
		{buttons && !mapped && state === "ready" && <MapButtons system={{ ...buttons, limits: { ...limits, "-": !!embedded && limits["-"] } }} step={key => {
			touch.stop();
			const current = engine.current;
			if (!current) return;
			if (key === "r" || key === "v") {
				const center = current.rest ?? { x: 0, y: 0 };
				current.stop();
				current.touch({ from: center, to: center, factor: 1, rotation: 0, tilt: key === "r" ? pitchStep : -pitchStep });
			} else current.key(key);
		}} />}
		{shown === "map" && legend && <MapLegend />}
		<div className="orr-ring" data-on={waits || undefined} aria-hidden="true" />
		<div className="orr-wait" role="status">
			{waits ? <span className="orr-loading">Loading the system…</span> : !model ? trouble : !drawable && "Nobody has reported a star or planet here yet."}
		</div>
		<div ref={side} className="orr-side">
			{model && entry && <FactsPanel model={model} index={selected} select={select} close={drop} orrery={shown === "orrery"} listen={listen} setClock={state === "ready" ? change => engine.current?.setClock(change) : undefined} />}
		</div>
		{shown === "orrery" && state === "ready" && (drawable || !model) && <ScaleBar listen={listen} />}
		{embedded ? embedded.controls && createPortal(<div className="orr orr-below" data-embedded>{controls}</div>, embedded.controls) : controls}
		<p className="visually-hidden" aria-live="polite">{there && model && (entry ? `${entry.fullName}, ${kindName(model, selected)}` : `${model.name}: ${census(model)}`)}</p>
	</div>;
}

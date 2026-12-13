import { useEffect, useLayoutEffect, useMemo, useRef, useState, type DOMAttributes, type PointerEvent } from "react";
import { boxZoom, fullView, geometry, keyboardView, pan, zoomAt, type Point, type Position, type View } from "./density-map";
import type { DensityGrid } from "./feeds";

type Box = { start: Point; end: Point };

export type ViewControl = { view: View; onViewChange: (view: View) => void; minSpanLy?: number };

export function useDensityView(map: DensityGrid, control?: ViewControl, referenceSize?: number, onActivate?: (point: Point) => void, anchor?: Position) {
	const canvas = useRef<HTMLCanvasElement>(null);
	const [size, setSize] = useState(560);
	const [ratio, setRatio] = useState(1);
	const [internalView, setView] = useState(() => fullView(map));
	const view = control?.view ?? internalView;
	const minSpanLy = control?.minSpanLy;
	const onViewChange = control?.onViewChange ?? setView;
	const latestView = useRef(view);
	const [hover, setHover] = useState<Point>();
	const [focused, setFocused] = useState(false);
	const [box, setBox] = useState<Box>();
	const boxStart = useRef<Point>(null);
	const clickStart = useRef<Point>(null);
	const pointers = useRef(new Map<number, Point>());
	const pendingPan = useRef<{ frame: number; dx: number; dy: number }>(null);
	const g = useMemo(() => geometry(map, size, view, referenceSize, anchor, minSpanLy), [map, size, view, referenceSize, anchor, minSpanLy]);

	useLayoutEffect(() => { latestView.current = view; }, [view]);

	function update(next: View) {
		latestView.current = next;
		onViewChange(next);
	}

	function flushPan() {
		const pending = pendingPan.current;
		if (!pending) return;
		window.cancelAnimationFrame(pending.frame);
		pendingPan.current = null;
		update(pan(geometry(map, size, latestView.current, referenceSize, anchor, minSpanLy), pending.dx, pending.dy));
	}

	function queuePan(dx: number, dy: number) {
		if (pendingPan.current) {
			pendingPan.current.dx += dx;
			pendingPan.current.dy += dy;
		} else {
			pendingPan.current = { frame: window.requestAnimationFrame(flushPan), dx, dy };
		}
	}

	useEffect(() => {
		const element = canvas.current!;
		const observer = new window.ResizeObserver(([entry]) => {
			if (entry.contentRect.width > 0) setSize(entry.contentRect.width);
		});
		observer.observe(element);
		return () => observer.disconnect();
	}, []);

	useEffect(() => {
		let query: MediaQueryList | undefined;
		const watchRatio = () => {
			query?.removeEventListener("change", watchRatio);
			const next = window.devicePixelRatio || 1;
			setRatio(next);
			query = window.matchMedia(`(resolution: ${next}dppx)`);
			query.addEventListener("change", watchRatio);
		};
		watchRatio();
		window.addEventListener("resize", watchRatio);
		return () => {
			query?.removeEventListener("change", watchRatio);
			window.removeEventListener("resize", watchRatio);
			if (pendingPan.current) window.cancelAnimationFrame(pendingPan.current.frame);
		};
	}, []);

	useEffect(() => {
		const element = canvas.current!;
		const wheel = (event: WheelEvent) => {
			if (event.ctrlKey) event.preventDefault();
			if (event.metaKey || event.altKey || !event.deltaY) return;
			const current = geometry(map, size, latestView.current, referenceSize, anchor, minSpanLy);
			if (event.deltaY > 0 ? current.view.zoom <= 1 : current.view.zoom >= current.maxZoom) return;
			event.preventDefault();
			const point = pointerPosition(element, size, event);
			const delta = event.deltaY * (event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? size : 1);
			update(zoomAt(current, point, Math.exp(-delta * (event.ctrlKey ? .01 : .002))));
			setHover(point);
		};
		element.addEventListener("wheel", wheel, { passive: false });
		return () => element.removeEventListener("wheel", wheel);
	}, [map, size, referenceSize, anchor, minSpanLy, onViewChange]);

	const position = (event: PointerEvent<HTMLCanvasElement>) => pointerPosition(event.currentTarget, size, event);
	const cancelBox = () => {
		// Ignore the rest of this gesture after canceling the box.
		pointers.current.clear();
		clickStart.current = null;
		boxStart.current = null;
		setBox(undefined);
	};
	const reset = () => {
		flushPan();
		cancelBox();
		update(fullView(map));
		setHover(undefined);
	};
	const finish = (event: PointerEvent<HTMLCanvasElement>, canceled = false) => {
		if (!pointers.current.delete(event.pointerId)) return;
		flushPan();
		const point = position(event);
		const start = clickStart.current;
		clickStart.current = null;
		if (start && !canceled && Math.hypot(point.x - start.x, point.y - start.y) < 4) onActivate?.(point);
		if (boxStart.current && !canceled) {
			update(boxZoom(geometry(map, size, latestView.current, referenceSize, anchor, minSpanLy), boxStart.current, position(event)));
		}
		boxStart.current = null;
		setBox(undefined);
	};

	const handlers: DOMAttributes<HTMLCanvasElement> = {
		onFocus: () => setFocused(true),
		onBlur: () => setFocused(false),
		onKeyDown: event => {
			if (event.ctrlKey || event.metaKey || event.altKey) return;
			if (event.key === "Escape" && boxStart.current) {
				event.preventDefault();
				cancelBox();
				return;
			}
			if (event.key === "Enter" && onActivate) {
				event.preventDefault();
				onActivate({ x: size / 2, y: size / 2 });
				return;
			}
			flushPan();
			const next = keyboardView(map, geometry(map, size, latestView.current, referenceSize, anchor, minSpanLy), event.key);
			if (!next) return;
			event.preventDefault();
			setHover(undefined);
			update(next);
		},
		onPointerDown: event => {
			if (event.button !== 0 || pointers.current.size >= 2) return;
			flushPan();
			event.currentTarget.focus({ preventScroll: true });
			event.currentTarget.setPointerCapture(event.pointerId);
			const point = position(event);
			pointers.current.set(event.pointerId, point);
			clickStart.current = pointers.current.size === 1 && !event.shiftKey && onActivate ? point : null;
			setHover(undefined);
			boxStart.current = pointers.current.size === 1 && event.shiftKey ? point : null;
			setBox(boxStart.current ? { start: point, end: point } : undefined);
		},
		onPointerMove: event => {
			const point = position(event);
			const previous = pointers.current.get(event.pointerId);
			if (!previous) { if (!pointers.current.size && event.pointerType !== "touch") setHover(point); return; }
			if (clickStart.current) {
				if (Math.hypot(point.x - clickStart.current.x, point.y - clickStart.current.y) < 4) return;
				clickStart.current = null;
			}
			pointers.current.set(event.pointerId, point);
			if (boxStart.current) { setBox({ start: boxStart.current, end: point }); return; }
			const other = [...pointers.current].find(([id]) => id !== event.pointerId)?.[1];
			if (!other) {
				queuePan(point.x - previous.x, point.y - previous.y);
				return;
			}
			const oldDistance = Math.hypot(previous.x - other.x, previous.y - other.y);
			const newDistance = Math.hypot(point.x - other.x, point.y - other.y);
			update(zoomAt(geometry(map, size, latestView.current, referenceSize, anchor, minSpanLy), midpoint(previous, other),
				oldDistance > 0 ? newDistance / oldDistance : 1, midpoint(point, other)));
		},
		onPointerUp: event => finish(event),
		onPointerCancel: event => finish(event, true),
		onLostPointerCapture: event => finish(event, true),
		onPointerLeave: () => setHover(undefined),
	};

	return { canvas, g, ratio, hover, focused, box, reset, handlers };
}

function pointerPosition(element: HTMLCanvasElement, size: number, event: { clientX: number; clientY: number }): Point {
	const rect = element.getBoundingClientRect();
	return { x: (event.clientX - rect.left) * size / (rect.width || size), y: (event.clientY - rect.top) * size / (rect.height || size) };
}

function midpoint(a: Point, b: Point): Point {
	return { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 };
}

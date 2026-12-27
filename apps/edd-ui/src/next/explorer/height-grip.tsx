import { useImperativeHandle, useRef, useState, type PointerEvent, type KeyboardEvent, type Ref } from "react";
import { panHeight, stepHeight, type Camera, type Viewport } from "./camera";
import { TouchGesture } from "./touch";

const heightStepLimit = 5000;
type Contact = Pick<PointerEvent, "pointerId" | "clientX" | "clientY">;
export type GripContact = { active: () => boolean; take: () => Contact | undefined };

type Props = {
	ref: Ref<GripContact>;
	current: () => Camera;
	fly: (camera: Camera) => void;
	focusMap: () => void;
	mapKey: (event: KeyboardEvent<HTMLElement>) => void;
	join: (event: PointerEvent) => boolean;
	camera: Camera;
	viewport: Viewport;
	start: () => Camera;
	move: (camera: Camera) => void;
	glide: (step: (now: number) => { camera: Camera; left: number; done: boolean }) => void;
};

const point = (event: PointerEvent) => ({ x: event.clientX, y: event.clientY });

/** Each press starts a fresh drag, with no absolute track position. */
export function HeightGrip({ ref, current, fly, focusMap, mapKey, join, camera, viewport, start, move, glide }: Props) {
	const [input] = useState(() => new TouchGesture());
	const origin = useRef({ camera, y: 0 });
	const tapped = useRef<{ time: number; y: number } | undefined>(undefined);
	const [pull, setPull] = useState<number>();
	const contact = useRef<Contact | undefined>(undefined);
	useImperativeHandle(ref, () => ({
		active: () => !!contact.current,
		take: () => {
			const held = contact.current;
			if (held) {
				input.clear();
				contact.current = tapped.current = undefined;
				setPull(undefined);
			}
			return held;
		},
	}));
	const height = Math.round(camera.target.y * 10) / 10;
	const label = height === 0 ? "On the galactic plane" : `${Math.abs(height)} light years ${height > 0 ? "above" : "below"} the galactic plane`;
	const reset = (y = 0) => move({ ...camera, target: { ...camera.target, y } });
	const at = (y: number) => {
		const now = current();
		const next = panHeight(origin.current.camera, viewport, y - origin.current.y);
		return { ...now, target: { ...now.target, y: next.target.y } };
	};
	const end = (event: PointerEvent) => {
		if (!input.has(event.pointerId)) return;
		contact.current = undefined;
		setPull(undefined);
		const { tap, coast } = input.release(event.pointerId, point(event), event.timeStamp,
			event.type !== "pointerup", window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false);
		const last = tapped.current;
		tapped.current = undefined;
		if (!tap && event.type === "pointerup") focusMap();
		if (tap) {
			if (last && event.timeStamp - last.time < 350 && Math.abs(last.y - tap.y) < 28) fly({ ...camera, target: { ...camera.target, y: 0 } });
			else tapped.current = { y: tap.y, time: event.timeStamp };
		} else if (coast) glide(now => {
			const { origin, vy, travel, left, done } = coast(now);
			return { camera: at(origin.y + vy * travel), left, done };
		});
	};
	return <div className="explorer-height" data-map-controls="" data-active={pull !== undefined || undefined} tabIndex={0} role="slider" aria-label="Galactic height"
		aria-orientation="vertical" aria-valuemin={Math.min(-heightStepLimit, height)} aria-valuemax={Math.max(heightStepLimit, height)}
		aria-valuenow={height} aria-valuetext={label} title="Drag vertically to move the map. Double-tap to return to the galactic plane."
		onKeyDown={event => {
			if (event.altKey || event.ctrlKey || event.metaKey) return;
			switch (event.key) {
				case "ArrowUp": case "PageUp": move(stepHeight(camera, viewport, 1)); break;
				case "ArrowDown": case "PageDown": move(stepHeight(camera, viewport, -1)); break;
				case "Home": reset(-heightStepLimit); break;
				case "End": reset(heightStepLimit); break;
				case "Enter": case " ": reset(); break;
				default:
					if (event.key === "2") focusMap();
					return mapKey(event);
			}
			event.preventDefault();
		}}
		onPointerDown={event => {
			if (event.button !== 0) return;
			if (event.pointerType === "touch" || event.pointerType === "pen") {
				if (join(event)) return;
				if (!input.active) contact.current = event;
			}
			if (input.active) return;
			event.currentTarget.setPointerCapture?.(event.pointerId);
			origin.current = { camera: start(), y: event.clientY };
			setPull(0);
			input.down(event.pointerId, point(event), event.timeStamp);
		}}
		onPointerMove={event => {
			if (!input.has(event.pointerId)) return;
			if (contact.current) contact.current = event;
			input.move(event.pointerId, point(event), event.timeStamp);
			if (!input.sample(false)) return;
			setPull(12 * Math.tanh((event.clientY - origin.current.y) / 30));
			move(at(event.clientY));
		}}
		onPointerUp={end} onPointerCancel={end} onLostPointerCapture={end}>
		<svg aria-hidden="true" viewBox="0 0 26 82" width="26" height="66">
			<rect x=".5" y=".5" width="25" height="81" rx="12.5" />
			<path d="M8 15l5-5 5 5M8 67l5 5 5-5" />
			<path style={{ transform: `translateY(${pull ?? 0}px)` }} d="M7 38h12M7 42h12M7 46h12" />
		</svg>
		<small aria-hidden="true">Height</small>
		<span aria-hidden="true">{height === 0 ? "On the plane" : `${Math.abs(height)} ly ${height > 0 ? "above" : "below"} the plane`}</span>
	</div>;
}

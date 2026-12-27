import { useEffect, useRef, useState, type PointerEvent } from "react";
import type { ScreenPoint } from "../explorer/camera";
import { tapSlack, TouchGesture, type TouchMotion } from "../explorer/touch";
import { stillMotion } from "./settings";

// Both system views use the same tap tolerance and frame sampling as the map.
// Keep client coordinates relative to the origin at first contact, even if a
// toolbar wraps while the fingers are down.
export function useSystemTouch(flat: boolean, apply: (motion: TouchMotion) => void, enabled = true) {
	const [input] = useState(() => new TouchGesture());
	const origin = useRef({ left: 0, top: 0 });
	const frame = useRef(0);
	const glide = useRef(0);
	/** How far the glide still goes. A touch near its end can select, and an earlier one only stops it. */
	const left = useRef(0);
	const latest = useRef(apply);
	latest.current = apply;
	const pixel = (event: PointerEvent): ScreenPoint => ({
		x: event.clientX - origin.current.left, y: event.clientY - origin.current.top,
	});
	const stop = () => {
		window.cancelAnimationFrame(glide.current);
		glide.current = left.current = 0;
	};
	useEffect(() => () => {
		stop();
		window.cancelAnimationFrame(frame.current);
		frame.current = 0;
		input.clear();
	}, [input, enabled]);
	const flush = () => {
		window.cancelAnimationFrame(frame.current);
		frame.current = 0;
		const motion = input.sample(flat);
		if (motion) latest.current(motion);
	};
	const down = (event: PointerEvent) => {
		const select = left.current < tapSlack;
		stop();
		flush();
		if (!input.active) origin.current = event.currentTarget.getBoundingClientRect();
		input.down(event.pointerId, pixel(event), event.timeStamp, select);
	};
	const move = (event: PointerEvent) => {
		input.move(event.pointerId, pixel(event), event.timeStamp);
		if (!frame.current) frame.current = window.requestAnimationFrame(flush);
	};
	const end = (event: PointerEvent) => {
		flush();
		const { tap, coast } = input.release(event.pointerId, pixel(event), event.timeStamp, event.type !== "pointerup", stillMotion());
		if (coast) {
			let previous = 0;
			left.current = Infinity;
			const tick = (time: number) => {
				const { origin, vx, vy, travel, done, ...rest } = coast(time);
				left.current = done ? 0 : rest.left;
				const dt = travel - previous;
				previous = travel;
				latest.current({ from: origin, to: { x: origin.x + vx * dt, y: origin.y + vy * dt }, factor: 1, rotation: 0, tilt: 0 });
				glide.current = done ? 0 : window.requestAnimationFrame(tick);
			};
			glide.current = window.requestAnimationFrame(tick);
		}
		return tap;
	};
	return { input, down, move, end, stop };
}

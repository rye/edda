import { useEffect, useRef, useState, type PointerEvent } from "react";
import type { ScreenPoint } from "../explorer/camera";
import { TouchGesture, type TouchMotion } from "../explorer/touch";
import { stillMotion } from "./settings";

// Both system views use the same five-pixel tap tolerance and frame sampling.
// Keep client coordinates relative to the origin at first contact, even if a
// toolbar wraps while the fingers are down.
export function useSystemTouch(flat: boolean, apply: (motion: TouchMotion) => void, enabled = true) {
	const [input] = useState(() => new TouchGesture(5));
	const origin = useRef({ left: 0, top: 0 });
	const frame = useRef(0);
	const glide = useRef(0);
	const latest = useRef(apply);
	latest.current = apply;
	const pixel = (event: PointerEvent): ScreenPoint => ({
		x: event.clientX - origin.current.left, y: event.clientY - origin.current.top,
	});
	const stop = () => {
		window.cancelAnimationFrame(glide.current);
		glide.current = 0;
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
		const select = !glide.current;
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
			const tick = (time: number) => {
				const { origin, vx, vy, travel, done } = coast(time);
				const dt = travel - previous;
				previous = travel;
				latest.current({ from: origin, to: { x: origin.x + vx * dt, y: origin.y + vy * dt }, factor: 1, rotation: 0, tilt: 0 });
				glide.current = done ? 0 : window.requestAnimationFrame(tick);
			};
			glide.current = window.requestAnimationFrame(tick);
		}
		// The orrery picks at release. The flat map keeps the body from the press.
		return tap && pixel(event);
	};
	return { input, down, move, end, stop };
}

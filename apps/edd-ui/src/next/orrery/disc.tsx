/** Small pictures of bodies for lists. Gradients, so they need no graphics card and no image. */
import type { CSSProperties } from "react";
import { compressedRadius } from "./layout";
import { css, lookOf, ringLook, surface, type Color } from "./looks";
import type { Entry } from "./system";

const mix = (a: Color, b: Color, share: number): Color => [0, 1, 2].map(part => a[part]! + (b[part]! - a[part]!) * share) as unknown as Color;
const thin = (color: Color, percent: number) => css(color).replace(")", ` / ${percent}%)`);
const white: Color = [1, 1, 1];
/** Numbers from 0 to 1 that only depend on the seed. */
const dice = (seed: number) => (turn: number) => {
	const value = Math.sin((seed * 97.13 + turn * 12.9898) * 43.7585) * 43_758.5453;
	return value - Math.floor(value);
};
const spot = (x: number, y: number, size: number, color: string, soft = 40) =>
	`radial-gradient(circle at ${x.toFixed(0)}% ${y.toFixed(0)}%, ${color} ${(size * (1 - soft / 100)).toFixed(0)}%, transparent ${size.toFixed(0)}%)`;

/** The backgrounds of a body, the topmost first. */
export function discPaint(entry: Entry): CSSProperties {
	const look = lookOf(entry.body);
	const { base, second, detail, air, seed } = look;
	const roll = dice(seed);
	if (look.surface === surface.hole) {
		return { background: "#000", boxShadow: `0 0 0 .09em ${css(air)}, 0 0 .4em .12em ${css(air, 0.7)}` };
	}
	if (look.surface === surface.star) {
		return {
			background: `radial-gradient(circle, ${css(mix(base, white, 0.85))} 20%, ${css(mix(base, white, 0.35))} 55%, ${css(base)} 85%)`,
			boxShadow: `0 0 .28em .04em ${css(base, 0.9)}, 0 0 .8em .1em ${thin(base, 35)}`,
		};
	}
	const shade = "radial-gradient(circle at 32% 30%, transparent 30%, rgb(0 0 0 / 55%) 68%, rgb(0 0 0 / 88%) 92%)";
	const haze = air.some(part => part > 0) ? [`radial-gradient(circle at 32% 30%, transparent 58%, ${thin(air, 45)} 71%, transparent 82%)`] : [];
	const layers: string[] = [];
	if (look.surface === surface.gas) {
		const bands = Math.max(4, look.bands);
		const stops = Array.from({ length: bands + 1 }, (_, band) => {
			const pale = roll(band) > 0.5 ? second : roll(band + 40) > 0.62 ? detail : base;
			return `${css(mix(base, pale, 0.35 + 0.65 * roll(band + 80)))} ${(band / bands * 100).toFixed(0)}%`;
		});
		layers.push(`linear-gradient(${(168 + 24 * roll(3)).toFixed(0)}deg, ${stops.join(", ")})`);
	} else if (look.surface === surface.land || look.surface === surface.water) {
		const wet = look.surface === surface.water;
		for (let at = 0; at < 3; at++) layers.push(spot(20 + 60 * roll(at), 15 + 70 * roll(at + 9), 13 + 10 * roll(at + 5), "rgb(255 255 255 / 70%)", 75));
		if (!wet) for (let at = 0; at < 4; at++) layers.push(spot(15 + 70 * roll(at + 20), 15 + 70 * roll(at + 30), 16 + 14 * roll(at + 25), css(at % 2 ? detail : second), 25));
		layers.push(`linear-gradient(${css(wet ? second : base)}, ${css(base)})`);
	} else {
		for (let at = 0; at < 6; at++) layers.push(spot(10 + 80 * roll(at), 10 + 80 * roll(at + 9), 8 + 20 * roll(at + 5), css(mix(base, at % 2 ? detail : second, 0.65)), 45));
		layers.push(css(base));
	}
	const last = layers.pop()!;
	return { background: [shade, ...haze, ...layers, last].join(", ") };
}

/** How large the picture of a body is, in units of the font size of the list. */
export const discSize = (entry: Entry) => entry.kind === "star" ? 1.5 + 0.35 * Math.min(2, compressedRadius(entry))
	: entry.moon ? 0.55 + 0.42 * compressedRadius(entry) : 0.7 + 0.72 * compressedRadius(entry);

export function Disc({ entry, size = discSize(entry) }: { entry: Entry; size?: number }) {
	const ring = entry.rings.length ? ringLook(entry.rings.at(-1)!.class) : undefined;
	const tilt = -14 + 28 * dice(entry.body.body_id * 0.137)(1);
	const ringed = (part: "back" | "front") => ring && <span className="orr-ring" data-part={part} style={{ rotate: `${tilt.toFixed(0)}deg`, borderColor: css(mix(ring[0], ring[1], 0.4)) }} />;
	return <span className="orr-disc" style={{ width: `${size.toFixed(2)}em`, height: `${size.toFixed(2)}em` }} aria-hidden="true">
		{ringed("back")}
		<span className="orr-ball" style={discPaint(entry)} />
		{ringed("front")}
	</span>;
}

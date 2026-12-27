import { useId } from "react";
import { plainSymbol } from "../names/readable";
import { drawing } from "./ship-model";
import { shapes, unknown } from "./ship-shapes";

const drawings = new Map<string, ReturnType<typeof drawing>>();
/** Each type is only worked out once, since a list may show many ships of it. */
function drawn(type: string) {
	const symbol = Object.hasOwn(shapes, plainSymbol(type)) ? plainSymbol(type) : "";
	if (!drawings.has(symbol)) drawings.set(symbol, drawing(shapes[symbol] ?? unknown));
	return drawings.get(symbol)!;
}
/** Near-black in the shade, and brown where the light falls. */
const skin = (light: number) => `rgb(${[[12, 62], [7, 33], [3, 9]].map(([dark, bright]) => Math.round(dark! + (bright! - dark!) * light ** 1.6)).join(" ")})`;
const glazed = "#1d4a72";
const looks = {
	seam: { strokeOpacity: .4, strokeWidth: .8 }, crease: { strokeOpacity: .75, strokeWidth: 1 }, rim: { strokeWidth: 1.7 }, glass: { stroke: "#cfe8ff", strokeWidth: 1.1 },
};

/**
 * A wireframe of a ship, for the type that the journal names, in the ship's own proportions. It is a loose
 * sketch from a few flat faces, and big ships are drawn smaller than they are next to small ones.
 */
export function ShipArt({ type, className, away }: { type: string; className?: string; /** Dimmer, for a ship that is somewhere else. */ away?: boolean }) {
	const id = useId();
	const { faces, panes, strokes, shadow, engines, floor, reach } = drawn(type);
	return <svg className={className} viewBox="-250 -165 500 330" overflow="visible" aria-hidden="true" strokeLinejoin="round" strokeLinecap="round" opacity={away ? .72 : undefined}>
		<defs>
			<radialGradient id={`${id}pad`}><stop offset="0" stopColor="var(--accent)" stopOpacity=".3" /><stop offset="1" stopColor="var(--accent)" stopOpacity="0" /></radialGradient>
			<radialGradient id={`${id}engine`}><stop offset="0" stopColor="#fff" /><stop offset=".25" stopColor="#bfe0ff" stopOpacity=".95" /><stop offset="1" stopColor="var(--info)" stopOpacity="0" /></radialGradient>
		</defs>
		<g transform={`translate(${floor.map(value => value.toFixed(1)).join(" ")})`} fill="none" stroke="var(--accent)">
			<ellipse rx={reach * 1.2} ry={reach * .66} fill={`url(#${id}pad)`} stroke="none" />
			<ellipse rx={reach * 1.08} ry={reach * .58} opacity=".28" strokeDasharray="2 7" /><ellipse rx={reach * .72} ry={reach * .39} opacity=".2" />
		</g>
		<path d={shadow} fill="#000" opacity=".5" />
		{engines.map((engine, index) => <circle key={index} {...engine} fill={`url(#${id}engine)`} opacity=".85" />)}
		{faces.map(({ d, glass, light }, index) => {
			const fill = glass ? glazed : skin(light);
			// The thin line in the same color closes the gaps between neighbors.
			return <path key={index} d={d} fill={fill} stroke={fill} strokeWidth=".6" />;
		})}
		<g fill="none" stroke="var(--accent)">
			{strokes.filter(({ kind }) => kind !== "glass").map(({ kind, d }) => <path key={kind} d={d} {...looks[kind]} />)}
			{panes.map(d => <path key={d} d={d} fill={glazed} stroke="none" />)}
			{strokes.filter(({ kind }) => kind === "glass").map(({ kind, d }) => <path key={kind} d={d} {...looks[kind]} />)}
		</g>
	</svg>;
}
/** The types that have a shape of their own. */
export const drawnShips: readonly string[] = Object.keys(shapes);

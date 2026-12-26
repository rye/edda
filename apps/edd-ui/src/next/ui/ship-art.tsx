import { useId, useMemo } from "react";
import { plainSymbol } from "../names/readable";

type Point = readonly [x: number, y: number];

/**
 * One side of each kind of hull from above, from the nose (1) to the engines (-1), with its half width.
 * A first point off the axis gives a forked nose.
 */
const hulls = {
	wedge: [[1, .2], [.62, .46], [-.2, 1], [-.72, .92], [-.62, .5], [-.95, .42]],
	dart: [[1, .03], [.45, .15], [.12, .24], [-.42, 1], [-.72, 1], [-.56, .32], [-.98, .24]],
	crate: [[1, .34], [.84, .52], [.42, .56], [.32, .84], [-.72, .84], [-.8, 1], [-1, .92], [-.94, .5]],
	freighter: [[1, .42], [.92, .62], [.5, .64], [.4, 1], [.1, 1], [0, .8], [-.62, .8], [-.7, 1], [-.96, .94], [-.96, .4]],
	liner: [[1, .03], [.72, .16], [.2, .27], [-.3, .34], [-.5, .84], [-.82, 1], [-.74, .34], [-1, .22]],
	manta: [[1, .14], [.6, .3], [.12, .82], [-.32, 1], [-.72, .92], [-.66, .56], [-1, .44]],
	scout: [[1, .2], [.78, .5], [.4, .56], [.02, .46], [-.24, 1], [-.8, .92], [-.86, .42]],
	capital: [[1, .05], [.42, .28], [.02, .4], [-.1, .68], [-.34, .74], [-.42, 1], [-.86, .96], [-.86, .46], [-1, .36]],
	fork: [[.52, .12], [.58, .34], [1, .46], [.94, .62], [.36, .66], [.06, .72], [-.16, 1], [-.72, .96], [-.7, .5], [-1, .4]],
	claw: [[.34, .1], [.5, .38], [1, .56], [.8, .86], [.1, 1], [-.36, .92], [-.5, .56], [-.92, .5], [-.94, .2]],
	delta: [[1, .05], [.52, .2], [.02, .36], [-.52, .94], [-.9, 1], [-.78, .42], [-1, .3]],
	twin: [[1, .07], [.46, .22], [.06, .24], [-.02, .7], [.26, .78], [.2, 1], [-.84, 1], [-.92, .72], [-.52, .64], [-.6, .3], [-1, .2]],
	gunship: [[1, .28], [.7, .44], [.4, .46], [.32, .82], [.5, .9], [.44, 1], [-.5, 1], [-.58, .7], [-.9, .74], [-1, .3]],
	cross: [[1, .1], [.62, .26], [.34, .3], [.24, .6], [-.02, .66], [-.3, .4], [-.5, .96], [-.86, 1], [-.9, .4]],
} satisfies Record<string, readonly Point[]>;
type Hull = keyof typeof hulls;

/** The hull, then its beam and height as shares of its length, its engines on one side, and how long it is drawn. */
type Build = readonly [hull: Hull, beam: number, height: number, engines: number, length: number];
const builds: Readonly<Record<string, Build>> = {
	sidewinder: ["wedge", .72, .26, 1, .62], eagle: ["dart", .66, .2, 1, .7], empire_eagle: ["dart", .58, .19, 1, .72], hauler: ["crate", .52, .4, 1, .62],
	adder: ["wedge", .56, .24, 1, .68], viper: ["delta", .62, .24, 1, .72], viper_mkiv: ["wedge", .6, .27, 2, .74], cobramkiii: ["wedge", .92, .2, 1, .76],
	cobramkiv: ["wedge", .9, .24, 2, .78], cobramkv: ["manta", .9, .2, 2, .78], type6: ["crate", .46, .32, 2, .8], type7: ["freighter", .54, .38, 2, .9],
	type8: ["freighter", .46, .3, 2, .9], type9: ["freighter", .7, .4, 2, .95], type9_military: ["freighter", .72, .4, 2, .95], lakonminer: ["freighter", .56, .34, 2, .94],
	independant_trader: ["scout", .52, .32, 2, .82], dolphin: ["liner", .52, .24, 1, .8], orca: ["liner", .46, .22, 2, .98], belugaliner: ["liner", .44, .26, 2, 1.05],
	mediumtransport01: ["liner", .54, .28, 2, .92], asp: ["scout", .66, .26, 1, .84], asp_scout: ["scout", .7, .24, 1, .78], vulture: ["claw", .8, .28, 1, .74],
	diamondback: ["cross", .56, .24, 1, .74], diamondbackxl: ["cross", .6, .28, 1, .8], explorer_nx: ["cross", .54, .22, 2, .98], mandalay: ["cross", .72, .18, 1, .86],
	empire_courier: ["twin", .74, .18, 1, .78], empire_trader: ["twin", .8, .17, 2, .98], cutter: ["twin", .52, .19, 2, 1.06],
	federation_dropship: ["gunship", .5, .32, 1, .9], federation_dropship_mkii: ["gunship", .54, .3, 1, .88], federation_gunship: ["gunship", .58, .32, 2, .9],
	federation_corvette: ["capital", .54, .24, 2, 1.04], anaconda: ["capital", .44, .24, 2, 1.04], anacondamkii: ["capital", .5, .22, 2, 1.05],
	python: ["manta", .72, .24, 2, .92], python_nx: ["manta", .8, .19, 2, .9], ferdelance: ["delta", .66, .22, 2, .9], mamba: ["delta", .7, .19, 2, .92],
	krait_mkii: ["fork", .74, .22, 2, .92], krait_light: ["fork", .76, .18, 2, .92], typex: ["claw", .72, .24, 2, .86], typex_2: ["claw", .7, .28, 2, .86], typex_3: ["claw", .76, .3, 2, .86],
	corsair: ["fork", .84, .22, 2, .9], panthermkii: ["freighter", .74, .4, 2, .98], smallcombat01_nx: ["dart", .72, .2, 2, .74], mediumsmuggler01: ["manta", .84, .16, 2, .84],
};
const unknown: Build = ["scout", .62, .26, 1, .84];

const [cosTurn, sinTurn] = [Math.cos(-.6), Math.sin(-.6)];
const [cosTilt, sinTilt] = [Math.cos(.62), Math.sin(.62)];
/** From the side and above, with the nose at the lower left. */
const project = (x: number, y: number, z: number): Point => {
	const across = -x * cosTurn - y * sinTurn, away = x * sinTurn - y * cosTurn;
	return [across, away * -sinTilt - z * cosTilt];
};
const path = (points: readonly Point[]) => `M${points.map(([x, y]) => `${x.toFixed(1)} ${y.toFixed(1)}`).join("L")}Z`;

/** Cuts through the hull from the keel up, each with how high it is from -1 to 1. */
function model([hull, beam, height, engines, length]: Build) {
	const outline = hulls[hull] as readonly Point[], half = 215 * length;
	const sides = [...outline, ...outline.toReversed().map(([x, y]): Point => [x, -y])];
	const layers = 11;
	const cut = (level: number) => {
		// The hull bulges below its middle, and its upper part moves back from the nose.
		const wide = Math.sqrt(1 - Math.min(.94, (level < 0 ? .8 : .9) * level * level)), back = level > 0 ? level * .16 : 0;
		return sides.map(([x, y]) => project((x * (.5 + .5 * wide) - back) * half, y * wide * beam * half, level * height * half * (.45 + .55 * (1 - Math.abs(y)))));
	};
	const tail = outline.at(-1)!;
	const nozzles = Array.from({ length: engines * 2 }, (_, index) => {
		const side = index % 2 ? 1 : -1, place = (Math.floor(index / 2) + .55) / engines;
		return project(tail[0] * half, side * Math.max(.16, tail[1]) * place * beam * half, 0);
	});
	const nose = Math.max(...outline.map(([x]) => x));
	const canopy = [[.62, 0], [.46, .1], [.24, .1], [.16, 0], [.24, -.1], [.46, -.1]].map(([x, y]) => project((x * nose - .14) * half, y * half * .8, height * half * .86));
	const shadow = sides.map(([x, y]) => project(x * half, y * beam * half, -height * half - 46));
	return {
		cuts: Array.from({ length: layers }, (_, index) => { const level = index / (layers - 1) * 1.9 - .95; return { level, d: path(cut(level)) }; }),
		spine: [[nose * .92, .2], [.1, .8], [-.86, .5]].map(([x, z]) => project(x * half, 0, z * height * half)), nozzles, canopy: path(canopy), shadow: path(shadow),
		floor: height * half * cosTilt + 46 * cosTilt, half,
	};
}

/**
 * A ship as a projection in thin slices, for the type that the journal names. Each type has a shape of its
 * own that hints at its hull. It is a decoration: neither to scale nor a model of the ship.
 */
export function ShipArt({ type, className, away }: { type: string; className?: string; /** Dimmer, for a ship that is somewhere else. */ away?: boolean }) {
	const id = useId();
	const build = builds[plainSymbol(type)] ?? unknown;
	const { cuts, spine, nozzles, canopy, shadow, floor, half } = useMemo(() => model(build), [build]);
	return <svg className={className} viewBox="-250 -165 500 330" overflow="visible" aria-hidden="true" strokeLinejoin="round" opacity={away ? .72 : undefined}>
		<defs>
			<radialGradient id={`${id}pad`}><stop offset="0" stopColor="var(--accent)" stopOpacity=".3" /><stop offset="1" stopColor="var(--accent)" stopOpacity="0" /></radialGradient>
			<radialGradient id={`${id}engine`}><stop offset="0" stopColor="#fff" /><stop offset=".25" stopColor="#bfe0ff" stopOpacity=".95" /><stop offset="1" stopColor="var(--info)" stopOpacity="0" /></radialGradient>
			<linearGradient id={`${id}skin`} x2="1" y2=".4"><stop offset="0" stopColor="#8a4d12" /><stop offset=".55" stopColor="#4a2708" /><stop offset="1" stopColor="#1f1004" /></linearGradient>
		</defs>
		<g transform={`translate(0 ${floor})`} fill="none" stroke="var(--accent)">
			<ellipse rx={half * 1.2} ry={half * .66} fill={`url(#${id}pad)`} stroke="none" />
			<ellipse rx={half * 1.08} ry={half * .58} opacity=".28" strokeDasharray="2 7" /><ellipse rx={half * .72} ry={half * .39} opacity=".2" />
		</g>
		<path d={shadow} fill="#000" opacity=".5" />
		{nozzles.map(([x, y], index) => <circle key={index} cx={x} cy={y} r={half * .17} fill={`url(#${id}engine)`} opacity=".85" />)}
		<g stroke="var(--accent)" fill={`url(#${id}skin)`}>
			{cuts.map(({ level, d }) => <path key={level} d={d} fillOpacity=".9" strokeWidth={Math.abs(level) < .1 ? 1.8 : 1} strokeOpacity={Math.abs(level) < .1 ? 1 : .34 + .5 * Math.max(0, level)} />)}
		</g>
		<path d={path(spine).slice(0, -1)} fill="none" stroke="var(--accent-strong)" strokeOpacity=".55" />
		<path d={canopy} fill="var(--info)" fillOpacity=".55" stroke="#cfe8ff" strokeWidth="1.2" />
	</svg>;
}
/** The types that have a shape of their own. */
export const drawnShips: readonly string[] = Object.keys(builds);

/** Pictures of planets. They need the looks of the orrery, so they are not in what every page loads first. */
import { useId, useMemo, type ReactNode } from "react";
import { css, pictureOf, surface, type Color, type Picture } from "../orrery/looks";
import { lavaField } from "../orrery/fires";
import { blend, giantStrip, ringStrip, shorten } from "../orrery/profiles";
import { dice, Star, type StarClass } from "./art";

/** How far the rings of a small picture reach, in radii of the planet. Wider ones are drawn closer, all by as much. */
const widestRing = 2.4;
/** From how many radii on a ring is left out, so that the ones near the planet keep their widths. */
const lostRing = 12;
/** The rings that a small picture has room for, in radii of the planet. If all are far away, it is the nearest one. */
export function drawnRings({ rings = [], radius }: Pick<Picture, "rings" | "radius">) {
	const spans = rings.map(ring => ({ ring, from: ring.from / radius!, to: ring.to / radius! })).filter(({ to }) => Number.isFinite(to));
	const near = spans.filter(({ to }) => to < lostRing);
	return near.length ? near : spans.toSorted((one, other) => one.to - other.to).slice(0, 1);
}
/** What a planet of a kind looks like if nothing else is known. */
const looks = new Map<string, Picture>();
const usual = (kind: string) => {
	let known = looks.get(kind);
	if (!known) looks.set(kind, known = pictureOf({ body_id: 0, kind: "planet", class: kind }));
	return known;
};
const white: Color = [1, 1, 1], frozen: Color = [.91, .96, 1], blue: Color = [.4, .71, 1];
/** Clouds over a sea, and the side of Earth with Africa and Europe, both on a planet with a radius of 1. */
const streaks = "M-.95-.12C-.6-.34-.4-.02-.08-.2S.3-.36.5-.24M-.5.42C-.2.24.1.5.4.36S.8.34.92.2M.05-.62C.25-.72.42-.6.62-.62";
const africa = "M.23-.94 .12-1.01 .29-.98 .43-.92 .26-.99 .44-.92 .59-.83 .73-.71 .83-.6 .93-.41 .98-.21 1.0-.01 .94-.23 .86-.06 .76-.21 .52-.27 .58-.09 .42 .01 .25-.28 .4 .01 .53-.0 .5 .13 .36 .3 .37 .47 .28 .6 .13 .73 .0 .75-.1 .53-.16 .26-.23 .13-.45 .14-.55-.01-.52-.19-.33-.39-.12-.4 .02-.28 .24-.31 .13-.38 .3-.49 .14-.54 .06-.38-.06-.52-.19-.5-.27-.39-.33-.51-.11-.65 .05-.7-.11-.7 .03-.83 .18-.8 .33-.83ZM-.07-.95-.24-.86-.44-.78-.31-.89-.13-.96Z";
/** Lava and what is fresh, as lines on a planet with a radius of 1, and vents by their place and size. */
const veins = ["M-1-.25-.62-.3-.45-.02-.1-.08.08.24.45.2.62.5 1 .55M-.45-.02-.55.4-.3.62-.32 1M.08.24-.02.6", "M-.35-1-.2-.62.1-.55.22-.2.6-.28 1-.2M.22-.2.45.2M.1-.55.4-.9M-.62-.3-.75-.7M.45.2.85.1"] as const;
/** The cracks of a cold world with lava. */
const short = ["M-.42-.3-.24-.08-.28.14-.1.3", "M.2-.42.34-.24.3-.06"] as const;
const spots = [[-.35, -.3, .13], [.25, .1, .16], [-.1, .55, .1], [.5, -.4, .09]];
/** As the eye sees light that is given as energy. */
const lightOfHot = (light: Color) => light.map(part => Math.max(0, part) ** .45) as unknown as Color;

/**
 * A planet at a place in a drawing, either by its kind or as the orrery shows it. `sun` is the direction of the
 * light, in degrees clockwise from the right. Small ones leave out what nobody could see.
 */
export function Planet({ kind, look, rings, radius, x = 0, y = 0, r, sun = 215 }: Partial<Picture> & { kind?: string | null; x?: number; y?: number; r: number; sun?: number }) {
	const id = useId();
	const { surface: ground, base, second, detail, air, clouds, sky, fresh, heat, world, seed } = look ?? usual(kind ?? "").look;
	const angle = sun * Math.PI / 180;
	const [fx, fy] = [.5 + .36 * Math.cos(angle), .5 + .36 * Math.sin(angle)];
	const wet = !!world, ices = Math.min(1, Math.max(0, 1 - (world?.ice ?? 1))), bare = wet ? blend(blend(base, blue, .3), frozen, ices * .55) : blend(base, second, .4), middle = sky ? blend(bare, sky.haze, sky.cover) : bare;
	const spans = drawnRings({ rings, radius });
	const by = Math.min(1, (widestRing - 1) / (Math.max(1, ...spans.map(({ to }) => to)) - 1)) || 1, strands = r < 12 ? 6 : 12;
	const drawn = spans.map(({ ring, from, to }) => ({ from: r * (1 + (from - 1) * by), to: r * (1 + (to - 1) * by), colors: shorten(ringStrip(ring), strands) }));
	// Air hides these too.
	const shown = 1 - (sky?.cover ?? 0);
	const flat = .25, half = (front: boolean) => drawn.length > 0 && <g transform="rotate(-18)" opacity={front ? 1 : .65}>{drawn.map(({ from, to }, ring) => {
		const sweep = front ? 0 : 1;
		return <path key={ring} fill={`url(#${id}ring${ring})`} d={`M${-to} 0A${to} ${to * flat} 0 0 ${sweep} ${to} 0H${from}A${from} ${from * flat} 0 0 ${1 - sweep} ${-from} 0Z`} />;
	})}</g>;
	const storm = r > 9 ? clouds?.storms.toSorted((one, other) => other.wide - one.wide)[0] : undefined;
	return <g transform={`translate(${x} ${y})`}>
		<defs>
			{clouds ? <linearGradient id={`${id}light`} gradientUnits="userSpaceOnUse" x1="0" y1={r} x2="0" y2={-r}>{shorten(giantStrip({ clouds, seed }), r < 12 ? 10 : 22).map(([red, green, blue], band, { length }) =>
				<stop key={band} offset={(band + .5) / length} stopColor={css([red, green, blue])} />)}</linearGradient>
				: <radialGradient id={`${id}light`} cx={fx} cy={fy} r=".72" fx={fx} fy={fy}>
					<stop offset="0" stopColor={css(blend(middle, white, .45))} /><stop offset=".38" stopColor={css(middle)} /><stop offset="1" stopColor={css(middle, .22)} />
				</radialGradient>}
			{clouds && <radialGradient id={`${id}shine`} cx={fx} cy={fy} r=".5"><stop offset="0" stopColor="#fff" stopOpacity=".28" /><stop offset="1" stopColor="#fff" stopOpacity="0" /></radialGradient>}
			<radialGradient id={`${id}night`} cx={fx} cy={fy} r=".9"><stop offset=".45" stopColor="#000" stopOpacity="0" /><stop offset="1" stopColor="#000" stopOpacity=".82" /></radialGradient>
			{/* Lines end before the dark edge, where they would look as if they were beside the planet. */}
			{fresh && fresh.kind !== "vents" && <radialGradient id={`${id}lines`} gradientUnits="userSpaceOnUse" cx="0" cy="0" r="1">{[[.7, 1], [.97, 0]].map(([at, much]) =>
				<stop key={at} offset={at} stopColor={css(fresh.kind === "lava" ? lightOfHot(fresh.color) : fresh.color)} stopOpacity={much} />)}</radialGradient>}
			<clipPath id={`${id}disk`}><circle r={r} /></clipPath>
			{drawn.map(({ from, to, colors }, ring) => <radialGradient key={ring} id={`${id}ring${ring}`} gradientUnits="userSpaceOnUse" cx="0" cy="0" r={to} gradientTransform={`scale(1 ${flat})`}>{colors.map(([red, green, blue, dense], strand) =>
				// A thin one would be lost in a small picture.
				<stop key={strand} offset={(from + (to - from) * (strand + .5) / strands) / to} stopColor={css([red, green, blue])} stopOpacity={(dense ** .7).toFixed(3)} />)}</radialGradient>)}
		</defs>
		{half(false)}
		{clouds ? <><circle r={r} fill={`url(#${id}light)`} transform="rotate(-18)" />
			{storm && <ellipse transform="rotate(-18)" cx={r * .3} cy={-r * Math.sin(storm.latitude * Math.PI / 180)} rx={r * storm.wide} ry={r * storm.high} fill={css(storm.color)} stroke={css(storm.edge)} strokeWidth={r * .015} />}
			<circle r={r} fill={`url(#${id}shine)`} /><circle r={r} fill={`url(#${id}night)`} /></>
			: <circle r={r} fill={`url(#${id}light)`} />}
		{r > 6 && !clouds && <g clipPath={`url(#${id}disk)`}>
			<path transform={`scale(${r})`} fill={css(world ? blend(second, detail, world.dry) : ground === surface.cloud ? second : detail)} opacity={ground === surface.land ? .9 * shown : ground === surface.water ? 0 : .4 * (1 - (sky?.cover ?? 0))}
				d={world?.earth ? africa : "M-.95-.3C-.7-.62-.35-.5-.22-.3-.05-.08-.38.02-.42.2-.5.42-.72.3-.85.12ZM.1-.72C.35-.85.62-.6.7-.4.55-.2.3-.32.14-.42 0-.52-.02-.66.1-.72ZM.12.18C.4.02.72.16.68.4.6.7.3.86.14.7 0 .52-.06.3.12.18Z"} />
			{sky && <g transform="rotate(-18)" fill="none">{sky.cover > .3 && [[-.42, .16], [.08, .24], [.5, .13]].map(([y, wide]) =>
				<path key={y} d={`M${-r} ${y! * r}Q${-r * .3} ${(y! - .14) * r} 0 ${y! * r}T${r} ${y! * r}`} stroke={css(sky.other)} strokeWidth={wide! * r} opacity={(sky.stir * sky.cover * .4).toFixed(2)} />)}
				<circle r={r} stroke={css(sky.rim)} strokeWidth={r * (.08 + .2 * sky.dense)} opacity={(.3 + .4 * sky.dense).toFixed(2)} /></g>}
			{world && <>
				{ices > 0 && [-1, 1].map(end => <ellipse key={end} cy={end * r} rx={r * Math.min(1.1, Math.sqrt(ices * (2 - Math.min(1, ices))) * 1.15)} ry={r * ices * 1.1} fill={css(frozen)} opacity={.88 * shown} />)}
				<path transform={`scale(${r}) rotate(-14)`} d={streaks} fill="none" stroke="#fff" strokeLinecap="round" strokeWidth={.04 + .09 * world.cloud} opacity={(.9 * world.cloud * shown).toFixed(2)} />
			</>}
			{fresh && (fresh.kind === "flow" || fresh.kind === "frost") && <path transform={`scale(${r})`} fill="none" stroke={`url(#${id}lines)`} strokeWidth={fresh.kind === "flow" ? .16 : .07} strokeLinecap="round" opacity={(.4 + .5 * fresh.much) * shown} d={veins[1]} />}
			{fresh?.kind === "scars" && <path transform={`scale(${r})`} fill="none" stroke={`url(#${id}lines)`} strokeWidth=".035" opacity=".75" d={veins.join("")} />}
			<circle r={r} fill={`url(#${id}night)`} />
			{heat && <circle r={r} fill={css(lightOfHot(heat.color))} opacity={(heat.much ** .6 * .8 * Math.max(.5, shown)).toFixed(2)} />}
			{fresh?.kind === "vents" && spots.map(([x, y, wide]) => <g key={x} transform={`translate(${x! * r} ${y! * r})`} opacity={shown}><circle r={wide! * r} fill="#1c1512" opacity=".8" /><circle r={wide! * r * .4} fill={css(lightOfHot(fresh.color))} /></g>)}
			{fresh?.kind === "lava" && <g transform={`rotate(${Math.round(seed * 360)}) scale(${r})`} fill="none" stroke={`url(#${id}lines)`} strokeLinejoin="round" opacity={shown}>
				{lavaField(fresh.much) < .5 ? <path d={fresh.much > .05 ? short.join("") : short[0]} strokeWidth={.05 + .15 * fresh.much} />
					: <><path d={veins[0]} strokeWidth={.045 + .03 * fresh.much} />{fresh.much > .5 && <path d={veins[1]} strokeWidth={.02 + .03 * fresh.much} />}</>}</g>}
		</g>}
		{half(true)}
	</g>;
}

/** What orbits: a planet by its `kind`, or another star by its class. */
export type ArtPlanet = { label?: string; picture?: Picture } & ({ kind: string | null | undefined; star?: undefined } | { star: StarClass | (string & {}); kind?: undefined });

/**
 * A star and its planets on tilted orbits, as artwork for a hero. It shows the kinds and the order of
 * the planets, but no distances and no positions. For those, use the system map.
 */
export function SystemArt({ name, star = "G", planets, children }: { name: string; star?: StarClass | (string & {}) | null; planets: readonly ArtPlanet[]; children?: ReactNode }) {
	const placed = useMemo(() => {
		const roll = dice(name);
		let turn = roll() * 360;
		return planets.slice(0, 8).map((planet, index) => {
			// The golden angle keeps neighbors apart.
			turn += 137.5 + roll() * 24;
			const angle = turn * Math.PI / 180;
			const rx = 138 + index * (560 / Math.max(5, Math.min(8, planets.length)));
			const near = Math.sin(angle);
			const giant = planet.star || planet.kind?.toLowerCase().includes("giant");
			// The far left is where a hero has its title.
			const across = rx * Math.cos(angle);
			return { ...planet, rx, ry: rx * .3, x: across < -300 ? -across : across, y: rx * .3 * near, r: (giant ? 23 : 11 + roll() * 5) * (1 + .28 * near), front: near > 0 };
		});
	}, [name, planets]);
	const orbits = (front: boolean) => placed.map(({ rx, ry }) => <path key={rx} d={`M${-rx} 0A${rx} ${ry} 0 0 ${front ? 0 : 1} ${rx} 0`} opacity={front ? .5 : .22} />);
	const bodies = (front: boolean) => placed.filter(planet => planet.front === front).map(({ kind, star, picture, x, y, r, rx, label }) => <g key={rx}>
		{star ? <Star type={star} x={x} y={y} r={r} /> : <Planet kind={kind} {...picture} x={x} y={y} r={r} sun={Math.atan2(-y, -x) * 180 / Math.PI} />}
		{label && <text x={x} y={y + r + 20} transform={`rotate(12 ${x} ${y})`} textAnchor="middle" fill="var(--soft)" fontSize="15" fontFamily="var(--font)">{label}</text>}
	</g>);
	return <svg viewBox="-590 -300 1040 600" preserveAspectRatio="xMidYMid slice" aria-hidden="true">
		<g transform="rotate(-12)">
			<g fill="none" stroke="var(--accent-strong)" strokeWidth="1.2">{orbits(false)}</g>
			{bodies(false)}
			<Star type={star} r={58} glow={5.2} />
			<g fill="none" stroke="var(--accent-strong)" strokeWidth="1.2">{orbits(true)}</g>
			{bodies(true)}
		</g>
		{children}
	</svg>;
}

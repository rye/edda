import { useId, useMemo, type ReactNode } from "react";
import { css, pictureOf, surface, type Color, type Picture } from "../orrery/looks";
import { blend, giantStrip, ringStrip, shorten } from "../orrery/profiles";

/** The same numbers for the same name, so that a place always looks the same. */
function dice(name: string) {
	let state = 2166136261;
	for (const letter of name) state = Math.imul(state ^ letter.codePointAt(0)!, 16777619);
	return () => {
		state = state + 0x6d2b79f5 | 0;
		let value = Math.imul(state ^ state >>> 15, 1 | state);
		value = value + Math.imul(value ^ value >>> 7, 61 | value) ^ value;
		return ((value ^ value >>> 14) >>> 0) / 4294967296;
	};
}

/** Stars behind everything else. */
export function StarField({ seed = "", className }: { seed?: string; className?: string }) {
	const layers = useMemo(() => {
		const roll = dice(seed);
		return [[190, 1.1, .4], [60, 1.8, .7], [16, 2.8, .95]].map(([count, width, opacity]) => ({
			width, opacity, d: Array.from({ length: count }, () => `M${(roll() * 1600).toFixed(1)} ${(roll() * 700).toFixed(1)}h.01`).join(""),
		}));
	}, [seed]);
	return <svg className={className} viewBox="0 0 1600 700" preserveAspectRatio="xMidYMid slice" aria-hidden="true" fill="none" stroke="#fff3e2" strokeLinecap="round">
		{layers.map(layer => <path key={layer.width} {...{ d: layer.d, strokeWidth: layer.width, opacity: layer.opacity }} />)}
	</svg>;
}

/** The color of a star by the letter of its class. W is a Wolf-Rayet star, C and S are cool giants, N is a neutron star and H a black hole. */
export const starColors = { O: "#9db8ff", B: "#b6caff", A: "#dbe5ff", F: "#fff6e8", G: "#ffe4a8", K: "#ffb765", M: "#ff8552", L: "#e0573a", T: "#b0456b", Y: "#7a4a86", D: "#eef4ff", N: "#a9d4ff", W: "#8fb0ff", C: "#ff6a3d", S: "#ff7d4a", H: "#ffb870" } as const;
export type StarClass = keyof typeof starColors;
/** The letter for any class in the galaxy vocabulary, such as `K_giant`, `DAB` or `black_hole`. An unknown one looks like the Sun. */
export function starClass(type: string | null | undefined): StarClass {
	const name = type ?? "";
	if (/black_?hole/i.test(name)) return "H";
	if (/^neutron/i.test(name)) return "N";
	if (/^TTS|^T.?Tauri/i.test(name)) return "K";
	if (/^AeBe|^Herbig/i.test(name)) return "A";
	if (/^MS/.test(name)) return "S";
	// Every other name in lower case is no star class, such as "nebula".
	return /^[A-Z](?![a-z])/.test(name) && name[0] in starColors ? name[0] as StarClass : "G";
}

/** How far the rings of a small picture reach, in radii of the planet. Wider ones are drawn closer, all by as much, and one that is far from the others is left out. */
const widestRing = 2.4, lostRing = 12;
/** What a planet of a kind looks like if nothing else is known. */
const looks = new Map<string, Picture>();
const usual = (kind: string) => {
	let known = looks.get(kind);
	if (!known) looks.set(kind, known = pictureOf({ body_id: 0, kind: "planet", class: kind }));
	return known;
};
const white: Color = [1, 1, 1];
/** Lava and what is fresh, as lines on a planet with a radius of 1, and vents by their place and size. */
const veins = ["M-1-.25-.62-.3-.45-.02-.1-.08.08.24.45.2.62.5 1 .55M-.45-.02-.55.4-.3.62-.32 1M.08.24-.02.6", "M-.35-1-.2-.62.1-.55.22-.2.6-.28 1-.2M.22-.2.45.2M.1-.55.4-.9M-.62-.3-.75-.7M.45.2.85.1"] as const;
const spots = [[-.35, -.3, .13], [.25, .1, .16], [-.1, .55, .1], [.5, -.4, .09]];
/** As the eye sees light that is given as energy. */
const lightOfHot = (light: Color) => light.map(part => Math.max(0, part) ** .45) as unknown as Color;

/**
 * A planet at a place in a drawing, either by its kind or as the orrery shows it. `sun` is the direction of the
 * light, in degrees clockwise from the right. Small ones leave out what nobody could see.
 */
export function Planet({ kind, look, rings = [], radius, x = 0, y = 0, r, sun = 215 }: Partial<Picture> & { kind?: string | null; x?: number; y?: number; r: number; sun?: number }) {
	const id = useId();
	const { surface: ground, base, second, detail, air, clouds, sky, fresh, heat, seed } = look ?? usual(kind ?? "").look;
	const angle = sun * Math.PI / 180;
	const [fx, fy] = [.5 + .36 * Math.cos(angle), .5 + .36 * Math.sin(angle)];
	const wet = ground === surface.land || ground === surface.water, bare = wet ? blend(base, air, .3) : blend(base, second, .4), middle = sky ? blend(bare, sky.haze, sky.cover) : bare;
	const spans = rings.map(ring => ({ ring, from: ring.from / radius!, to: ring.to / radius! })).filter(({ to }) => to < lostRing);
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
			<path transform={`scale(${r})`} fill={css(wet || ground === surface.cloud ? second : detail)} opacity={ground === surface.land ? .8 : ground === surface.water ? .3 : .4 * (1 - (sky?.cover ?? 0))}
				d="M-.95-.3C-.7-.62-.35-.5-.22-.3-.05-.08-.38.02-.42.2-.5.42-.72.3-.85.12ZM.1-.72C.35-.85.62-.6.7-.4.55-.2.3-.32.14-.42 0-.52-.02-.66.1-.72ZM.12.18C.4.02.72.16.68.4.6.7.3.86.14.7 0 .52-.06.3.12.18Z" />
			{sky && <g transform="rotate(-18)" fill="none">{sky.cover > .3 && [[-.42, .16], [.08, .24], [.5, .13]].map(([y, wide]) =>
				<path key={y} d={`M${-r} ${y! * r}Q${-r * .3} ${(y! - .14) * r} 0 ${y! * r}T${r} ${y! * r}`} stroke={css(sky.other)} strokeWidth={wide! * r} opacity={(sky.stir * sky.cover * .4).toFixed(2)} />)}
				<circle r={r} stroke={css(sky.rim)} strokeWidth={r * (.08 + .2 * sky.dense)} opacity={(.3 + .4 * sky.dense).toFixed(2)} /></g>}
			{wet && <><ellipse cy={-r * .97} rx={r * .5} ry={r * .16} fill="#eef8ff" opacity=".85" /><ellipse cy={r * .98} rx={r * .42} ry={r * .13} fill="#eef8ff" opacity=".8" /></>}
			{fresh && (fresh.kind === "flow" || fresh.kind === "frost") && <path transform={`scale(${r})`} fill="none" stroke={css(fresh.color)} strokeWidth={fresh.kind === "flow" ? .16 : .07} strokeLinecap="round" opacity={(.4 + .5 * fresh.much) * shown} d={veins[1]} />}
			<circle r={r} fill={`url(#${id}night)`} />
			{heat && <circle r={r} fill={css(lightOfHot(heat.color))} opacity={(heat.much ** .6 * .8 * Math.max(.5, shown)).toFixed(2)} />}
			{fresh?.kind === "vents" && spots.map(([x, y, wide]) => <g key={x} transform={`translate(${x! * r} ${y! * r})`} opacity={shown}><circle r={wide! * r} fill="#1c1512" opacity=".8" /><circle r={wide! * r * .4} fill={css(lightOfHot(fresh.color))} /></g>)}
			{fresh?.kind === "lava" && <g transform={`rotate(${Math.round(seed * 360)}) scale(${r})`} fill="none" stroke={css(lightOfHot(fresh.color))} strokeLinejoin="round" opacity={shown}>
				<path d={veins[0]} strokeWidth={.045 + .03 * fresh.much} />{fresh.much > .5 && <path d={veins[1]} strokeWidth={.02 + .03 * fresh.much} />}</g>}
		</g>}
		{half(true)}
	</g>;
}

/** A star with its glow, at a place in a drawing. */
export function Star({ type = "G", x = 0, y = 0, r, glow = 3.4 }: { type?: StarClass | (string & {}) | null; x?: number; y?: number; r: number; glow?: number }) {
	const id = useId();
	const letter = starClass(type), color = starColors[letter];
	return <g transform={`translate(${x} ${y})`}>
		<defs>
			<radialGradient id={`${id}glow`}><stop offset="0" stopColor={color} stopOpacity=".6" /><stop offset=".3" stopColor={color} stopOpacity=".22" /><stop offset="1" stopColor={color} stopOpacity="0" /></radialGradient>
			<radialGradient id={`${id}disk`}><stop offset="0" stopColor="#fff" /><stop offset=".5" stopColor="#fffaf0" /><stop offset=".86" stopColor={color} /><stop offset="1" stopColor={color} stopOpacity=".85" /></radialGradient>
		</defs>
		<circle r={r * glow} fill={`url(#${id}glow)`} />{letter === "H" ? <circle r={r * .8} fill="#000" stroke={color} strokeWidth={r * .12} /> : <circle r={r} fill={`url(#${id}disk)`} />}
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

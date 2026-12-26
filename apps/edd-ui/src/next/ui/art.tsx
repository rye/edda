import { useId, useMemo, type ReactNode } from "react";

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

interface Look { light: string; base: string; dark: string; bands?: string; ring?: boolean; cap?: string; land?: string }

/** How each kind of planet looks, at any size. For the names that the API and the journal use, see `planetLook`. */
export const planetLooks = {
	earthlike_world: { light: "#9fd8ff", base: "#2f7fc4", dark: "#0a2742", land: "#4f9a57", cap: "#eef8ff" },
	water_world: { light: "#a4e2f7", base: "#2b86b8", dark: "#07273a", cap: "#e4f5fb" },
	ammonia_world: { light: "#f2d3a0", base: "#a9743f", dark: "#331d10", land: "#c99455" },
	high_metal_content_world: { light: "#d9b99a", base: "#8c6549", dark: "#291b13", land: "#6f4d37" },
	metal_rich_body: { light: "#e8d4c2", base: "#94796a", dark: "#2a201c", land: "#b59884" },
	rocky_body: { light: "#d3c4b4", base: "#85776a", dark: "#25201b", land: "#6d6055" },
	rocky_ice_world: { light: "#e1ebee", base: "#93a5aa", dark: "#263033", land: "#7a8c91" },
	icy_body: { light: "#ffffff", base: "#a9c4d2", dark: "#2b3d47", land: "#cfe1ea" },
	gas_giant: { light: "#ffe0b0", base: "#c98b4e", dark: "#3d2110", bands: "#8f5a2c", ring: true },
	class_i_gas_giant: { light: "#f5dcb4", base: "#b98a5a", dark: "#33200f", bands: "#e3c08c" },
	class_ii_gas_giant: { light: "#f7f3ea", base: "#bdb7a8", dark: "#35322b", bands: "#938c7d" },
	class_iii_gas_giant: { light: "#b7d3ff", base: "#4a7ac9", dark: "#0f2145", bands: "#335a9c" },
	class_iv_gas_giant: { light: "#d3b7a4", base: "#6d4a3e", dark: "#1c100d", bands: "#3f2822" },
	class_v_gas_giant: { light: "#d9dde4", base: "#7c8593", dark: "#1b1f26", bands: "#a9b2bf" },
	water_giant: { light: "#b9f0ec", base: "#3a9aa3", dark: "#08292e", bands: "#23727c" },
	water_giant_with_life: { light: "#c4f5d6", base: "#38a287", dark: "#072b24", bands: "#1f7461" },
	gas_giant_with_water_life: { light: "#d6f3d2", base: "#6aa876", dark: "#152c1b", bands: "#447a52" },
	gas_giant_with_ammonia_life: { light: "#fbe3a6", base: "#b99a3f", dark: "#31260b", bands: "#87692a" },
	helium_gas_giant: { light: "#fff4e6", base: "#d8b9a0", dark: "#40302a", bands: "#b08f78" },
	helium_rich_gas_giant: { light: "#fdf0d2", base: "#c9ac74", dark: "#3d3019", bands: "#a2854d", ring: true },
} satisfies Record<string, Look>;
export type PlanetKind = keyof typeof planetLooks;
/** For a kind that nobody has drawn yet, or that is unknown. */
const plainLook: Look = { light: "#c9c4bd", base: "#7d7770", dark: "#23201d" };

/** The names of a kind in the galaxy vocabulary and in the journal, in the order to try them. */
const planetNames: [RegExp, PlanetKind][] = [
	[/earth_?like/, "earthlike_world"], [/water_giant.*life/, "water_giant_with_life"], [/water_giant/, "water_giant"],
	[/giant.*water.*life/, "gas_giant_with_water_life"], [/giant.*ammonia.*life/, "gas_giant_with_ammonia_life"],
	[/water_world/, "water_world"], [/ammonia_world/, "ammonia_world"], [/high_metal/, "high_metal_content_world"], [/metal_rich/, "metal_rich_body"],
	[/rocky_ice/, "rocky_ice_world"], [/^rocky/, "rocky_body"], [/^icy/, "icy_body"], [/helium_rich/, "helium_rich_gas_giant"], [/helium/, "helium_gas_giant"],
	[/class_(?:iii|3)/, "class_iii_gas_giant"], [/class_(?:ii|2)/, "class_ii_gas_giant"], [/class_(?:iv|4)/, "class_iv_gas_giant"],
	[/class_(?:i|1)(?:_|$)/, "class_i_gas_giant"], [/class_(?:v|5)/, "class_v_gas_giant"], [/giant/, "gas_giant"],
];
/** The look of a planet class by any of its names, such as `gas_giant_class_3` or "Class III gas giant". */
export function planetLook(kind: string | null | undefined): Look {
	const name = (kind ?? "").toLowerCase().replace(/[^a-z0-9]+/g, "_");
	const known = name in planetLooks ? name as PlanetKind : planetNames.find(([pattern]) => pattern.test(name))?.[1];
	return known ? planetLooks[known] : plainLook;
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

/**
 * A planet at a place in a drawing. `sun` is the direction of the light, in degrees clockwise from the right.
 * Its colors are the same in every size, and small ones leave out what nobody could see.
 */
export function Planet({ kind, x = 0, y = 0, r, sun = 215, ring }: { kind: PlanetKind | (string & {}) | null | undefined; x?: number; y?: number; r: number; sun?: number; ring?: boolean }) {
	const id = useId();
	const look = planetLook(kind);
	const angle = sun * Math.PI / 180;
	const [fx, fy] = [.5 + .36 * Math.cos(angle), .5 + .36 * Math.sin(angle)];
	const rings = ring ?? look.ring;
	const half = (front: boolean) => <path d={`M${-r * 2.05} 0A${r * 2.05} ${r * .52} 0 0 ${front ? 0 : 1} ${r * 2.05} 0`} fill="none" stroke={look.light} strokeWidth={r * .34} opacity={front ? .62 : .32} />;
	return <g transform={`translate(${x} ${y})`}>
		<defs>
			<radialGradient id={`${id}light`} cx={fx} cy={fy} r=".72" fx={fx} fy={fy}>
				<stop offset="0" stopColor={look.light} /><stop offset=".38" stopColor={look.base} /><stop offset="1" stopColor={look.dark} />
			</radialGradient>
			<radialGradient id={`${id}night`} cx={fx} cy={fy} r=".9"><stop offset=".45" stopColor="#000" stopOpacity="0" /><stop offset="1" stopColor="#000" stopOpacity=".82" /></radialGradient>
			<clipPath id={`${id}disk`}><circle r={r} /></clipPath>
		</defs>
		{rings && <g transform="rotate(-18)">{half(false)}</g>}
		<circle r={r} fill={`url(#${id}light)`} />
		{r > 6 && <g clipPath={`url(#${id}disk)`}>
			{look.bands && <g transform="rotate(-18)" fill={look.bands} opacity=".55">
				{[[-.72, .12], [-.34, .2], [.08, .1], [.38, .24], [.8, .1]].map(([top, height]) => <rect key={top} x={-r * 1.1} y={top * r} width={r * 2.2} height={height * r} rx={height * r / 2} />)}
			</g>}
			{look.land && <path transform={`scale(${r})`} fill={look.land} opacity=".7"
				d="M-.95-.3C-.7-.62-.35-.5-.22-.3-.05-.08-.38.02-.42.2-.5.42-.72.3-.85.12ZM.1-.72C.35-.85.62-.6.7-.4.55-.2.3-.32.14-.42 0-.52-.02-.66.1-.72ZM.12.18C.4.02.72.16.68.4.6.7.3.86.14.7 0 .52-.06.3.12.18Z" />}
			{look.cap && <><ellipse cy={-r * .97} rx={r * .5} ry={r * .16} fill={look.cap} opacity=".85" /><ellipse cy={r * .98} rx={r * .42} ry={r * .13} fill={look.cap} opacity=".8" /></>}
			<circle r={r} fill={`url(#${id}night)`} />
		</g>}
		{rings && <g transform="rotate(-18)">{half(true)}</g>}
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
export type ArtPlanet = { label?: string; ring?: boolean } & ({ kind: PlanetKind | (string & {}) | null | undefined; star?: undefined } | { star: StarClass | (string & {}); kind?: undefined });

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
	const bodies = (front: boolean) => placed.filter(planet => planet.front === front).map(({ kind, star, ring, x, y, r, rx, label }) => <g key={rx}>
		{star ? <Star type={star} x={x} y={y} r={r} /> : <Planet kind={kind} x={x} y={y} r={r} ring={ring} sun={Math.atan2(-y, -x) * 180 / Math.PI} />}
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

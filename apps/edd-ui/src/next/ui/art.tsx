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

/** How each kind of planet looks, at any size. The keys are the kinds that the API names. */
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
	class_iii_gas_giant: { light: "#b7d3ff", base: "#4a7ac9", dark: "#0f2145", bands: "#335a9c" },
	helium_rich_gas_giant: { light: "#fdf0d2", base: "#c9ac74", dark: "#3d3019", bands: "#a2854d", ring: true },
} satisfies Record<string, Look>;
export type PlanetKind = keyof typeof planetLooks;

/** The color of a star by the first letter of its class. */
export const starColors = { O: "#9db8ff", B: "#b6caff", A: "#dbe5ff", F: "#fff6e8", G: "#ffe4a8", K: "#ffb765", M: "#ff8552", L: "#e0573a", T: "#b0456b", Y: "#7a4a86", D: "#eef4ff", N: "#a9d4ff" } as const;
export type StarClass = keyof typeof starColors;

const looks: readonly (readonly [RegExp, PlanetKind])[] = [
	[/^earth/, "earthlike_world"], [/^water_giant|gas_giant_class_[23]|class_(?:ii|iii)_gas/, "class_iii_gas_giant"], [/^helium|gas_giant_class_4|class_iv_gas/, "helium_rich_gas_giant"], [/gas_giant/, "gas_giant"],
	[/^water/, "water_world"], [/^ammonia/, "ammonia_world"], [/^high_metal/, "high_metal_content_world"], [/^metal_rich/, "metal_rich_body"], [/^rocky_ice/, "rocky_ice_world"], [/^icy/, "icy_body"],
];
/** The look for a class of planet, as the galaxy's records name it or as the journal does. One that nobody stated looks like rock. */
export function planetLook(name?: string | null): PlanetKind {
	const plain = name?.toLowerCase().replace(/^sudarsky /, "").replaceAll(" ", "_") ?? "";
	return looks.find(([pattern]) => pattern.test(plain))?.[1] ?? "rocky_body";
}
/** The color for a class of star as the galaxy's records name it, such as "K_giant" or "neutron_star". */
export const starLook = (name?: string | null): StarClass => {
	if (!name) return "G";
	if (name.includes("black_hole")) return "Y";
	const first = name === "neutron_star" ? "N" : name === "TTS" || name === "S" || name === "MS" || name.startsWith("C") ? "M" : name === "AeBe" ? "A" : name.startsWith("W") ? "O" : name[0];
	return Object.hasOwn(starColors, first) ? first as StarClass : "G";
};

/**
 * A planet at a place in a drawing. `sun` is the direction of the light, in degrees clockwise from the right.
 * Its colors are the same in every size, and small ones leave out what nobody could see.
 */
export function Planet({ kind, x = 0, y = 0, r, sun = 215, ring }: { kind: PlanetKind; x?: number; y?: number; r: number; sun?: number; ring?: boolean }) {
	const id = useId();
	const look: Look = planetLooks[kind];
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
export function Star({ type = "G", x = 0, y = 0, r, glow = 3.4 }: { type?: StarClass; x?: number; y?: number; r: number; glow?: number }) {
	const id = useId();
	const color = starColors[type];
	return <g transform={`translate(${x} ${y})`}>
		<defs>
			<radialGradient id={`${id}glow`}><stop offset="0" stopColor={color} stopOpacity=".6" /><stop offset=".3" stopColor={color} stopOpacity=".22" /><stop offset="1" stopColor={color} stopOpacity="0" /></radialGradient>
			<radialGradient id={`${id}disk`}><stop offset="0" stopColor="#fff" /><stop offset=".5" stopColor="#fffaf0" /><stop offset=".86" stopColor={color} /><stop offset="1" stopColor={color} stopOpacity=".85" /></radialGradient>
		</defs>
		<circle r={r * glow} fill={`url(#${id}glow)`} /><circle r={r} fill={`url(#${id}disk)`} />
	</g>;
}

export interface ArtPlanet { kind: PlanetKind; label?: string }

/**
 * A star and its planets on tilted orbits, as artwork for a hero. It shows the kinds and the order of
 * the planets, but no distances and no positions. For those, use the system map.
 */
export function SystemArt({ name, star = "G", planets, children }: { name: string; star?: StarClass; planets: readonly ArtPlanet[]; children?: ReactNode }) {
	const placed = useMemo(() => {
		const roll = dice(name);
		let turn = roll() * 360;
		return planets.slice(0, 8).map((planet, index) => {
			// The golden angle keeps neighbors apart.
			turn += 137.5 + roll() * 24;
			const angle = turn * Math.PI / 180;
			const rx = 138 + index * (560 / Math.max(5, Math.min(8, planets.length)));
			const near = Math.sin(angle);
			const giant = planet.kind.endsWith("gas_giant");
			// The far left is where a hero has its title.
			const across = rx * Math.cos(angle);
			return { ...planet, rx, ry: rx * .3, x: across < -300 ? -across : across, y: rx * .3 * near, r: (giant ? 23 : 11 + roll() * 5) * (1 + .28 * near), front: near > 0 };
		});
	}, [name, planets]);
	const orbits = (front: boolean) => placed.map(({ rx, ry }) => <path key={rx} d={`M${-rx} 0A${rx} ${ry} 0 0 ${front ? 0 : 1} ${rx} 0`} opacity={front ? .5 : .22} />);
	const bodies = (front: boolean) => placed.filter(planet => planet.front === front).map(({ kind, x, y, r, rx, label }) => <g key={rx}>
		<Planet kind={kind} x={x} y={y} r={r} sun={Math.atan2(-y, -x) * 180 / Math.PI} />
		{label && <text x={x} y={y + r + 20} transform={`rotate(12 ${x} ${y})`} textAnchor="middle" fill="var(--soft)" fontSize="15" fontFamily="var(--font)">{label}</text>}
	</g>);
	return <svg viewBox="-520 -300 1040 600" preserveAspectRatio="xMidYMid slice" aria-hidden="true">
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

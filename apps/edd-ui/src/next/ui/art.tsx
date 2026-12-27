import { useId, useMemo } from "react";

/** The same numbers for the same name, so that a place always looks the same. */
export function dice(name: string) {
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

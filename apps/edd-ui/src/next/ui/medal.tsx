import { createElement, useId, type ReactNode } from "react";
import { classes } from "./classes";
import { lucide, type IconName } from "./icons/lucide";
import styles from "./medal.module.css";

export const medalTiers = ["Not earned", "Bronze", "Silver", "Gold", "Diamond"] as const;
export type MedalTier = 0 | 1 | 2 | 3 | 4;

/** Each tier adds points to the rim. */
function rim(tier: number) {
	const points = [12, 6, 8, 12, 16][tier];
	return Array.from({ length: points * 2 }, (_, index) => {
		const angle = Math.PI * index / points - Math.PI / 2, radius = index % 2 ? 42 : tier ? 48 : 43.5;
		return `${index ? "L" : "M"}${(radius * Math.cos(angle)).toFixed(1)} ${(radius * Math.sin(angle)).toFixed(1)}`;
	}).join("") + "Z";
}

/**
 * An award: in metal once it is earned, and a dim outline before that. `count` says how far it is, in
 * words, and `progress` is the share of the next tier.
 */
export function Medal({ icon, name, tier, count, progress }: { icon: IconName; name: string; /** Null if nobody knows. */ tier: MedalTier | null; count?: ReactNode; progress?: number | null }) {
	const id = useId(), metal = tier ?? 0;
	const emblem = lucide[icon].map(([tag, attributes], index) => createElement(tag, { key: index, ...attributes }));
	return <div className={classes(styles.medal, styles[`tier${metal}`])}>
		<svg viewBox="-50 -50 100 100" role="img" aria-label={tier === null ? "Unknown" : medalTiers[tier]} fill="none" stroke="currentColor" strokeLinecap="round" strokeLinejoin="round">
			<defs><radialGradient id={id} cy=".28" r=".8"><stop offset="0" stopColor="currentColor" stopOpacity=".5" /><stop offset="1" stopColor="currentColor" stopOpacity=".06" /></radialGradient></defs>
			<path d={rim(metal)} strokeWidth="1.5" strokeDasharray={tier ? undefined : "3 4"} fill={tier ? "currentColor" : "none"} fillOpacity=".9" />
			<circle r="36" fill={tier ? "var(--panel)" : "none"} strokeWidth="1.5" />
			{metal > 0 && <circle r="32" fill={`url(#${id})`} strokeWidth="1.2" />}
			<g transform="translate(-19 -19) scale(1.583)" strokeWidth="1.7">{emblem}</g>
		</svg>
		<strong>{name}</strong>
		{count && <span>{count}</span>}
		{/* Without progress the bar keeps its place, so that medals in a row line up. */}
		<div className={styles.bar} aria-hidden="true" hidden={progress == null}><i style={{ width: `${Math.min(1, Math.max(0, progress ?? 0)) * 100}%` }} /></div>
	</div>;
}

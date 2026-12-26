import { useId, type ReactNode } from "react";
import { classes } from "./classes";
import styles from "./panel.module.css";

/**
 * One subject, on its own surface. Don't nest them. `solid` puts the title on a bar, for pages with many
 * numbers. `blue` is such a bar for shields, and for whatever comes second to the accent.
 */
export function Panel({ title, note, actions, look = "calm", className, children }: {
	look?: "calm" | "solid" | "blue"; title?: ReactNode; note?: ReactNode; actions?: ReactNode; className?: string; children?: ReactNode;
}) {
	const id = useId();
	return <section className={classes(styles.panel, look !== "calm" && styles.solid, look === "blue" && styles.blue, className)} aria-labelledby={title ? id : undefined}>
		{(title || actions || note) && <header className={styles.head}>
			{title && <h2 id={id}>{title}</h2>}
			{actions && <div>{actions}</div>}
			{note && <p>{note}</p>}
		</header>}
		{children}
	</section>;
}

/** Equal columns, as many as fit when each is at least `min` wide. */
export const Grid = ({ min = "20rem", className, children }: { min?: string; className?: string; children: ReactNode }) =>
	<div className={classes(styles.grid, className)} style={{ gridTemplateColumns: `repeat(auto-fit, minmax(min(100%, ${min}), 1fr))` }}>{children}</div>;

export type Fact = [label: string, value: ReactNode];
/** Says "Unknown" for a value that is missing, and never 0. */
export const known = (value: ReactNode, unknown = "Unknown") => value == null || value === "" ? <span className={styles.unknown}>{unknown}</span> : value;

/** Labels with their values. */
export const Facts = ({ facts, min = "9rem" }: { facts: readonly Fact[]; min?: string }) =>
	<dl className={styles.facts} style={{ gridTemplateColumns: `repeat(auto-fill, minmax(min(100%, ${min}), 1fr))` }}>
		{facts.map(([label, value]) => <div key={label}><dt>{label}</dt><dd>{known(value)}</dd></div>)}
	</dl>;

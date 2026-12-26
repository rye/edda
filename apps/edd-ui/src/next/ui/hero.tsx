import type { ReactNode } from "react";
import { StarField } from "./art";
import { classes } from "./classes";
import styles from "./hero.module.css";

/**
 * The top of a page: its one large title, over a night sky. It spans the window, so it has to be a
 * direct child of the page. `art` is a drawing at the right, `strip` a row of stats below, and `tabs`
 * the page's parts at the bottom edge. `instead` is a view that takes the place of everything above the
 * tabs, and exactly as much room, so that the tabs stay where they are. It needs a title of its own.
 */
export function Hero({ eyebrow, title, lede, actions, art, strip, tabs, instead, size = "large", seed }: {
	eyebrow?: ReactNode; title: ReactNode; lede?: ReactNode; actions?: ReactNode; art?: ReactNode; strip?: ReactNode; tabs?: ReactNode; instead?: ReactNode;
	size?: "large" | "small"; /** Which sky. The same name gives the same stars. */ seed?: string;
}) {
	const hidden = instead ? { inert: true, "aria-hidden": true } : {};
	return <header className={classes(styles.hero, styles[size], instead ? styles.replaced : undefined)}>
		<StarField className={styles.stars} seed={seed ?? (typeof title === "string" ? title : "")} />
		{art && <div className={styles.art}>{art}</div>}
		<div className={styles.inner} {...hidden}>
			{eyebrow && <div className={styles.eyebrow}>{eyebrow}</div>}
			<h1>{title}</h1>
			{lede && <div className={styles.lede}>{lede}</div>}
			{actions && <div className={styles.actions}>{actions}</div>}
		</div>
		{strip && <div className={styles.foot} {...hidden}><div className={styles.strip}>{strip}</div></div>}
		{instead && <div className={styles.instead}>{instead}</div>}
		{tabs && <div className={styles.foot}><div className={styles.tabs}>{tabs}</div></div>}
	</header>;
}

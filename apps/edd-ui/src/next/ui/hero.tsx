import type { ReactNode } from "react";
import { StarField } from "./art";
import { classes } from "./classes";
import styles from "./hero.module.css";

/**
 * The top of a page: its one large title, over a night sky. It spans the window, so it has to be a
 * direct child of the page. `art` is a drawing at the right, `strip` a row of stats below, and `tabs`
 * the page's parts at the bottom edge.
 */
export function Hero({ eyebrow, title, lede, actions, art, strip, tabs, size = "large", seed }: {
	eyebrow?: ReactNode; title: ReactNode; lede?: ReactNode; actions?: ReactNode; art?: ReactNode; strip?: ReactNode; tabs?: ReactNode;
	size?: "large" | "small"; /** Which sky. The same name gives the same stars. */ seed?: string;
}) {
	return <header className={classes(styles.hero, styles[size])}>
		<StarField className={styles.stars} seed={seed ?? (typeof title === "string" ? title : "")} />
		{art && <div className={styles.art}>{art}</div>}
		<div className={styles.inner}>
			{eyebrow && <div className={styles.eyebrow}>{eyebrow}</div>}
			<h1>{title}</h1>
			{lede && <div className={styles.lede}>{lede}</div>}
			{actions && <div className={styles.actions}>{actions}</div>}
		</div>
		{strip && <div className={styles.foot}><div className={styles.strip}>{strip}</div></div>}
		{tabs && <div className={styles.foot}><div className={styles.tabs}>{tabs}</div></div>}
	</header>;
}

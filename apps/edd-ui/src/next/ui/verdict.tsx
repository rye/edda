import { useId, type ReactNode } from "react";
import type { Tone } from "./badge";
import { classes } from "./classes";
import { Icon, type IconName } from "./icon";
import styles from "./verdict.module.css";

const icons: Record<Tone, IconName> = { quiet: "info", accent: "info", info: "info", ok: "check", warn: "warning", danger: "warning" };

/** The answer that a page gives first: large, with a sign whose shape says as much as its color. At most one per page. */
export function Verdict({ tone, icon = icons[tone], title, children, note }: {
	tone: Tone; icon?: IconName; title: ReactNode; /** One sentence below the title. */ note?: ReactNode; children?: ReactNode;
}) {
	const id = useId();
	return <section className={classes(styles.verdict, styles[tone])} data-tone={tone} aria-labelledby={id}>
		<header className={styles.headline}>
			<span className={styles.sign}><Icon name={icon} size="100%" /></span>
			<div><h2 id={id}>{title}</h2>{note && <p>{note}</p>}</div>
		</header>
		{children}
	</section>;
}

import type { ReactNode } from "react";
import styles from "./badge.module.css";
import { classes } from "./classes";
import { Icon, type IconName } from "./icon";

export type Tone = "quiet" | "accent" | "ok" | "warn" | "danger" | "info";

/** One word about something. The color only repeats what the word says. */
export const Badge = ({ tone = "quiet", icon, children }: { tone?: Tone; icon?: IconName; children: ReactNode }) =>
	<span className={classes(styles.badge, styles[tone])}>{icon && <Icon name={icon} />}{children}</span>;

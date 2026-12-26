import type { ReactNode } from "react";
import type { Tone } from "./badge";
import { Button } from "./button";
import { classes } from "./classes";
import { Icon, type IconName } from "./icon";
import styles from "./states.module.css";

/** Nothing to show. Say why, and what to do about it. */
export const Empty = ({ title, icon = "telescope", action, children }: { title: string; icon?: IconName; action?: ReactNode; children?: ReactNode }) =>
	<div className={styles.empty}><Icon name={icon} size="2.75rem" /><strong>{title}</strong>{children && <p>{children}</p>}{action}</div>;

/** Holds the place of what is still coming, `lines` high. */
export const Loading = ({ label = "Loading…", lines = 3 }: { label?: string; lines?: number }) =>
	<div className={styles.loading} role="status" aria-label={label}>{Array.from({ length: lines }, (_, line) => <i key={line} />)}</div>;

const icons: Record<Tone, IconName> = { quiet: "info", accent: "info", info: "info", ok: "check", warn: "warning", danger: "warning" };

/** A message across the page. `danger` interrupts a screen reader, the others wait. */
export const Notice = ({ tone = "info", action, children }: { tone?: Tone; action?: ReactNode; children: ReactNode }) =>
	<div className={classes(styles.notice, styles[tone])} role={tone === "danger" ? "alert" : "status"}>
		<Icon name={icons[tone]} size="1.35rem" /><div>{children}</div>{action}
	</div>;

/** Something could not be loaded. */
export const ErrorNotice = ({ children, retry }: { children: ReactNode; retry?: () => void }) =>
	<Notice tone="danger" action={retry && <Button icon="refresh-cw" onClick={retry}>Try again</Button>}>{children}</Notice>;

import { createLink } from "@tanstack/react-router";
import type { ComponentProps } from "react";
import { Icon, type IconName } from "./icon";
import styles from "./tile.module.css";

function Anchor({ icon, title, children, ...rest }: { icon?: IconName; title: string } & ComponentProps<"a">) {
	return <a {...rest} className={styles.tile}>
		<header>{icon && <Icon name={icon} size="1.5rem" />}<span>{title}</span><Icon name="chevron-right" /></header>
		<div className={styles.body}>{children}</div>
	</a>;
}
/** A subject with its most important facts, as one large link to the page about it. */
export const Tile = createLink(Anchor);

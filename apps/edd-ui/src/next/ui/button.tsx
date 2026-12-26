import { createLink } from "@tanstack/react-router";
import type { ComponentProps } from "react";
import styles from "./button.module.css";
import { classes } from "./classes";
import { Icon, type IconName } from "./icon";

interface Look {
	/** At most one primary button per view. */
	look?: "primary" | "plain" | "quiet";
	icon?: IconName;
}

const look = ({ look = "plain", children }: Look & { children?: unknown }, className?: string) =>
	classes(styles.button, look !== "plain" && styles[look], children == null && styles.square, className);

/** Without children, it needs an `aria-label`. */
export function Button({ look: variant, icon, className, children, type = "button", ...rest }: Look & ComponentProps<"button">) {
	return <button type={type} className={look({ look: variant, children }, className)} {...rest}>{icon && <Icon name={icon} />}{children}</button>;
}

function Anchor({ look: variant, icon, className, children, ...rest }: Look & ComponentProps<"a">) {
	return <a className={look({ look: variant, children }, className)} {...rest}>{icon && <Icon name={icon} />}{children}</a>;
}

/** A link to a page that looks like a button. It takes what the router's `Link` takes. */
export const ButtonLink = createLink(Anchor);

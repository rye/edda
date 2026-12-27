import { Link } from "@tanstack/react-router";
import { useEffect, useState } from "react";
import { classes } from "./classes";
import styles from "./copy.module.css";
import { Icon } from "./icon";

/** Copies text, such as a system name for the game's galaxy map. */
export function CopyButton({ text, label = `Copy ${text}` }: { text: string; label?: string }) {
	const [state, setState] = useState<"copied" | "failed">();
	useEffect(() => {
		if (!state) return;
		const timer = setTimeout(() => setState(undefined), state === "failed" ? 5000 : 2000);
		return () => clearTimeout(timer);
	}, [state]);
	const copy = async () => {
		try {
			await navigator.clipboard.writeText(text);
			setState("copied");
		} catch { setState("failed"); }
	};
	const said = state === "copied" ? "Copied" : state === "failed" ? "Copying was not allowed" : undefined;
	return <button type="button" className={classes(styles.copy, state === "copied" && styles.done, state === "failed" && styles.failed)} aria-label={label} title={said ?? label}
		// It may be in a row or tile that does something else on a click.
		onClick={event => { event.stopPropagation(); event.preventDefault(); void copy(); }}>
		<Icon name={state === "copied" ? "check" : state ? "x" : "copy"} />
		<span className={state === "failed" ? undefined : "visually-hidden"} role="status">{said}</span>
	</button>;
}

/** A system that opens on its own page, if its address is known, and that people can copy. */
export const SystemName = ({ name, address }: { name: string; address?: string | null }) => <span className={styles.system}>
	{address ? <Link to="/system/$address" params={{ address }}>{name}</Link> : name}<CopyButton text={name} />
</span>;

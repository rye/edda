import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { classes } from "./classes";
import { Icon, type IconName } from "./icon";
import styles from "./menu.module.css";

/**
 * A button that opens a small panel below it, for settings that people rarely change. A click elsewhere or
 * Escape closes it. On a phone the button shows only its icon. `on` marks that what it controls is active.
 */
export function Menu({ icon, label, state, on, children }: { icon: IconName; label: string; /** What is set now, such as "on". */ state?: string; on?: boolean; children: ReactNode }) {
	const id = useId();
	const [open, setOpen] = useState(false);
	const frame = useRef<HTMLDivElement>(null), button = useRef<HTMLButtonElement>(null);
	useEffect(() => {
		if (!open) return;
		const press = (event: PointerEvent) => { if (!frame.current?.contains(event.target as Node)) setOpen(false); };
		const key = (event: KeyboardEvent) => {
			if (event.key !== "Escape") return;
			setOpen(false);
			button.current?.focus();
		};
		document.addEventListener("pointerdown", press);
		document.addEventListener("keydown", key);
		return () => {
			document.removeEventListener("pointerdown", press);
			document.removeEventListener("keydown", key);
		};
	}, [open]);
	return <div ref={frame} className={styles.menu}>
		<button ref={button} type="button" className={classes(styles.button, on && styles.on)} aria-expanded={open} aria-controls={id} onClick={() => setOpen(!open)}>
			<Icon name={icon} /><span className={styles.label}>{label}{state && <small>{state}</small>}</span>
		</button>
		<div id={id} role="group" aria-label={label} className={styles.panel} hidden={!open}>{children}</div>
	</div>;
}

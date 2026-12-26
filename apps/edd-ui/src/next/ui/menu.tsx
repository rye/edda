import { createContext, useContext, useEffect, useId, useRef, useState, type ReactNode, type RefObject } from "react";
import { Icon, type IconName } from "./icon";
import styles from "./menu.module.css";

const closeMenu = createContext(() => {});

/**
 * A button that opens a panel of choices below it. Escape, a press outside and moving the focus away close it.
 * The panel stays in the page while it is closed, but nothing in it can be reached.
 */
export function Menu({ label, name, icon, button, className, children }: {
	/** What the button shows. */
	label?: ReactNode;
	/** What it is called, if the label does not say it. */
	name?: string;
	icon?: IconName;
	button?: RefObject<HTMLButtonElement | null>;
	className?: string;
	children: ReactNode;
}) {
	const [open, setOpen] = useState(false);
	const root = useRef<HTMLDivElement>(null), own = useRef<HTMLButtonElement>(null), trigger = button ?? own;
	const panel = useId();
	useEffect(() => {
		if (!open) return;
		const press = (event: Event) => { if (!root.current?.contains(event.target as Node)) setOpen(false); };
		document.addEventListener("pointerdown", press);
		return () => document.removeEventListener("pointerdown", press);
	}, [open]);
	const close = () => {
		setOpen(false);
		trigger.current?.focus();
	};
	return <div ref={root} className={styles.menu + (className ? ` ${className}` : "")}
		onBlur={event => { if (event.relatedTarget && !event.currentTarget.contains(event.relatedTarget)) setOpen(false); }}
		onKeyDown={event => {
			if (event.key !== "Escape" || !open) return;
			event.preventDefault();
			event.stopPropagation();
			close();
		}}>
		<button ref={trigger} type="button" className={styles.trigger} aria-label={name} aria-expanded={open} aria-controls={panel} onClick={() => setOpen(!open)}>
			{icon && <Icon name={icon} />}{label}<Icon name="chevron-down" /></button>
		<div id={panel} className={styles.panel} hidden={!open}><closeMenu.Provider value={close}>{children}</closeMenu.Provider></div>
	</div>;
}

/** One choice. It closes the menu unless it says to `stay`. */
export function MenuItem({ icon, note, hotkey, pressed, disabled, stay, onClick, children }: {
	/** Without one, a check mark shows the choice that is on. */
	icon?: IconName;
	/** What it does, or why it cannot be used now. */
	note?: ReactNode;
	hotkey?: string;
	/** For a choice that is on or off. */
	pressed?: boolean;
	disabled?: boolean;
	stay?: boolean;
	onClick: () => void;
	children: ReactNode;
}) {
	const close = useContext(closeMenu), id = useId();
	return <div className={styles.item}>
		{(icon || pressed) && <Icon name={icon ?? "check"} />}
		<button type="button" aria-pressed={pressed} aria-describedby={note ? id : undefined} disabled={disabled} onClick={() => { if (!stay) close(); onClick(); }}>{children}</button>
		{hotkey && <kbd aria-hidden="true">{hotkey}</kbd>}
		{note && <small id={id}>{note}</small>}
	</div>;
}

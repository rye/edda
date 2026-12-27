import { Link } from "@tanstack/react-router";
import { createContext, useContext, useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from "react";
import { Icon, type IconName } from "./icon";
import styles from "./menu.module.css";

const closeMenu = createContext(() => {});

/**
 * A button that opens a panel of choices below it. Escape, a press outside and moving the focus away close it,
 * and the page gets neither that key nor that press. The panel scrolls if the window has no room for it.
 * It stays in the page while it is closed, but nothing in it can be reached.
 */
export function Menu({ label, name, icon, button, className, children }: {
	/** What the button shows. */
	label?: ReactNode;
	/** What it is called, if the label does not say it. The pointer shows it too. */
	name?: string;
	icon?: IconName;
	button?: RefObject<HTMLButtonElement | null>;
	className?: string;
	children: ReactNode;
}) {
	const [open, setOpen] = useState(false);
	const root = useRef<HTMLDivElement>(null), panel = useRef<HTMLDivElement>(null), own = useRef<HTMLButtonElement>(null), trigger = button ?? own;
	const id = useId();
	const close = () => {
		setOpen(false);
		trigger.current?.focus();
	};
	useEffect(() => {
		if (!open) return;
		const press = (event: Event) => {
			if (root.current?.contains(event.target as Node)) return;
			event.stopPropagation();
			setOpen(false);
		};
		const key = (event: KeyboardEvent) => {
			if (event.key !== "Escape") return;
			event.preventDefault();
			event.stopPropagation();
			close();
		};
		document.addEventListener("pointerdown", press, true);
		document.addEventListener("keydown", key, true);
		return () => {
			document.removeEventListener("pointerdown", press, true);
			document.removeEventListener("keydown", key, true);
		};
	}, [open]);
	useLayoutEffect(() => {
		if (!open) return;
		const measure = () => panel.current?.style.setProperty("--top", `${panel.current.getBoundingClientRect().top}px`);
		measure();
		window.addEventListener("resize", measure);
		return () => window.removeEventListener("resize", measure);
	}, [open]);
	return <div ref={root} className={styles.menu + (className ? ` ${className}` : "")}
		onBlur={event => { if (event.relatedTarget && !event.currentTarget.contains(event.relatedTarget)) setOpen(false); }}>
		<button ref={trigger} type="button" className={styles.trigger} aria-label={name} title={name} aria-expanded={open} aria-controls={id} onClick={() => setOpen(!open)}>
			{icon && <Icon name={icon} />}<span>{label}</span><Icon name="chevron-down" /></button>
		<div ref={panel} id={id} className={styles.panel} hidden={!open}><closeMenu.Provider value={close}>{children}</closeMenu.Provider></div>
	</div>;
}

/** One choice. It closes the menu unless it says to `stay`. One that is `disabled` can still get the focus, so that its note is read. */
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
		<button type="button" aria-pressed={pressed} aria-describedby={note ? id : undefined} aria-disabled={disabled || undefined}
			onClick={() => { if (disabled) return; if (!stay) close(); onClick(); }}>{children}</button>
		{hotkey && <kbd aria-hidden="true">{hotkey}</kbd>}
		{note && <small id={id}>{note}</small>}
	</div>;
}

/** A page to go to, looking like the choices around it. */
export function MenuLink({ icon, to, children }: { icon: IconName; to: string; children: ReactNode }) {
	return <div className={styles.item}><Icon name={icon} /><Link to={to}>{children}</Link></div>;
}

/** Choices that a long menu shows only when they are asked for. */
export function MenuFold({ icon, label, value, children }: {
	icon: IconName;
	label: string;
	/** What is chosen now. */
	value?: string;
	children: ReactNode;
}) {
	return <details className={styles.fold}>
		<summary><Icon name={icon} /><span>{label}</span>{value && <small>{value}</small>}<Icon name="chevron-down" /></summary>
		{children}
	</details>;
}

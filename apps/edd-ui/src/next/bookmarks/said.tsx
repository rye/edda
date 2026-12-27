// The message in the corner after a change to what an account keeps.
import { Link } from "@tanstack/react-router";
import { useEffect, useRef, type ReactNode } from "react";
import { Button, Icon, type IconName } from "../ui";
import styles from "./bookmarks.module.css";

export interface Saying { text: ReactNode; action?: { icon: IconName; label: string; run: () => Promise<void> }; /** The place of a bookmark to write more about. */ edit?: string; failed?: boolean }
/** How long a message stays that nobody points at. */
const sayingMs = 10_000;

/** What just happened, in a corner. The live region is always there, so that a screen reader follows it. */
export function Said({ said, isBrief, close }: { said?: Saying; isBrief: boolean; close: () => void }) {
	const box = useRef<HTMLDivElement>(null);
	const latest = useRef(close);
	latest.current = close;
	useEffect(() => {
		if (!isBrief) return;
		// Not under the pointer or the focus of somebody who is about to press something in it.
		const timer = setInterval(() => { if (!box.current?.matches(":hover, :focus-within")) latest.current(); }, sayingMs);
		return () => clearInterval(timer);
	}, [said, isBrief]);
	return <div ref={box} className={styles.said} role="status" data-failed={said?.failed || undefined}>{said && <>
		<span>{said.text}</span>
		{said.action && <Button icon={said.action.icon} onClick={() => void said.action!.run()}>{said.action.label}</Button>}
		{said.edit && <Link to="/bookmarks" search={{ edit: said.edit } as never} onClick={close}>Add a note or tags</Link>}
		<button type="button" className={styles.close} aria-label="Close" onClick={close}><Icon name="x" /></button>
	</>}</div>;
}

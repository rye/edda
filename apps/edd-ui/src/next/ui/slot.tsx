import type { ReactNode } from "react";
import { classes } from "./classes";
import { known, type Fact } from "./panel";
import styles from "./slot.module.css";

/** A place that holds one thing or nothing, such as a module slot of a ship. Without a `title` it is empty, and a `note` can say what fits. */
export const Slot = ({ size, sizeLabel = `Size ${size}`, title, aside, facts = [], note }: {
	/** One or two letters or digits. */
	size: string; sizeLabel?: string; title?: ReactNode; aside?: ReactNode; facts?: readonly Fact[]; note?: ReactNode;
}) => <div className={classes(styles.slot, !title && styles.empty)}>
	<span className={styles.size} role="img" aria-label={sizeLabel}>{size}</span>
	<div className={styles.body}>{title ? <>
		<div className={styles.head}><strong>{title}</strong>{aside && <span>{aside}</span>}</div>
		{facts.length > 0 && <dl className={styles.facts}>{facts.map(([label, value]) => <div key={label}><dt>{label}</dt><dd>{known(value)}</dd></div>)}</dl>}
		{note && <span className={styles.note}>{note}</span>}
	</> : <span>Empty{note && <>, {note}</>}</span>}</div>
</div>;

/** Slots below each other. */
export const Slots = ({ children }: { children: ReactNode[] }) => <ul className={styles.slots}>{children.map((slot, index) => <li key={index}>{slot}</li>)}</ul>;

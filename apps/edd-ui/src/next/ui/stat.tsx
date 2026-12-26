import type { ReactNode } from "react";
import { isUnknown } from "./classes";
import styles from "./stat.module.css";

/** One number that matters, with a quiet label. Without a value it says "Unknown". */
export const Stat = ({ label, value, unit, note }: { label: string; value: ReactNode; unit?: string; note?: ReactNode }) =>
	<div className={styles.stat}>
		<span className={styles.label}>{label}</span>
		{isUnknown(value) ? <span className={`${styles.value} ${styles.unknown}`}>Unknown</span>
			: <span className={styles.value}>{value}{unit && <small>{unit}</small>}</span>}
		{note && <span className={styles.note}>{note}</span>}
	</div>;

/** Stats in one row, with lines between them. */
export const StatStrip = ({ children }: { children: ReactNode }) => <div className={styles.strip}>{children}</div>;

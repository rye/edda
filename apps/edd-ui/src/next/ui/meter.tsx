import type { ReactNode } from "react";
import type { Tone } from "./badge";
import { classes, isUnknown } from "./classes";
import styles from "./meter.module.css";

const share = (value: number | null | undefined, max: number) => isUnknown(value) || !(max > 0) ? undefined : Math.min(1, Math.max(0, value! / max));
const percent = (part: number) => `${Math.round(part * 100)}%`;

/** What a meter tells people who cannot see it. */
const spoken = (label: string, part: number | undefined, text?: string) => part === undefined ? { role: "img", "aria-label": `${label}: unknown` } : {
	role: "meter", "aria-label": label, "aria-valuemin": 0, "aria-valuemax": 100, "aria-valuenow": Math.round(part * 100), "aria-valuetext": text ?? percent(part),
};

interface Reading {
	label: string;
	/** Missing is unknown, not zero. */
	value: number | null | undefined;
	max?: number;
	/** The reading in words, such as "118 of 250". */
	text?: string;
	tone?: Tone;
}

/** A share as an arc around whatever is in its center, or the percentage. */
export function Ring({ label, value, max = 100, text, tone = "accent", size = "6rem", children }: Reading & { size?: string; children?: ReactNode }) {
	const part = share(value, max);
	const radius = 44, length = 2 * Math.PI * radius;
	return <span className={classes(styles.ring, styles[tone])} style={{ width: size, height: size }} {...spoken(label, part, text)}>
		<svg viewBox="0 0 100 100" aria-hidden="true">
			<circle className={part === undefined ? styles.missing : undefined} cx="50" cy="50" r={radius} strokeWidth="7" />
			{Boolean(part) && <circle className={styles.arc} cx="50" cy="50" r={radius} strokeWidth="7" strokeDasharray={length} strokeDashoffset={length * (1 - part!)} />}
		</svg>
		<span className={styles.center} aria-hidden="true">{children ?? <strong>{part === undefined ? "?" : percent(part)}</strong>}</span>
	</span>;
}

/** A share as a bar, with its label and reading above it. */
export function Meter({ label, value, max = 100, text, tone = "accent", bare }: Reading & { /** Leaves the label to a table's header. Screen readers still get it. */ bare?: boolean }) {
	const part = share(value, max);
	return <div className={classes(styles.meter, styles[tone])}>
		<div aria-hidden="true">{!bare && <span>{label}</span>}<span>{part === undefined ? "Unknown" : text ?? percent(part)}</span></div>
		<span className={classes(styles.track, part === undefined && styles.missing)} {...spoken(label, part, text)}>
			{part !== undefined && <i style={{ width: `${part * 100}%` }} />}
		</span>
	</div>;
}

/** A count in a small box that fills up, and turns amber when there is no room for more. */
export function FillBox({ label, value, max }: { label: string; value: number | null | undefined; max: number }) {
	const part = share(value, max), unknown = isUnknown(value);
	// Without a limit there is a count, but nothing to fill.
	const reading = unknown || part !== undefined ? spoken(label, part, `${value} of ${max}${part === 1 ? ", full" : ""}`) : { role: "img", "aria-label": `${label}: ${value}` };
	return <span className={classes(styles.fill, part === 1 && styles.full, !part && styles.none)}
		{...reading}>
		{Boolean(part) && <i style={{ height: `${part! * 100}%` }} />}{unknown ? "?" : value}
	</span>;
}

/** A value between two opposites, such as hostile and allied. It starts in the middle, which is neither. */
export function Scale({ label, value, max = 100, text, tone = Number(value) < 0 ? "danger" : "ok" }: { label: string; value: number | null | undefined; max?: number; text: string; tone?: Tone }) {
	if (isUnknown(value)) return <Meter label={label} value={null} />;
	const part = Math.min(1, Math.max(-1, value! / max)) * 50;
	return <div className={classes(styles.meter, styles.scale, styles[tone])}>
		<div aria-hidden="true"><span>{label}</span><span>{text}</span></div>
		<span className={styles.track} role="meter" aria-label={label} aria-valuemin={-max} aria-valuemax={max} aria-valuenow={value!} aria-valuetext={text}>
			<i style={{ width: `${Math.abs(part)}%`, marginInlineStart: `${50 + Math.min(0, part)}%` }} />
		</span>
	</div>;
}

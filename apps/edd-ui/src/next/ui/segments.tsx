import { useId } from "react";
import { Icon, type IconName } from "./icon";
import styles from "./segments.module.css";

export type Segment = readonly [value: string, label: string, icon?: IconName];

/** One choice of a few, all in view. In a form it is a set of radio buttons called `name`. */
export function Segments({ label, name, options, value, onChange, hint, problem }: {
	label: string; name: string; options: readonly Segment[]; value: string; onChange: (value: string) => void; hint?: string; problem?: string;
}) {
	const id = useId();
	const note = problem ?? hint;
	return <fieldset className={styles.segments} aria-describedby={note ? id : undefined}>
		<legend>{label}</legend>
		<div>{options.map(([option, text, icon]) => <label key={option}>
			<input type="radio" name={name} value={option} checked={option === value} aria-invalid={problem ? true : undefined} onChange={() => onChange(option)} />
			{icon && <Icon name={icon} />}{text}</label>)}</div>
		{note && <small id={id} className={problem ? styles.problem : undefined}>{note}</small>}
	</fieldset>;
}

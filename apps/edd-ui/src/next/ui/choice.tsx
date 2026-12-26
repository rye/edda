import { useId, type ReactNode } from "react";
import styles from "./choice.module.css";
import { classes } from "./classes";
import { Icon } from "./icon";

/** A large choice among several, and more than one can be on. Say in `children` why it is disabled. */
export function Choice({ label, checked, disabled, onChange, children }: {
	label: string; checked: boolean; disabled?: boolean; onChange: (checked: boolean) => void; children?: ReactNode;
}) {
	const id = useId();
	return <label className={classes(styles.choice, checked && styles.checked, disabled && styles.disabled)}>
		<input type="checkbox" checked={checked} disabled={disabled} aria-labelledby={`${id}-label`} aria-describedby={`${id}-text`}
			onChange={event => onChange(event.currentTarget.checked)} />
		<span className={styles.head}><strong id={`${id}-label`}>{label}</strong><i className={styles.box} aria-hidden="true">{checked && <Icon name="check" size="1.1rem" />}</i></span>
		<span id={`${id}-text`} className={styles.text}>{children}</span>
	</label>;
}

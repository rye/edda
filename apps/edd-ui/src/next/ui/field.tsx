import { createLink } from "@tanstack/react-router";
import { cloneElement, useId, type ComponentProps, type ReactElement, type ReactNode } from "react";
import { Icon, type IconName } from "./icon";
import styles from "./field.module.css";

interface Control { id?: string; "aria-describedby"?: string; "aria-invalid"?: boolean }

/** A large input or select below its label, with a hint or a problem below it. */
export function Field({ label, hint, problem, children }: { label: string; hint?: ReactNode; problem?: ReactNode; children: ReactElement<Control> }) {
	const id = useId();
	const note = problem ?? hint;
	return <div className={styles.field}>
		<label htmlFor={id}>{label}</label>
		{cloneElement(children, { id, "aria-describedby": note ? `${id}-note` : undefined, "aria-invalid": problem ? true : undefined })}
		{note && <small id={`${id}-note`} className={problem ? styles.problem : undefined}>{note}</small>}
	</div>;
}

/** Shortcuts in a row, such as quick searches. */
export function Chips({ label, children }: { label: string; children: ReactNode }) {
	const id = useId();
	return <div className={styles.chips} role="group" aria-labelledby={id}><span id={id}>{label}</span>{children}</div>;
}
/** A choice that is on or off. */
export const Chip = ({ pressed, ...rest }: { pressed?: boolean } & ComponentProps<"button">) =>
	<button type="button" {...rest} className={styles.chip} aria-pressed={pressed} />;
/** Something that a place has, or that it lacks if it is `off`. */
export const Has = ({ off, icon, children }: { off?: boolean; icon?: IconName; children: ReactNode }) =>
	<span className={styles.chip} data-off={off || undefined}>{icon && <Icon name={icon} />}{children}{off && <span className="visually-hidden"> (not available)</span>}</span>;
/** A shortcut to a page. */
export const ChipLink = createLink((props: ComponentProps<"a">) => <a {...props} className={styles.chip} />);

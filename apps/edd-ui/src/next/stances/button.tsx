import { classes, Icon } from "../ui";
import { named, nameOf, type Kind } from "./api";
import { useStances } from "./state";
import styles from "./stances.module.css";

const sides = [["support", "Support", "Supported", "handshake"], ["oppose", "Oppose", "Opposed", "swords"]] as const;

/**
 * Takes a side for or against somebody, or takes it back. It goes beside the name, wherever that is shown.
 * Quiet until a side is chosen, which then has its word too. Shows nothing for names that nobody can take a side on.
 */
export function StanceButtons({ kind, name }: { kind: Kind; name?: string | null }) {
	const stances = useStances(), one = named(kind, name);
	if (!stances || !one) return null;
	const side = stances.of(one);
	return <span className={styles.pair}>{sides.map(([id, verb, chosen, icon]) => {
		const pressed = side === id;
		return <button key={id} type="button" className={classes(styles.button, pressed && styles[id])} aria-label={`${verb} ${nameOf(one)}`} aria-pressed={pressed}
			title={pressed ? `You ${id} ${nameOf(one)}. Press to take that back.` : `${verb} ${nameOf(one)}`}
			// It may be in a row that does something else on a click.
			onClick={event => {
				event.stopPropagation();
				event.preventDefault();
				// Taking a power off the list is an answer to the journal's pledge too, so nobody suggests it again.
				stances.set(one, !pressed ? id : kind === "power" ? "neither" : undefined);
			}}><Icon name={icon} />{pressed && <span aria-hidden="true">{chosen}</span>}</button>;
	})}</span>;
}

/** Says which side somebody has, for places where a name has no room for buttons. */
export function StanceMark({ kind, name }: { kind: Kind; name?: string | null }) {
	const stances = useStances(), one = named(kind, name), side = one && stances?.of(one);
	const chosen = sides.find(([id]) => id === side);
	return chosen ? <span className={classes(styles.mark, styles[chosen[0]])} title={`You ${chosen[0]} them`}><Icon name={chosen[3]} /><span className="visually-hidden"> ({chosen[2].toLowerCase()})</span></span> : null;
}

/** A name with its buttons, which stay on one line with its last word. */
export const WithStance = ({ kind, name, children = name }: { kind: Kind; name?: string | null; children?: React.ReactNode }) =>
	name ? <span className={styles.named}>{children}<StanceButtons kind={kind} name={name} /></span> : null;

import { Link, useRouterState } from "@tanstack/react-router";
import type { ReactNode } from "react";
import styles from "./choices.module.css";

type Value = string | number;
export interface Option<Id extends Value> { id: Id; label: string; /** How many things it would show. */ count?: ReactNode }

/** The chosen one, which the address holds under `name`. Without one, or with an unknown one, it is `initial`, or else the first. */
export function useChoice<Id extends Value>(choices: readonly Option<Id>[], name: string, initial = choices[0].id): Id {
	const chosen: unknown = useRouterState({ select: state => (state.location.search as Record<string, unknown>)[name] as Value | undefined });
	return choices.find(({ id }) => String(id) === String(chosen))?.id ?? initial;
}

/** What a part of the page shows, such as a time span or a kind. Each is a link, so people can share it and go back. */
export function Choices<Id extends Value>({ choices, label, name, initial = choices[0].id }: { choices: readonly Option<Id>[]; label: string; name: string; initial?: Id }) {
	const open = useChoice(choices, name, initial);
	return <nav className={styles.choices} aria-label={label}>{choices.map(({ id, label, count }) => <Link key={id} to="." resetScroll={false}
		search={((search: Record<string, unknown>) => ({ ...search, [name]: id === initial ? undefined : id })) as never}
		activeOptions={{ exact: true, includeSearch: true, explicitUndefined: true }} aria-current={id === open ? "true" : undefined}>{label}{count != null && <small>{count}</small>}</Link>)}</nav>;
}

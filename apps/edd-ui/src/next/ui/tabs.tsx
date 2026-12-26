import { Link, useRouterState } from "@tanstack/react-router";
import { useEffect, useRef, type ReactNode } from "react";
import { Icon, type IconName } from "./icon";
import styles from "./tabs.module.css";

export interface Tab<Id extends string = string> { id: Id; label: string; icon?: IconName; count?: ReactNode }

/** The open tab, which the address holds as `?tab=`. Without one, or with an unknown one, it is the first. */
export function useTab<Id extends string>(tabs: readonly Tab<Id>[], name = "tab"): Id {
	const chosen: unknown = useRouterState({ select: state => (state.location.search as Record<string, unknown>)[name] as string | undefined });
	return (tabs.find(({ id }) => id === chosen) ?? tabs[0]).id;
}

/**
 * The parts of a page, of which one is open. Each is a link, so people can share it and go back.
 * `look="buttons"` gives every part a large button of the same size. With `alone`, each part is a page of
 * its own: it opens at its top, and without what the address says about the part before.
 */
export function Tabs<Id extends string>({ tabs, label, name = "tab", look = "line", alone = false }: {
	tabs: readonly Tab<Id>[]; label: string; name?: string; look?: "line" | "buttons"; alone?: boolean;
}) {
	const open = useTab(tabs, name);
	const row = useRef<HTMLElement>(null);
	// On a phone the row scrolls. With the open tab in the middle, those beside it show that there are more.
	useEffect(() => {
		const element = row.current;
		const current = element?.querySelector<HTMLElement>("[aria-current]");
		if (element && current) element.scrollLeft = current.offsetLeft - element.offsetLeft - (element.clientWidth - current.offsetWidth) / 2;
	}, [open]);
	return <nav ref={row} className={look === "line" ? styles.tabs : styles.buttons} aria-label={label}>
		{tabs.map(({ id, label, icon, count }, index) => <Link key={id} to="." resetScroll={alone}
			search={((search: Record<string, unknown>) => ({ ...!alone && search, [name]: index ? id : undefined })) as never}
			activeOptions={{ exact: true, includeSearch: true, explicitUndefined: true }} aria-current={id === open ? "page" : undefined}>
			{icon && <Icon name={icon} />}{label}{count != null && count !== false && <span className={styles.count}>{count}</span>}
		</Link>)}
	</nav>;
}

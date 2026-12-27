import { rootRouteId, useMatch, useRouterState } from "@tanstack/react-router";
import { useRef } from "react";

const trimmed = (path: string) => path.replace(/(.)\/$/, "$1");

/**
 * The address of the page that asks. The router's own is ahead of it: while the script of the next
 * page loads, the earlier page still shows, and would take that address for a change of its own.
 * Around the pages, as in the header, it is the router's.
 */
export function usePageLocation() {
	const location = useRouterState({ select: state => state.location });
	const own = useMatch({ strict: false, shouldThrow: false, select: ({ routeId, pathname }) => String(routeId) === rootRouteId || trimmed(pathname) });
	const kept = useRef(location);
	if (own === true || own === trimmed(location.pathname)) kept.current = location;
	return kept.current;
}

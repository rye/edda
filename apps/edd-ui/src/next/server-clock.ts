import { useEffect, useMemo, useState } from "react";
import { FEED_STALE_SECONDS, RESUME_WAIT_MS } from "./eddn-health";
import type { CoverageFeed, EddnStatusFeed, ImportFeed } from "./feeds";
import { databaseTime, type Clock } from "./timeline-eddn";

export type ServerClock = Clock & { basis: string };

/** How often Now moves between polls. */
const tickMs = 30_000;
/** A longer pause between ticks means that the computer slept. */
const pauseMs = tickMs + 10_000;

/**
 * The database's clock, carried forward from the last response, so a wrong clock
 * in the browser or on the dashboard's host does not move Now. Without a worker
 * to date the response, it is the dashboard server's. Undefined until a feed arrives.
 */
export function useServerClock(eddn?: EddnStatusFeed, ...others: (ImportFeed | CoverageFeed | undefined)[]): ServerClock | undefined {
	const [{ tick, resumed }, setClock] = useState(() => ({ tick: Date.now(), resumed: 0 }));
	const [advance] = useState(() => (shown?: boolean) => {
		if (document.visibilityState === "hidden") return;
		setClock(({ tick: before, resumed }) => {
			const tick = Date.now();
			return { tick, resumed: shown || tick - before > pauseMs ? tick : resumed };
		});
	});
	useEffect(() => {
		let timer: ReturnType<typeof setInterval> | undefined;
		const start = () => {
			clearInterval(timer);
			if (document.visibilityState !== "hidden") timer = setInterval(() => advance(), tickMs);
		};
		const change = () => {
			start();
			advance(true);
		};
		start();
		document.addEventListener("visibilitychange", change);
		return () => {
			clearInterval(timer);
			document.removeEventListener("visibilitychange", change);
		};
	}, [advance]);
	const sampled = [eddn, ...others].map(feed => Number(feed?.sampled_at_unix)).find(Number.isFinite);
	// Only the EDDN feed records its arrival. Another sample arrived when it was first seen here.
	const seen = useMemo(() => Date.now(), [sampled]);
	const received = Number.isFinite(Number(eddn?.sampled_at_unix)) ? eddn!.received_at_ms ?? seen : seen;
	// What an old response or an unanswered resume means changes then, not at the next tick.
	useEffect(() => {
		const next = Math.min(...[received + FEED_STALE_SECONDS * 1000, resumed + RESUME_WAIT_MS].filter(at => at >= tick));
		if (!Number.isFinite(next)) return;
		const timer = setTimeout(() => advance(), Math.max(0, next - Date.now()) + 1);
		return () => clearTimeout(timer);
	}, [advance, received, resumed, tick]);
	return useMemo(() => {
		const database = databaseTime(eddn);
		const answered = database ?? (sampled === undefined ? undefined : sampled * 1000);
		if (answered === undefined) return;
		const elapsed = Math.max(0, tick - received);
		return {
			now: Math.round(answered + elapsed), elapsed: elapsed / 1000, resumed: tick - resumed < RESUME_WAIT_MS,
			basis: database === undefined ? "Dashboard server clock" : "Database clock",
		};
	}, [eddn, sampled, received, tick, resumed]);
}

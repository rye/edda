import { useContext } from "react";
import { sessionContext } from "../access";
import { progressText, stopsLeft, useExpeditions } from "../explorer/expedition/progress";
import { awayText, creditsText, legText, todoText } from "../explorer/expedition/trail";
import { ButtonLink, Panel, SystemName } from "../ui";
import styles from "./commander.module.css";
import { usable } from "./parts";

const Open = ({ children }: { children: string }) => <ButtonLink to="/explorer" search={{ trip: "open" } as never} icon="flag">{children}</ButtonLink>;

/** The trip that is under way, which the galaxy map has a panel for. Without a server that keeps trips, there is none. */
export function ExpeditionCard() {
	const credentials = useContext(sessionContext), { feed } = useExpeditions(credentials);
	if (!feed) return null;
	const trip = feed.selected;
	if (!trip) return <Panel title="Expedition" actions={<Open>{feed.expeditions.length ? "Expeditions" : "Start one"}</Open>}>
		<p className={styles.quiet}>A trip keeps your trail, what you found on it and what it is worth. You can change its aim on the way.</p>
	</Panel>;
	const next = stopsLeft(trip)[0], away = next && awayText(trip, next), { credits, credits_per_hour } = trip.total;
	return <Panel title="Expedition" note={trip.legs.map(legText).join("; then ")} actions={<Open>Open your trip</Open>}>
		{next ? <p><strong>Next: <SystemName name={next.name} address={usable(next.address)} /></strong>{away && ` ${away}.`} {todoText(next)}</p> : <p>No stop is left. Every system that you visit goes on the trail.</p>}
		<p className={styles.quiet}>{[trip.progress.stops > 0 && progressText(trip), credits !== null && `about ${creditsText(credits)} found`, credits_per_hour !== null && `${creditsText(credits_per_hour)} an hour`].filter(Boolean).join(" · ")}</p>
	</Panel>;
}

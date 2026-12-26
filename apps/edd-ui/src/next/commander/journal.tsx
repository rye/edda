import { useMemo, useState } from "react";
import { EventWorkspace, useLiveEvents, type Row } from "../events";
import { readableSymbol } from "../names/readable";
import { shipName } from "../names/ships";
import { Button, Field, Notice } from "../ui";
import styles from "./commander.module.css";
import { count, credits, plural, sentence } from "./words";

/** Words that say more than the event's own name, for the ones that players see most. */
const says: Readonly<Record<string, (of: Record<string, any>) => string | undefined>> = {
	FSDJump: of => of.StarSystem && `Jumped to ${of.StarSystem}`, StartJump: of => of.StarSystem ? `Jumping to ${of.StarSystem}` : "Into supercruise", CarrierJump: of => of.StarSystem && `The carrier jumped to ${of.StarSystem}`,
	Location: of => of.StarSystem && `You are in ${of.StarSystem}`, Docked: of => of.StationName && `Docked at ${of.StationName}`, Undocked: of => of.StationName && `Left ${of.StationName}`,
	ApproachBody: of => of.Body && `Approaching ${of.Body}`, LeaveBody: of => of.Body && `Leaving ${of.Body}`, Touchdown: of => of.Body && `Landed on ${of.Body}`, Liftoff: of => of.Body && `Lifted off from ${of.Body}`,
	Scan: of => of.BodyName && `Scanned ${of.BodyName}`, SAAScanComplete: of => of.BodyName && `Mapped ${of.BodyName}`, FSSDiscoveryScan: of => of.BodyCount != null ? `${count(of.BodyCount)} bodies in the system` : undefined, FSSAllBodiesFound: () => "Found every body in the system",
	ScanOrganic: of => of.Species_Localised && `Sampled ${of.Species_Localised}`, MaterialCollected: of => (of.Name_Localised ?? of.Name) && `Collected ${count(of.Count ?? 1)} ${of.Name_Localised ?? readableSymbol(of.Name)}`,
	Bounty: of => of.TotalReward != null ? `Bounty of ${credits(of.TotalReward)}` : undefined, MissionAccepted: of => of.LocalisedName && `Took on “${of.LocalisedName}”`, MissionCompleted: of => of.LocalisedName && `Finished “${of.LocalisedName}”`,
	ShipyardSwap: of => of.ShipType && `Changed to ${shipName(of.ShipType, of.ShipType_Localised)}`, Died: () => "You died", LoadGame: () => "Started the game", FuelScoop: () => "Scooped fuel", ExplorationOpportunity: of => (of.body_name ?? of.speech_text) && `Worth a visit: ${of.body_name ?? of.speech_text}`,
};
const words = (kind: string) => sentence(readableSymbol(kind).toLowerCase());
export function eventText({ kind, payload }: Row["envelope"]) {
	return says[kind]?.((payload ?? {}) as Record<string, unknown>) || words(kind);
}

/** What the game writes to the player's own journal while this page is open. */
export function LiveJournal() {
	const live = useLiveEvents();
	const [frozen, freeze] = useState<Row[] | null>(null);
	const [selected, select] = useState<Row | null>(null);
	const [find, setFind] = useState(""), [kind, setKind] = useState("");
	// Snapshots repeat what other sections show.
	const all = useMemo(() => (frozen ?? live?.buffer.rows ?? []).filter(({ envelope }) => envelope.source !== "snapshot"), [frozen, live?.buffer.rows]);
	const kinds = [...new Set([...all.map(({ envelope }) => envelope.kind), ...kind ? [kind] : []])].sort();
	const query = find.trim().toLowerCase();
	const written = live?.buffer.written ?? 0;
	const rows = all.filter(row => (!kind || row.envelope.kind === kind) && (row.search.includes(query) || eventText(row.envelope).toLowerCase().includes(query)));
	if (!live) return null;
	const connected = live.status.startsWith("Connected");
	return <>
		{!connected && live.status !== "Connecting" && <Notice tone="warn">The connection to your journal was lost, and comes back by itself. What happens in between is missing from this list.</Notice>}
		{connected && (live.lagged || live.reconnected) && <p className={styles.trust}>Some events are missing from this list, because the connection was slow or lost for a while.</p>}
		<div className={styles.journalTools}>
			<Field label="Find an event" hint={query || kind ? `${count(rows.length)} of the ${plural(all.length, "event")} in the list` : `${plural(written, "event")} since you opened Eddington${all.length < written ? `, ${count(all.length)} of them in the list` : ""}`}><input type="search" value={find} onChange={event => setFind(event.target.value)} /></Field>
			<Field label="Kind"><select value={kind} onChange={event => setKind(event.target.value)}><option value="">All</option>{kinds.map(kind => <option key={kind} value={kind}>{words(kind)}</option>)}</select></Field>
			<div>
				<Button icon={frozen ? "play" : "pause"} aria-pressed={frozen !== null} onClick={() => freeze(frozen ? null : live.buffer.rows)}>{frozen ? "Go on" : "Hold still"}</Button>
				<Button look="quiet" onClick={() => { live.clear(); if (frozen) freeze([]); select(null); }}>Clear</Button>
			</div>
		</div>
		{frozen && <p className={styles.trust} role="status">The list holds still. New events wait until you go on.</p>}
		<div className={styles.journal}><EventWorkspace title={row => eventText(row.envelope)} rows={rows} selected={selected} select={select} emptyMessage={all.length ? "No event matches." : "What you do in the game shows up here, as it happens."}
			describe={({ envelope, arrived }) => <span className={styles.event}><strong>{eventText(envelope)}</strong><time dateTime={arrived.toISOString()}>{arrived.toLocaleTimeString("en", { hour: "2-digit", minute: "2-digit", hourCycle: "h23" })}</time></span>} /></div>
	</>;
}

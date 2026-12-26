/** What every section of the Commander page has in common. */
import { Link } from "@tanstack/react-router";
import { Fragment, type ReactNode } from "react";
import type { CommanderReads, LoadoutSummary, ShipPlace, Source } from "../commander-api";
import { validAddress } from "../explorer/url-state";
import { Button, ButtonLink, Loading, Notice, relativeTime, useNow, Ago } from "../ui";
import styles from "./commander.module.css";
import { isWaiting } from "../private-reads";
import { isMissing, type Read, type useList } from "./reads";
import { count, doubt, newest, plural, sentence } from "./words";

type Named = Readonly<Record<string, Read<CommanderReads[keyof CommanderReads]>>>;
const list = (names: string[]) => names.length < 2 ? names.join("") : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;

/**
 * How far the facts of a section can be trusted: one quiet line, and above it one message if anything could
 * not be loaded. `of` names each read, as "your ships". The line has the age of a section with one read. With several,
 * or if it is `dated`, the parts say their own with `Dated`, and the line only appears if something is wrong. `about` says
 * what the age is of, as in "your ships", and `from` is the part of the answer that it comes from, if not all of it.
 */
export function Trust({ of, dated, about, from }: { of: Named; dated?: boolean; about?: string; from?: unknown }) {
	const now = useNow();
	const reads = Object.entries(of);
	const names = (test: (read: Named[string]) => boolean) => reads.filter(([, read]) => read.error && test(read)).map(([name]) => name);
	const waiting = names(({ error }) => isWaiting(error)), missing = names(({ error, data }) => isMissing(error) && !data);
	const failed = names(({ error, data }) => !data && !isWaiting(error) && !isMissing(error)), kept = names(({ error, data }) => Boolean(data) && !isWaiting(error));
	const retry = <Button icon="refresh-cw" onClick={() => reads.forEach(([, read]) => read.error && read.retry())}>Try again</Button>;
	const oldest = Math.min(...reads.filter(([name]) => kept.includes(name)).map(([, read]) => read.at ?? now));
	const answers = reads.flatMap(([, { data }]) => data ? [data] : []), single = !dated && reads.length === 1;
	const at = newest(from === undefined ? answers : [from], now), checked = Math.min(...reads.flatMap(([, read]) => read.at ? [read.at] : []));
	// Nothing is out of date in an answer that has nothing.
	const doubts = answers.filter(answer => newest([answer], now) !== undefined).map(doubt);
	const wrong = doubts.includes("missing") ? "Some entries of your journal are missing, so a few facts may be out of date."
		: doubts.includes("changed") ? "Something changed since the game last said all of this, so a few facts may be out of date." : undefined;
	return <>
		{waiting.length > 0 && <Notice>Eddington is still reading your journal. {sentence(list(waiting))} will be here soon, without a reload.</Notice>}
		{failed.length > 0 && <Notice tone="danger" action={retry}>{failed.length > 4 ? failed.length === reads.length ? "Nothing on this page could be loaded." : "Much of this page could not be loaded." : `${sentence(list(failed))} could not be loaded.`} Eddington keeps trying.</Notice>}
		{kept.length > 0 && <Notice tone="warn" action={failed.length ? undefined : retry}>
			{kept.length > 4 ? "Most of this page" : sentence(list(kept))} could not be refreshed. You see what was here {relativeTime(oldest, now)}.</Notice>}
		{answers.length > 0 && (single || wrong || kept.length + missing.length > 0) && <p className={styles.trust}>
			{single && (at === undefined ? "Your journal says nothing about this yet. " : <>{about ? `Your journal last mentioned ${about}` : "From your journal,"} <Ago time={new Date(at)} />. </>)}
			{wrong && `${wrong} `}
			{Number.isFinite(checked) && `Checked ${relativeTime(Math.min(checked, now), now)}.`}
			{missing.length > 0 && ` This server is too old to know ${list(missing)}.`}
		</p>}
	</>;
}

/** How old a part of a section is, by the newest time in the facts that it shows. Nothing if they have none. */
export function Dated({ of, says = "From your journal," }: { of: unknown; says?: string }) {
	const at = newest([of], useNow());
	return at === undefined ? null : <span className={styles.trust}>{says} <Ago time={new Date(at)} />.</span>;
}

/** What a read says, or its place while it loads. `Trust` explains a failure, so this only marks the spot. */
export const Loaded = <Data, >({ read, lines, children }: { read: Read<Data>; lines?: number; children: (data: Data) => ReactNode }) =>
	read.data ? <Fragment>{children(read.data)}</Fragment> : read.error ? <p className={styles.quiet}>Not available right now.</p> : <Loading lines={lines} />;

/** Says how much of a long list is here, and gets the others. Sorting only knows the ones that are here. */
export function Rest({ list: { rows, total, complete, loading, failed, readAll }, what, first }: { list: ReturnType<typeof useList>; what: string; /** Which ones are here, as "that changed last". */ first: string }) {
	if (complete) return null;
	return <div className={styles.rest}>
		<p role="status">{loading ? `Getting the others. ${count(rows.length)} of ${plural(total, what)} are here.`
			: failed ? `The others could not be loaded. ${count(rows.length)} of ${plural(total, what)} are here.` : `These are the ${count(rows.length)} ${first}, of ${plural(total, what)}.`}</p>
		{!loading && <Button icon={failed ? "refresh-cw" : undefined} onClick={readAll}>{failed ? "Try again" : "Get them all"}</Button>}
	</div>;
}

/**
 * A number from the last list of a ship's modules, with a word if a module changed after it. A value that has a source
 * of its own only needs that if the source is the same list.
 */
export function maybeChanged(value: string | null, loadout: LoadoutSummary | null | undefined, source?: Source) {
	return value !== null && loadout?.may_be_outdated && (!source || source.sequence === loadout.source.sequence) ? <>{value} <small className={styles.trust}>before a change</small></> : value;
}

/** An address that leads to a system, or undefined. */
export const usable = (address: string | null | undefined) => address && validAddress(address) ? address : undefined;

/** Names that open the page of the system or the station, if the game said which one it is. */
export const SystemLink = ({ name, address }: { name: string; address?: string | null }) => usable(address) ? <Link to="/system/$address" params={{ address: address! }}>{name}</Link> : <>{name}</>;
export const StationLink = ({ name, id }: { name: string; id?: string | null }) => usable(id) ? <Link to="/station/$id" params={{ id: id! }}>{name}</Link> : <>{name}</>;
/** What `place` says, with a link on the station. The game does not say the address of the system here. */
export const PlaceLink = ({ at: { station_name, star_system, market_id } }: { at: Pick<ShipPlace, "star_system" | "station_name" | "market_id"> }) =>
	<>{station_name && <StationLink name={station_name} id={market_id} />}{station_name && star_system && ", "}{star_system}</>;

/** Ways from a system to the map and to the stations around it. An unknown address leads nowhere. */
export function SystemLinks({ address, primary }: { address?: string | null; primary?: boolean }) {
	if (!usable(address)) return null;
	return <>
		<ButtonLink look={primary ? "primary" : "plain"} icon="orbit" to="/explorer" search={{ system: address } as never}>Show on the map</ButtonLink>
		<ButtonLink icon="store" to="/search" search={{ mode: "stations", system: address } as never}>Stations nearby</ButtonLink>
	</>;
}
/** A station search with one service, around a system. */
export const serviceSearch = (service: string, address: string) => ({ mode: "stations", services: service, system: address }) as never;

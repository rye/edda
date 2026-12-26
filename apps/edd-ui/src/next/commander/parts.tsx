/** What every section of the Commander page has in common. */
import { Fragment, type ReactNode } from "react";
import type { CommanderReads } from "../commander-api";
import { validAddress } from "../explorer/url-state";
import { Button, ButtonLink, Loading, Notice, relativeTime, useNow, Ago } from "../ui";
import styles from "./commander.module.css";
import { isMissing, isWaiting, type Read } from "./reads";
import { mayBeIncomplete, newest, sentence } from "./words";

type Named = Readonly<Record<string, Read<CommanderReads[keyof CommanderReads]>>>;
const list = (names: string[]) => names.length < 2 ? names.join("") : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;

/**
 * How far the facts of a section can be trusted: one quiet line, and above it one message if anything could
 * not be loaded. `of` names each read, as "your ships". A section that is `dated` says elsewhere how old it is, and
 * then the line only appears if something is wrong. Pages next to each other can differ in age, and `about` says
 * what this one is the age of, as in "your ships".
 */
export function Trust({ of, dated, about }: { of: Named; dated?: boolean; about?: string }) {
	const now = useNow();
	const reads = Object.entries(of);
	const names = (test: (read: Named[string]) => boolean) => reads.filter(([, read]) => read.error && test(read)).map(([name]) => name);
	const waiting = names(({ error }) => isWaiting(error)), missing = names(({ error, data }) => isMissing(error) && !data);
	const failed = names(({ error, data }) => !data && !isWaiting(error) && !isMissing(error)), kept = names(({ error, data }) => Boolean(data) && !isWaiting(error));
	const retry = <Button icon="refresh-cw" onClick={() => reads.forEach(([, read]) => read.error && read.retry())}>Try again</Button>;
	const oldest = Math.min(...reads.filter(([name]) => kept.includes(name)).map(([, read]) => read.at ?? now));
	const answers = reads.flatMap(([, { data }]) => data ? [data] : []);
	const at = newest(answers, now), checked = Math.min(...reads.flatMap(([, read]) => read.at ? [read.at] : []));
	const incomplete = answers.some(mayBeIncomplete);
	return <>
		{waiting.length > 0 && <Notice>Eddington is still reading your journal. {sentence(list(waiting))} will be here soon, without a reload.</Notice>}
		{failed.length > 0 && <Notice tone="danger" action={retry}>{failed.length > 4 ? failed.length === reads.length ? "Nothing on this page could be loaded." : "Much of this page could not be loaded." : `${sentence(list(failed))} could not be loaded.`} Eddington keeps trying.</Notice>}
		{kept.length > 0 && <Notice tone="warn" action={failed.length ? undefined : retry}>
			{kept.length > 4 ? "Most of this page" : sentence(list(kept))} could not be refreshed. You see what was here {relativeTime(oldest, now)}.</Notice>}
		{answers.length > 0 && (!dated || at !== undefined && (incomplete || kept.length + missing.length > 0)) && <p className={styles.trust}>
			{at === undefined ? "Your journal says nothing about this yet." : <>{about ? `Your journal last mentioned ${about}` : "From your journal,"} <Ago time={new Date(at)} />.</>}
			{incomplete && at !== undefined && " Some entries are missing, so a few facts may be out of date."}
			{Number.isFinite(checked) && ` Checked ${relativeTime(Math.min(checked, now), now)}.`}
			{missing.length > 0 && ` This server is too old to know ${list(missing)}.`}
		</p>}
	</>;
}

/** What a read says, or its place while it loads. `Trust` explains a failure, so this only marks the spot. */
export const Loaded = <Data, >({ read, lines, children }: { read: Read<Data>; lines?: number; children: (data: Data) => ReactNode }) =>
	read.data ? <Fragment>{children(read.data)}</Fragment> : read.error ? <p className={styles.quiet}>Not available right now.</p> : <Loading lines={lines} />;

/** An address that leads to a system, or undefined. */
export const usable = (address: string | null | undefined) => address && validAddress(address) ? address : undefined;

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

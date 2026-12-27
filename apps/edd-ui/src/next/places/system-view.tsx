import { useParams } from "@tanstack/react-router";
import { useMemo, useRef, useState } from "react";
import { systemPlace } from "../bookmarks/api";
import { BookmarkButton } from "../bookmarks/button";
import { gapText, seenText } from "../explorer/commander";
import { useSystemRecord } from "../system-directory";
import {
	Ago, ButtonLink, CopyButton, Empty, ErrorNotice, Facts, Grid, Hero, Loading, Notice, Panel, Stat, StatStrip, Tabs, useNow, useTab,
	type Tab,
} from "../ui";
import { SystemArt, type ArtPlanet } from "../ui/system-art";
import { milliseconds } from "../ui/time";
import { words } from "../words";
import { distance, explain, useCommanderPlace, useSites, validId, type SystemRecord } from "./api";
import { BodiesPanel } from "./bodies";
import { isBody } from "./body-tree";
import { Conflicts, InfluencePanel } from "./influence";
import { classWords, count, people, powerName } from "./names";
import { mainStations, portsKnown, StationCard, StationCards, StationsPanel, usePorts } from "./stations";
import { WithStance } from "../stances/button";
import styles from "./system-view.module.css";
import { SystemMap } from "./system-map-slot";
import { portCount } from "./whereabouts";
import { FeedHttpError } from "../feeds";
import { pictureOf } from "../orrery/looks";
import type { SystemBody } from "../orrery/system";

type Part = "overview" | "map" | "bodies" | "stations";
const light = (ly: number) => `${ly.toLocaleString("en", { maximumFractionDigits: ly < 100 ? 1 : 0 })} ly`;

/** The planets and other stars in the order in which a ship would pass them. */
function artwork(record?: SystemRecord): { star?: string | null; planets: ArtPlanet[] } {
	const bodies = record?.bodies ?? [];
	const byId = new Map(bodies.map(body => [body.body_id, body]));
	const moon = (id?: number | null): boolean => {
		const parent = id == null ? undefined : byId.get(id);
		return parent?.kind === "planet" || parent?.kind === "barycenter" && moon(parent.parent_id);
	};
	const near = bodies.toSorted((a, b) => (a.arrival_ls ?? Infinity) - (b.arrival_ls ?? Infinity) || a.body_id - b.body_id);
	const stars = near.filter(({ kind }) => kind === "star");
	return {
		star: stars[0]?.class ?? record?.star_class,
		planets: near.flatMap((body): ArtPlanet[] => {
			if (body === stars[0] || !isBody(body) || moon(body.parent_id)) return [];
			if (body.kind === "star") return [{ star: body.class ?? "M" }];
			return body.class ? [{ kind: body.class, picture: pictureOf(body as SystemBody, record!.address) }] : [];
		}),
	};
}

const governed: Record<string, string> = {
	anarchy: "an anarchy", communism: "a communist state", confederacy: "a confederacy", cooperative: "a cooperative", corporate: "a corporate state", democracy: "a democracy", dictatorship: "a dictatorship",
	feudal: "a feudal state", patronage: "a patronage", prison_colony: "a prison colony", theocracy: "a theocracy",
};
/** What someone would say about the system in one or two sentences. */
function introduction(record: SystemRecord, known: number) {
	const listed = record.stations ?? [];
	if (record.population == null) return known ? `${known > listed.length ? count(known, "port") : portCount(listed)}, and nobody has reported how many people live here.` : "Nobody has reported whether people live here.";
	if (record.population === 0) return "Nobody lives here.";
	const held = record.controlling_faction && `${record.controlling_faction} ${governed[record.government ?? ""] ? `runs it as ${governed[record.government!]}` : "is in charge"}`;
	return `Home to ${people(record.population)} people.${held ? ` ${held}.` : ""}`;
}

export function SystemView() {
	const { address: raw } = useParams({ strict: false }) as { address?: string };
	const address = validId(raw);
	const query = useSystemRecord(address);
	if (!address) return <Unknown title="That is not a system" text="The address of this page should end in a system's number. Search for the system by its name instead." />;
	// Whatever was chosen for one system must not carry over to the next.
	if (query.data) return <System key={address} record={query.data} error={query.error} retry={() => void query.refetch()} />;
	if (query.error instanceof FeedHttpError && query.error.status === 404) return <Unknown title="Nobody has reported this system" text="It may be new to everybody. It gets a page as soon as somebody plots a route through it or jumps there." />;
	if (query.error) return <><Hero size="small" title="System" /><ErrorNotice retry={() => void query.refetch()}>The system could not be loaded. {explain(query.error)}</ErrorNotice></>;
	return <><Hero title="Loading…" seed={address} art={<SystemArt name={address} star="D" planets={[]} />} /><Loading label="Loading the system" lines={6} /></>;
}

const Unknown = ({ title, text }: { title: string; text: string }) => <><Hero size="small" title="System" /><Empty title={title} icon="telescope" action={<ButtonLink to="/search" search={{ mode: "systems" } as never} icon="search">Search for a system</ButtonLink>}>{text}</Empty></>;

/** Room at the end of the page for the tabs to stay where they are on the screen, even if the part that opens is shorter than the one before. */
function useRoom(part: string) {
	const last = useRef({ part, room: 0 });
	if (last.current.part !== part) last.current = { part, room: window.scrollY + window.innerHeight };
	return last.current.room;
}

function System({ record, error, retry }: { record: SystemRecord; error: unknown; retry: () => void }) {
	const bodies = useMemo(() => (record.bodies ?? []).filter(isBody), [record.bodies]);
	const art = useMemo(() => artwork(record), [record]);
	const here = useCommanderPlace();
	const now = useNow();
	const stations = usePorts(record);
	// The number on the tab has the sites that only the commander has seen, too.
	const sites = useSites(true), known = portsKnown(record, sites.data);
	const tabs: Tab<Part>[] = [
		{ id: "overview", label: "Overview", icon: "layout-grid" },
		{ id: "map", label: "System view", icon: "orbit" },
		{ id: "bodies", label: "Bodies", icon: "globe", count: bodies.length || undefined },
		{ id: "stations", label: "Ports", icon: "warehouse", count: known || undefined },
	];
	const tab = useTab(tabs);
	const room = useRoom(tab);
	const reported = milliseconds(record.updated_at);
	const main = mainStations(stations);
	const security = record.security && words(record.security);
	const eyebrow = <>{here && <span>{here.address === record.address ? "Your" : `${light(distance(here.position, record.position_ly))} from your`} last confirmed position, {seenText(here, now)}{here.gap && `.${gapText}`}</span>}<span>{light(Math.hypot(...record.position_ly))} from Sol</span></>;
	const actions = <>
		<ButtonLink look="primary" icon="orbit" to="/explorer" search={{ system: record.address } as never}>Show on the galaxy map</ButtonLink>
		<ButtonLink icon="store" to="/search" search={{ system: record.address } as never}>Search markets nearby</ButtonLink>
		<ButtonLink icon="warehouse" to="/search" search={{ mode: "stations", system: record.address } as never}>Find ports nearby</ButtonLink>
	</>;
	const title = <span className={styles.title}>{record.name}<CopyButton text={record.name} />
		<BookmarkButton place={systemPlace({ address: record.address, name: record.name, position: record.position_ly })} /></span>;
	const [controls, setControls] = useState<HTMLElement | null>(null);
	const drawn = tab === "map" && bodies.length > 0;
	return <>
		<Hero seed={record.name} title={title} art={<SystemArt name={record.name} star={art.star ?? "D"} planets={art.planets} />}
			eyebrow={eyebrow}
			lede={introduction(record, known)}
			actions={actions}
			instead={drawn && <SystemMap record={record} controls={controls} title={<>
				<h1>{title}</h1>
				<div className={styles.eyebrow}>{eyebrow}</div>
				<div className={styles.actions}>{actions}</div>
			</>} />}
			strip={<StatStrip>
				<Stat label="Population" value={record.population == null ? undefined : record.population === 0 ? "None" : people(record.population)} />
				<Stat label="Economy" value={record.economy && words(record.economy)} note={record.second_economy && record.second_economy !== "none" ? `and ${words(record.second_economy).toLowerCase()}` : undefined} />
				<Stat label="Security" value={security} />
				<Stat label="Bodies" value={bodies.length || (record.body_count === 0 ? 0 : undefined)} note={record.body_count != null && record.body_count > bodies.length ? `of ${record.body_count}` : undefined} />
				<Stat label="Last report" value={reported === undefined ? undefined : <Ago time={record.updated_at} />} />
			</StatStrip>}
			tabs={<Tabs tabs={tabs} label="Parts of the system" />} />
		<div className={styles.room} style={{ height: room }} />
		{Boolean(error) && <ErrorNotice retry={retry}>The system could not be refreshed. {explain(error)} This is what was loaded before.</ErrorNotice>}
		{reported !== undefined && now - reported > 90 * 86_400_000 && <Notice tone="quiet">The last report from here was made <Ago time={record.updated_at} />, so much of this may have changed.</Notice>}
		{tab === "map" && (drawn ? <div ref={setControls} />
			: <Empty title="Nothing to draw yet" icon="telescope">Nobody has reported a star or planet here. The first scan puts them on this map.</Empty>)}
		{tab === "bodies" && <BodiesPanel record={record} />}
		{tab === "stations" && <>
			{Boolean(sites.error) && <ErrorNotice retry={() => void sites.refetch()}>Your construction reports could not be {sites.data ? "refreshed" : "loaded"}. {explain(sites.error)} Sites that only you have seen may be missing here.</ErrorNotice>}
			<StationsPanel record={record} sites={sites.data ?? []} />
		</>}
		{tab === "overview" && <>
			<InfluencePanel record={record} />
			<Grid min="24rem">
				{record.conflicts?.length ? <Conflicts conflicts={record.conflicts} controlling={record.controlling_faction} /> : null}
				<Panel title="About the system"><Facts facts={[
					["Allegiance", record.allegiance && <WithStance kind="superpower" name={record.allegiance}>{words(record.allegiance)}</WithStance>], ["Government", record.government && words(record.government)], ["In charge", record.controlling_faction && <WithStance kind="faction" name={record.controlling_faction} />],
					["Main star", classWords({ kind: "star", class: record.star_class ?? bodies.find(({ kind }) => kind === "star")?.class })],
					["Power", record.power ? <WithStance kind="power" name={record.power}>{powerName(record.power)}{record.power_state && `, ${words(record.power_state).toLowerCase()}`}</WithStance> : record.powers?.length ? `Contested by ${count(record.powers.length, "power")}` : undefined],
					["Position", <span className={styles.position} title="Light-years from Sol">{record.position_ly.map((value, axis) => <span key={axis}><small>{"xyz"[axis]}</small> {value.toLocaleString("en", { maximumFractionDigits: 2 })}</span>)}</span>],
				]} /></Panel>
			</Grid>
			{main.length > 0 && <section className={styles.section}>
				<header><h2>Main ports</h2>{known > main.length && <ButtonLink look="quiet" to="." resetScroll={false} search={((search: object) => ({ ...search, tab: "stations" })) as never}>All {known.toLocaleString("en")} ports</ButtonLink>}</header>
				<StationCards>{main.map(station => <StationCard key={station.id} station={station} record={record} />)}</StationCards>
			</section>}
		</>}
	</>;
}

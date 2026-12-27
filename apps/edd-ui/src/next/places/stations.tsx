import { Link } from "@tanstack/react-router";
import { useId, useMemo, useState, type ReactNode } from "react";
import { Ago, Badge, Choices, Empty, Icon, Meter, Panel, StationIcon, Table, useChoice, type Column, type Option } from "../ui";
import { StanceMark } from "../stances/button";
import { classes } from "../ui/classes";
import { words } from "../words";
import { withHosts, type WithHost } from "../orrery/hosts";
import { buildOrrery } from "../orrery/orbits";
import type { Site, Station, SystemRecord } from "./api";
import { shortName } from "./body-tree";
import { buildOf, isSite, type Build } from "./construction-data";
import { arrival, count, groupOf, isBuilding, isCarrier, isDepot, portGroups, portKind, portLook, services, siteLook, siteType, stationName, stationStates } from "./names";
import styles from "./stations.module.css";
import { guessText, placeWord, placeWords, whereIs, type Where } from "./whereabouts";

export const StationLink = ({ station, className, children }: { station: Pick<Station, "id">; className?: string; children: ReactNode }) =>
	<Link to="/station/$id" params={{ id: station.id }} className={className}>{children}</Link>;

const padNames = { small: "Small pads", medium: "Medium pads", large: "Large pads" } as const;
export const PadBadge = ({ station }: { station: Pick<Station, "largest_pad"> }) => station.largest_pad ? <Badge icon="layout-grid">{padNames[station.largest_pad]}</Badge> : null;

const keyServices = services.filter(({ key }) => key);
/** What pilots look for, as a row of icons. Missing ones stay as faint outlines, so that the rows line up. It opens into the names. */
export function ServiceIcons({ station }: { station: Station }) {
	const [open, setOpen] = useState(false);
	const id = useId();
	const offered = station.services;
	if (!offered) return <span className={styles.quiet}>Services unknown</span>;
	const [has, lacks] = [true, false].map(wanted => keyServices.filter(({ id }) => offered.includes(id) === wanted).map(({ label }) => label));
	return <div className={styles.offer}>
		<button type="button" className={styles.services} aria-expanded={open} aria-controls={open ? id : undefined} aria-label={`Services of ${stationName(station)}`} onClick={() => setOpen(!open)}>
			{keyServices.map(({ id, label, icon }) => <span key={id} data-off={!offered.includes(id) || undefined} title={offered.includes(id) ? label : `Not here: ${label}`}><Icon name={icon} /></span>)}</button>
		{open && <p id={id}>{has.length ? has.join(", ") : "None of the usual services"}.{lacks.length > 0 && <span> Not here: {lacks.join(", ")}.</span>}</p>}
	</div>;
}

const ownBuild = (site?: Site) => site && buildOf(site, site);

/** What the commander saw at a site, and when. The public report below it has a time of its own. */
function OwnReport({ build }: { build: Build }) {
	const ended = build.stage === "complete" || build.stage === "failed";
	return <div className={styles.build}>
		<Meter label={ended ? "Construction" : "Built when you last docked"} value={build.progress} max={1} text={build.text} tone={build.stage === "complete" ? "ok" : build.stage === "failed" ? "danger" : "info"} />
		<small>You docked here {build.at === undefined ? "at an unknown time" : <Ago time={new Date(build.at)} />}.{build.outdated && " You have delivered more since."}{build.unread && " A newer report could not be read."}</small>
	</div>;
}

/** The ports of a system, each with its body where that is reported or can be worked out. */
export const usePorts = (record?: Pick<SystemRecord, "stations" | "bodies">) =>
	useMemo(() => withHosts(record?.stations ?? [], buildOrrery(record?.bodies ?? [])), [record?.stations, record?.bodies]);

type Port = WithHost<Station>;
/** The body that a port is at, such as `On B 4 a`. Undefined if nobody knows. */
export function placeOf(station: Port, record?: Pick<SystemRecord, "name" | "bodies">) {
	const body = station.body_id == null ? undefined : record?.bodies?.find(({ body_id }) => body_id === station.body_id);
	if (!body) return undefined;
	const word = placeWord(station);
	return <span title={station.guess && guessText(station.guess)}>{word[0]!.toUpperCase()}{word.slice(1)} {shortName(body, record!.name)}{station.guess && " (worked out)"}</span>;
}

export function StationCard({ station, site, record }: { station: Port; site?: Site; /** The system, to name the body. */ record?: SystemRecord }) {
	const state = station.state ? stationStates[station.state] ?? [words(station.state), "quiet" as const] : undefined;
	const seen = ownBuild(site);
	const build = isSite(station, seen) ? seen : undefined;
	return <article className={styles.card}>
		<header>
			<StationIcon type={portLook(station)} size="2.1rem" />
			<div><h3><StationLink station={station} className={styles.cover}>{stationName(station)}</StationLink></h3><small>{portKind(station)}{placeOf(station, record)}{state && !isDepot(station.type) && <Badge tone={state[1]}>{state[0]}</Badge>}</small></div>
			<span className={styles.far}>{arrival(station.arrival_ls) ?? <span className={styles.quiet}>Distance unknown</span>}</span>
		</header>
		{build && <OwnReport build={build} />}
		{!isDepot(station.type) && <ServiceIcons station={station} />}
		<footer>
			<PadBadge station={station} />
			{station.faction && <span className={styles.faction} title={station.faction}>{station.faction}{!isCarrier(station.type) && <StanceMark kind="faction" name={station.faction} />}</span>}
			<span className={styles.age}>{station.updated_at ? <>Reported <Ago time={station.updated_at} /></> : site ? "Nobody else reported it" : "Never reported"}</span>
		</footer>
	</article>;
}
export const StationCards = ({ children }: { children: ReactNode }) => <div className={styles.cards}>{children}</div>;

const far = (station: Station) => station.arrival_ls ?? Infinity;
const usefulness = (station: Station) => (station.services ?? []).filter(id => keyServices.some(service => service.id === id)).length;
/** Those that most pilots look for: large pads and many services first, then the nearest. */
export const mainStations = (stations: readonly Port[], most = 3) => stations.filter(station => !isBuilding(station) && ["stations", "surface"].includes(groupOf(station)))
	.toSorted((a, b) => Number(b.largest_pad === "large") - Number(a.largest_pad === "large") || usefulness(b) - usefulness(a) || far(a) - far(b)).slice(0, most);

const compact = (record: SystemRecord): Column<Port>[] => [
	{ id: "name", label: "Name", value: stationName, cell: station => <span className={styles.named}><StationIcon type={portLook(station)} /><StationLink station={station}>{stationName(station)}</StationLink></span> },
	{ id: "type", label: "Kind", value: portKind },
	{ id: "body", label: "Body", value: station => station.body_id ?? undefined, cell: station => placeOf(station, record) },
	{ id: "arrival", label: "Distance", end: true, value: station => station.arrival_ls, cell: station => arrival(station.arrival_ls) },
	{ id: "pads", label: "Largest pad", value: ({ largest_pad }) => largest_pad && ["small", "medium", "large"].indexOf(largest_pad), cell: ({ largest_pad }) => largest_pad ? words(largest_pad) : undefined },
	{ id: "services", label: "Services", cell: station => <ServiceIcons station={station} /> },
	{ id: "seen", label: "Reported", end: true, descending: true, value: station => station.updated_at, cell: station => <Ago time={station.updated_at} /> },
];

/** The construction sites that the commander has docked at and nobody else has reported. */
const unreported = ({ address, stations }: SystemRecord, sites: readonly Site[]) =>
	sites.filter(site => site.identity?.system_address === address && !stations?.some(({ id }) => id === site.market_id));
/** How many ports are known, with those that only the commander has seen. */
export const portsKnown = (record: SystemRecord, sites: readonly Site[] = []) => (record.known_stations || record.stations?.length || 0) + unreported(record, sites).length;

const wheres = ["all", "space", "ground"] as const;
/** The ports of a system by kind. Cards for places, and a table for the many settlements and carriers. */
export function StationsPanel({ record, sites }: { record: SystemRecord; sites: readonly Site[] }) {
	const known = usePorts(record), columns = useMemo(() => compact(record), [record]);
	const own = unreported(record, sites).map((site): Port => ({ id: site.market_id, name: site.identity?.station_name, type: siteType(site.identity?.station_name) }));
	const progress = new Map(sites.map(site => [site.market_id, site]));
	const stations = [...known.map(station => siteLook(station, isSite(station, ownBuild(progress.get(station.id))))), ...own];
	const at = (where?: Where) => stations.filter(station => !where || whereIs(station) === where);
	const choices = wheres.map((id): Option<typeof id> => id === "all" ? { id, label: "All", count: stations.length } : { id, label: placeWords[id].label, count: at(id).length });
	const where = useChoice(choices, "where");
	if (!stations.length) return <Panel title="Ports"><Empty title={record.population === 0 ? "No ports here" : "No ports reported"} icon="warehouse">
		{record.population === 0 ? "Nobody lives here, and nobody has seen a carrier either." : "They appear here once somebody sees or docks at one."}</Empty></Panel>;
	const shown = at(where === "all" ? undefined : where);
	return <><Choices choices={choices} label="Where the ports are" name="where" />{(record.known_stations ?? 0) > known.length && <p className={styles.quiet}>These are {known.length.toLocaleString("en")} of the {record.known_stations!.toLocaleString("en")} ports here. Search finds the others by their services.</p>}{portGroups.map(group => {
		const members = shown.filter(station => groupOf(station) === group.id).sort((a, b) => far(a) - far(b));
		if (!members.length) return null;
		const table = group.id === "ships" || group.id === "settlements" || group.id === "ground";
		return <section key={group.id} className={styles.group}>
			<h2>{group.label} <small>{members.length}</small></h2>
			{table ? <div className={classes(styles.table)}><Table label={group.label} columns={columns} rows={members} rowKey={station => station.id} sort={group.id === "ships" ? ["seen", true] : ["arrival"]} limit={25} remember={`${record.address} ${group.id}`} /></div>
				: <StationCards>{members.map(station => <StationCard key={station.id} station={station} site={progress.get(station.id)} record={record} />)}</StationCards>}
			{group.id === "ships" && <p className={styles.quiet}>Carriers move. One that was reported a while ago may be somewhere else by now.</p>}
		</section>;
	})}{!shown.length && <Empty title={where === "ground" ? "Nothing reported on the surface" : "No station in space reported"} icon="warehouse" />}
		<p className="visually-hidden">{count(shown.length, "port")}</p></>;
}

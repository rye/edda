import { Link } from "@tanstack/react-router";
import { useId, useState, type ReactNode } from "react";
import { Ago, Badge, Empty, Icon, Meter, Panel, StationIcon, Table, type Column } from "../ui";
import { classes } from "../ui/classes";
import { words } from "../words";
import type { Site, Station, SystemRecord } from "./api";
import { buildOf } from "./construction-data";
import { arrival, count, isCarrier, isDepot, otherStations, services, stationGroups, stationName, stationStates, stationType } from "./names";
import styles from "./stations.module.css";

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

export function StationCard({ station, site }: { station: Station; site?: Site }) {
	const state = station.state ? stationStates[station.state] ?? [words(station.state), "quiet" as const] : undefined;
	const build = site && buildOf(site, site);
	return <article className={styles.card}>
		<header>
			<StationIcon type={station.type} size="2.1rem" />
			<div><h3><StationLink station={station} className={styles.cover}>{stationName(station)}</StationLink></h3><small>{stationType(station.type)}{state && !isDepot(station.type) && <Badge tone={state[1]}>{state[0]}</Badge>}</small></div>
			<span className={styles.far}>{arrival(station.arrival_ls) ?? <span className={styles.quiet}>Distance unknown</span>}</span>
		</header>
		{build && <Meter label={build.stage === "building" ? "Built when you last docked" : "Construction"} value={build.progress} max={1} text={build.text} tone={build.stage === "complete" ? "ok" : build.stage === "failed" ? "danger" : "info"} />}
		{!isDepot(station.type) && <ServiceIcons station={station} />}
		<footer>
			<PadBadge station={station} />
			{station.faction && <span className={styles.faction} title={station.faction}>{station.faction}</span>}
			<Ago time={station.updated_at} unknown="Never reported" className={styles.age} />
		</footer>
	</article>;
}
export const StationCards = ({ children }: { children: ReactNode }) => <div className={styles.cards}>{children}</div>;

const far = (station: Station) => station.arrival_ls ?? Infinity;
const usefulness = (station: Station) => (station.services ?? []).filter(id => keyServices.some(service => service.id === id)).length;
/** Those that most pilots look for: large pads and many services first, then the nearest. */
export const mainStations = (stations: readonly Station[], most = 3) => stations.filter(({ type }) => !isCarrier(type) && !isDepot(type) && type !== "mega_ship" && type !== "settlement")
	.toSorted((a, b) => Number(b.largest_pad === "large") - Number(a.largest_pad === "large") || usefulness(b) - usefulness(a) || far(a) - far(b)).slice(0, most);

const compact: Column<Station>[] = [
	{ id: "name", label: "Name", value: stationName, cell: station => <span className={styles.named}><StationIcon type={station.type} /><StationLink station={station}>{stationName(station)}</StationLink></span> },
	{ id: "type", label: "Kind", value: ({ type }) => stationType(type) },
	{ id: "arrival", label: "Distance", end: true, value: station => station.arrival_ls, cell: station => arrival(station.arrival_ls) },
	{ id: "pads", label: "Largest pad", value: ({ largest_pad }) => largest_pad && ["small", "medium", "large"].indexOf(largest_pad), cell: ({ largest_pad }) => largest_pad ? words(largest_pad) : undefined },
	{ id: "services", label: "Services", cell: station => <ServiceIcons station={station} /> },
	{ id: "seen", label: "Reported", end: true, descending: true, value: station => station.updated_at, cell: station => <Ago time={station.updated_at} /> },
];

/** The stations of a system by kind. Cards for places, and a table for the many settlements and carriers. */
export function StationsPanel({ record, sites }: { record: SystemRecord; sites: readonly Site[] }) {
	const known = record.stations ?? [];
	const listed = new Set(known.map(({ id }) => id));
	// The commander can have docked at a site that nobody else has reported.
	const own = sites.filter(site => site.identity?.system_address === record.address && !listed.has(site.market_id))
		.map((site): Station => ({ id: site.market_id, name: site.identity?.station_name, type: /planetary/i.test(site.identity?.station_name ?? "") ? "planetary_construction_depot" : "space_construction_depot", updated_at: site.latest_observation?.observed_at }));
	const stations = [...known, ...own];
	const progress = new Map(sites.map(site => [site.market_id, site]));
	if (!stations.length) return <Panel title="Stations"><Empty title={record.population === 0 ? "No stations here" : "No stations reported"} icon="warehouse">
		{record.population === 0 ? "Nobody lives here, and nobody has seen a carrier either." : "They appear here once somebody sees or docks at one."}</Empty></Panel>;
	const named = new Set(stationGroups.flatMap(({ types }) => types));
	return <>{(record.known_stations ?? 0) > known.length && <p className={styles.quiet}>These are {known.length.toLocaleString("en")} of the {record.known_stations!.toLocaleString("en")} stations here. Search finds the others by their services.</p>}{[...stationGroups, otherStations].map(group => {
		const members = stations.filter(({ type }) => group === otherStations ? !type || !named.has(type) : type != null && group.types.includes(type)).sort((a, b) => far(a) - far(b));
		if (!members.length) return null;
		const table = group.id === "ships" || group.id === "settlements";
		return <section key={group.id} className={styles.group}>
			<h2>{group.label} <small>{members.length}</small></h2>
			{table ? <div className={classes(styles.table)}><Table label={group.label} columns={compact} rows={members} rowKey={station => station.id} sort={group.id === "ships" ? ["seen", true] : ["arrival"]} limit={25} /></div>
				: <StationCards>{members.map(station => <StationCard key={station.id} station={station} site={isDepot(station.type) ? progress.get(station.id) : undefined} />)}</StationCards>}
			{group.id === "ships" && <p className={styles.quiet}>Carriers move. One that was reported a while ago may be somewhere else by now.</p>}
		</section>;
	})}<p className="visually-hidden">{count(stations.length, "station")}</p></>;
}

import { useMemo, useState } from "react";
import { Ago, Badge, Choices, Empty, Facts, Has, Icon, Panel, Star, StationIcon, useChoice, type Fact, type Option } from "../ui";
import { bodyPlace } from "../bookmarks/api";
import { BookmarkButton } from "../bookmarks/button";
import { pictureOf } from "../orrery/looks";
import type { SystemBody } from "../orrery/system";
import { classes } from "../ui/classes";
import { drawnRings, Planet } from "../ui/system-art";
import { words } from "../words";
import type { WithHost } from "../orrery/hosts";
import type { Body, Station, SystemRecord } from "./api";
import styles from "./bodies.module.css";
import { belts, bodyTree, filters, genera, isBody, realRings, ringName, shortName, surfaceSignals, type BodyFilter, type Orbiting } from "./body-tree";
import { arrival, classWords, count, portKind, portLook, stationName } from "./names";
import { StationLink, usePorts } from "./stations";
import { guessText, isOnGround, placeWords } from "./whereabouts";

type Port = WithHost<Station>;
const digits = (value: number, most = 2) => value.toLocaleString("en", { maximumFractionDigits: most });

/** The body as the orrery shows it. */
export function BodyArt({ body, address, size = "2.75rem", tight }: { body: Body; address?: string; size?: string; /** Without room around it. */ tight?: boolean }) {
	const star = body.kind === "star";
	const picture = star || !body.class ? undefined : pictureOf(body as SystemBody, address);
	const rings = !!picture && drawnRings(picture).length > 0;
	// Giants are larger, and rings need room.
	const r = star ? 19 : rings && tight ? 8.5 : /giant/.test(body.class ?? "") ? rings ? 17 : 24 : rings ? 14 : !star && (body.radius_km ?? 3000) < 1500 ? 11 : 16;
	return <svg className={styles.art} viewBox={tight ? "-19 -19 38 38" : "-36 -36 72 72"} width={size} height={size} aria-hidden="true">
		{star ? <Star type={body.class ?? "D"} r={r} glow={1.85} /> : picture ? <Planet {...picture} r={r} /> : <circle r={14} fill="none" stroke="var(--line-strong)" strokeWidth="2" strokeDasharray="4 4" />}
	</svg>;
}

function Details({ body }: { body: Body }) {
	const facts: Fact[] = body.kind === "star" ? [
		["Class", classWords(body)], ["Luminosity", body.luminosity], ["Surface", body.temperature_k == null ? undefined : `${digits(body.temperature_k, 0)} K`], ["Radius", body.radius_km == null ? undefined : `${digits(body.radius_km, 0)} km`],
	] : [
		["Gravity", body.gravity_g == null ? undefined : `${digits(body.gravity_g)} g`], ["Temperature", body.temperature_k == null ? undefined : `${digits(body.temperature_k, 0)} K`],
		["Radius", body.radius_km == null ? undefined : `${digits(body.radius_km, 0)} km`], ["Atmosphere", body.atmosphere && words(body.atmosphere)], ["Volcanism", body.volcanism && words(body.volcanism)],
		["Terraforming", body.terraforming && (body.terraforming === "none" ? "Not possible" : words(body.terraforming))], ["First steps", body.claims?.footfall == null ? undefined : body.claims.footfall ? "Taken" : "Nobody yet"],
	];
	const materials = Object.entries(body.materials_percent ?? {}).sort((a, b) => b[1] - a[1]);
	const hotspots = (ring: number) => (body.signals ?? []).filter(signal => signal.ring === ring);
	const life = genera(body);
	return <div className={styles.details}>
		<Facts facts={facts} min="8rem" />
		{materials.length > 0 && <div><h4>Materials</h4><ul className={styles.materials}>{materials.map(([name, percent]) => <li key={name}><span>{words(name)}</span><b>{digits(percent, 1)}%</b></li>)}</ul></div>}
		{life.length > 0 && <div><h4>Life found</h4><p>{life.map(words).join(", ")}</p></div>}
		{([["Ring", realRings(body)], ["Belt", belts(body)]] as const).map(([title, rings]) => rings.length > 0 && <div key={title}><h4>{title}{rings.length > 1 && "s"}</h4><ul className={styles.rings}>{rings.map(ring => <li key={ring.ordinal}>
			<strong>{ringName(ring, body.name)}</strong>{ring.class && <span>{words(ring.class)}</span>}
			{hotspots(ring.ordinal).map(({ name, count }) => <Badge key={name} tone="info">{words(name)}{count ? ` ×${count}` : ""}</Badge>)}
		</li>)}</ul>{title === "Ring" && body.reserve && <p className={styles.quiet}>{words(body.reserve)} reserves</p>}</div>)}
		<p className={styles.quiet}>{body.scanned_at ? <>Scanned <Ago time={body.scanned_at} />.</> : "Eddington has no scan of it."}
			{body.claims?.mapped === false && " Not mapped yet at the last look."}</p>
	</div>;
}

function Row({ node, system, address, position, matches, stations }: { node: Orbiting; system: string; address: string; position: SystemRecord["position_ly"]; matches: (body: Body) => boolean; stations: ReadonlyMap<number, Port[]> }) {
	const { body, children } = node;
	const [open, setOpen] = useState(false);
	const inside = children.length > 0 && <ul>{children.map(child => <Row key={child.body.body_id} {...{ node: child, system, address, position, matches, stations }} />)}</ul>;
	if (!isBody(body)) return <li className={styles.pair}><span><Icon name="git-fork" />{children.length > 1 ? `${children.map(child => shortName(child.body, system)).filter(name => name !== "Shared orbit").join(" and ") || "These"} orbit each other` : "Shared orbit"}</span>{inside}</li>;
	const signals = surfaceSignals(body), rings = realRings(body), around = belts(body), ports = stations.get(body.body_id) ?? [];
	return <li>
		<details className={classes(styles.body, !matches(body) && styles.faded)} open={open} onToggle={event => { event.stopPropagation(); setOpen(event.currentTarget.open); }}>
			<summary>
				<BodyArt body={body} address={address} />
				<span className={styles.title}><strong title={body.name ?? undefined}>{shortName(body, system)}
					<BookmarkButton place={bodyPlace({ address, name: system, position }, body.body_id, body.name)} /></strong><small>{classWords(body) ?? "Class unknown"}</small></span>
				<span className={styles.marks}>
					{body.landable && <Has icon="plane-landing">Landable</Has>}
					{body.terraforming === "terraformable" && <Has icon="sprout">Terraformable</Has>}
					{rings.length > 0 && <Has icon="orbit">{count(rings.length, "ring")}</Has>}
					{around.length > 0 && <Has icon="orbit">{count(around.length, "belt")}</Has>}
					{signals.map(({ name, count: amount }) => <Has key={name} icon={name === "biological" ? "leaf" : name === "geological" ? "mountain" : "radio"}>{amount ?? ""} {name.replaceAll("_", " ")}</Has>)}
				</span>
				<span className={styles.far}>{arrival(body.arrival_ls) ?? <span className={styles.quiet}>Distance unknown</span>}</span>
				<Icon name="chevron-down" className={styles.arrow} />
			</summary>
			{open && <Details body={body} />}
		</details>
		{[false, true].map(ground => {
			const some = ports.filter(station => isOnGround(station) === ground);
			return some.length > 0 && <ul key={String(ground)} className={styles.ports} aria-label={ground ? placeWords.ground.label : placeWords.space.label}>{some.map(station => <li key={station.id}><StationIcon type={portLook(station)} size="1.25em" /><StationLink station={station}>{stationName(station)}</StationLink>
				<small title={station.guess && guessText(station.guess)}>{portKind(station)}{station.guess && (station.guess === "near" ? ", here or at a moon (worked out)" : " (worked out)")}</small></li>)}</ul>;
		})}
		{inside}
	</li>;
}

export function BodiesPanel({ record }: { record: SystemRecord }) {
	const bodies = useMemo(() => (record.bodies ?? []).filter(isBody), [record.bodies]);
	const choices = useMemo((): Option<BodyFilter | "all">[] => [{ id: "all", label: "All", count: bodies.length },
		...(Object.keys(filters) as BodyFilter[]).map(id => ({ id, label: filters[id].label, count: bodies.filter(filters[id].test).length }))], [bodies]);
	const filter = useChoice(choices, "show");
	const tree = useMemo(() => bodyTree(record.bodies ?? []), [record.bodies]);
	const placed = usePorts(record);
	const stations = useMemo(() => {
		const byBody = new Map<number, Port[]>();
		for (const station of placed) if (station.body_id != null) byBody.set(station.body_id, [...byBody.get(station.body_id) ?? [], station]);
		return byBody;
	}, [placed]);
	if (!bodies.length) return <Panel title="Bodies"><Empty title="No bodies reported" icon="orbit">Its stars, planets and moons appear here once somebody does.</Empty></Panel>;
	const missing = record.body_count == null ? undefined : record.body_count - bodies.length;
	return <Panel title="Bodies" note={missing === undefined ? `${count(bodies.length, "body", "bodies")} reported. Nobody has reported how many there are.` : missing > 0 ? `${bodies.length} of ${count(record.body_count!, "body", "bodies")}. Eddington has no report about the other ${missing === 1 ? "one" : missing}.` : `All ${bodies.length} have been reported.`}>
		<div className={styles.filters}><Choices choices={choices} label="Bodies to bring out" name="show" /></div>
		<ul className={styles.tree}>{tree.map(node => <Row key={node.body.body_id} node={node} system={record.name} address={record.address} position={record.position_ly} stations={stations} matches={filter === "all" ? () => true : filters[filter].test} />)}</ul>
	</Panel>;
}

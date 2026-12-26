/**
 * What orbits what, as a flat map: planets to the right of their star in order, moons
 * below their planet, and what orbits a moon to the right of it again. Sizes give an
 * order and no more. Lists inside lists, so it reads the same without the picture.
 */
import { memo, type ReactNode } from "react";
import { Disc } from "./disc";
import { className, ringClass, stationType } from "./facts";
import { StationIcon } from "./station-icon";
import { kmPerAu, type Entry, type SystemModel, type SystemStation } from "./system";

type Props = { model: SystemModel; selected: number; select: (index: number) => void };
/** How many stations a body shows before the rest is only counted. */
const mostStations = 4;

function Stations({ stations, all }: { stations: readonly SystemStation[]; all: boolean }) {
	const shown = all || stations.length <= mostStations + 1 ? stations : stations.slice(0, mostStations);
	return <>{shown.map(station => <li key={`s${station.id}`} className="orr-map-station" title={stationType(station)}>
		<StationIcon station={station} /><span>{station.name ?? "Unnamed station"}</span>
	</li>)}{shown.length < stations.length && <li className="orr-map-station"><span>and {stations.length - shown.length} more</span></li>}</>;
}

function Body({ entry, selected, select, model }: Props & { entry: Entry }) {
	const node = model.orrery.nodes[entry.index]!;
	return <button type="button" className="orr-map-body" data-kind={entry.moon ? "moon" : entry.kind} aria-pressed={entry.index === selected} title={entry.fullName} onClick={() => select(entry.index)}>
		<span className="orr-map-disc"><Disc entry={entry} /></span>
		<span className="orr-map-text"><strong>{entry.name}</strong><small>{className(entry.body)}</small>
			{node.parent < 0 && entry.kind !== "star" && entry.body.parent_id != null && <small>What it orbits is unknown</small>}</span>
	</button>;
}

/** Whether a star is among what orbits here, however far down. */
const hasStar = (model: SystemModel, index: number): boolean => {
	const entry = model.entries[index]!;
	return entry.kind === "star" || entry.kind === "barycenter" && entry.children.some(child => hasStar(model, child));
};

/** The bodies that circle a barycenter as a pair, such as `A + B`. */
function around(model: SystemModel, index: number): string {
	const { children, name } = model.entries[index]!;
	const pair = children.filter(child => model.orrery.nodes[child]!.partner >= 0);
	const named = (pair.length ? pair : children.slice(0, 2)).map(child => model.entries[child]!.kind === "barycenter" ? around(model, child) : model.entries[child]!.name);
	return named.length ? named.join(" + ") : name;
}

/** A moon and below it what orbits it, or a pair of them. */
function Moon(props: Props & { index: number }): ReactNode {
	const { model, index } = props;
	const entry = model.entries[index]!;
	const below = entry.children.map(child => <Moon key={child} {...props} index={child} />);
	if (entry.kind === "barycenter") return <li className="orr-map-pair" data-way="down"><ul aria-label={`Pair ${around(model, index)}`}>{below}</ul></li>;
	return <li className="orr-map-moon"><Body {...props} entry={entry} />
		{(below.length > 0 || entry.stations.length > 0) && <ul className="orr-map-row" aria-label={`Around ${entry.name}`}>
			<Stations stations={entry.stations} all={index === props.selected} />{below}</ul>}
	</li>;
}

/** A planet with its moons below, or a pair of planets side by side. */
function Planet(props: Props & { index: number }): ReactNode {
	const { model, index } = props;
	const entry = model.entries[index]!;
	if (entry.kind === "barycenter") {
		return <li className="orr-map-pair"><ul aria-label={`Pair ${around(model, index)}`}>{entry.children.map(child => <Planet key={child} {...props} index={child} />)}</ul></li>;
	}
	return <li className="orr-map-planet"><Body {...props} entry={entry} />
		{(entry.children.length > 0 || entry.stations.length > 0) && <ul className="orr-map-column" aria-label={`Around ${entry.name}`}>
			<Stations stations={entry.stations} all={index === props.selected} />
			{entry.children.map(child => <Moon key={child} {...props} index={child} />)}</ul>}
	</li>;
}

/** A star, or the middle of some, with what orbits it to the right. Further stars get rows of their own below. */
function Star(props: Props & { index: number }): ReactNode {
	const { model, index } = props;
	const entry = model.entries[index]!;
	const { nodes } = model.orrery;
	const stars = entry.children.filter(child => hasStar(model, child));
	const belts = entry.belts.map(belt => ({ at: (belt.inner_radius_km! + belt.outer_radius_km!) / 2 / kmPerAu, item:
		<li key={`b${belt.ordinal}`} className="orr-map-belt" title={belt.name ?? undefined}><span>{ringClass(belt)} belt</span></li> }));
	const planets = entry.children.filter(child => !stars.includes(child)).map(child => ({
		at: Number.isFinite(nodes[child]!.semiMajorAxis) ? nodes[child]!.semiMajorAxis : Infinity, item: <Planet key={child} {...props} index={child} />,
	}));
	const row = [...belts, ...planets].sort((a, b) => a.at - b.at).map(({ item }) => item);
	const barycenter = entry.kind === "barycenter";
	return <li className="orr-map-star" data-kind={entry.kind}>
		{barycenter && stars.length > 0 && <ul className="orr-map-stars" aria-label={`Stars that circle each other: ${around(model, index)}`}>{stars.map(child => <Star key={child} {...props} index={child} />)}</ul>}
		{(!barycenter || row.length > 0) && <div className="orr-map-line">
			{barycenter ? <span className="orr-map-middle">Around {around(model, index)}</span> : <Body {...props} entry={entry} />}
			{(row.length > 0 || entry.stations.length > 0) && <ul className="orr-map-row" aria-label={`Around ${barycenter ? around(model, index) : entry.name}`}>
				<Stations stations={entry.stations} all={index === props.selected} />{row}</ul>}
		</div>}
		{!barycenter && stars.length > 0 && <ul className="orr-map-stars" aria-label={`Stars around ${entry.name}`}>{stars.map(child => <Star key={child} {...props} index={child} />)}</ul>}
	</li>;
}

export const SystemMap = memo(function SystemMap(props: Props) {
	const { nodes } = props.model.orrery;
	const tops = nodes.flatMap((node, index) => node.parent < 0 ? [index] : []);
	const stars = tops.filter(index => hasStar(props.model, index));
	const lost = tops.filter(index => !stars.includes(index));
	return <>
		<ul className="orr-map-top">{stars.map(index => <Star key={index} {...props} index={index} />)}</ul>
		{lost.length > 0 && <ul className="orr-map-row orr-map-lost" aria-label="Bodies of which nobody has reported what they orbit">{lost.map(index => <Planet key={index} {...props} index={index} />)}</ul>}
	</>;
});

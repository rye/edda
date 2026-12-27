import { useEffect, useState } from "react";
import { Link } from "@tanstack/react-router";
import type { Listen } from "./controls";
import { Disc, PairDisc } from "./disc";
import { bodyFacts, kindName, onSurface, pairDistance, pairPeriod, placeNote, ringFacts, scanAge, stationType, surfaceSignals } from "./facts";
import { speedFor, type Clock } from "./settings";
import { StationIcon } from "./station-icon";
import type { SystemModel, SystemStation } from "./system";

export function StationList({ stations }: { stations: readonly SystemStation[] }) {
	return <ul className="orr-stations">{stations.map(station => <li key={station.id}>
		<StationIcon station={station} />
		<span><Link to="/station/$id" params={{ id: station.id }}>{station.name ?? "Unnamed station"}</Link><small>{stationType(station)}{onSurface(station) ? " on the surface" : ""}</small></span>
	</li>)}</ul>;
}

/** How sure the place of a body is depends on the time that the orrery shows. */
function PlaceNote({ model, index, listen }: { model: SystemModel; index: number; listen: Listen }) {
	const [time, setTime] = useState(Date.now);
	const note = placeNote(model, index, time);
	useEffect(() => listen(({ clock }) => setTime(before => placeNote(model, index, before) === placeNote(model, index, clock.time) ? before : clock.time)), [listen, model, index]);
	return note && <p className="orr-note">{note}</p>;
}

/** How far apart two stars are at the time that the orrery shows. */
function PairDistance({ model, index, listen, orrery }: { model: SystemModel; index: number; listen: Listen; orrery: boolean }) {
	const [time, setTime] = useState(Date.now);
	useEffect(() => orrery ? listen(({ clock }) => setTime(before => pairDistance(model, index, before)?.value === pairDistance(model, index, clock.time)?.value ? before : clock.time)) : setTime(Date.now()), [listen, model, index, orrery]);
	const fact = pairDistance(model, index, time);
	return fact && <div><dt>{fact.label}</dt><dd title={fact.title}>{fact.value}</dd></div>;
}

/** Lets the time pass so fast that one can see the two move. */
function Watch({ days, setClock, listen }: { days: number; setClock: (change: Partial<Clock>) => void; listen: Listen }) {
	const [fast, setFast] = useState(false);
	const rate = speedFor(days);
	useEffect(() => listen(({ clock }) => setFast(clock.playing && clock.rate === rate)), [listen, rate]);
	return <button type="button" className="orr-watch" onClick={() => {
		setClock(fast ? { time: Date.now(), rate: 1, playing: true } : { rate, playing: true });
		setFast(!fast);
	}}>{fast ? "Back to now" : "Watch them move"}</button>;
}

export function FactsPanel({ model, index, select, close, orrery, listen, setClock }: {
	model: SystemModel; index: number; select: (index: number) => void; close: () => void; orrery: boolean; listen: Listen;
	/** Not there as long as nothing can move. */
	setClock?: (change: Partial<Clock>) => void;
}) {
	const entry = model.entries[index]!;
	const { body, stations } = entry;
	const { signals, genera } = surfaceSignals(body);
	const rings = ringFacts(entry);
	const age = scanAge(body);
	const { parent } = model.orrery.nodes[index]!;
	const host = parent >= 0 && (model.entries[parent]!.kind !== "barycenter" || model.entries[parent]!.pair) ? model.entries[parent] : undefined;
	const link = (at: number) => <button type="button" className="orr-link" onClick={() => select(at)}>{model.entries[at]!.name}</button>;
	const days = entry.pair && pairPeriod(model, index);
	return <section className="orr-facts" aria-label={`About ${entry.fullName}`}>
		<header>
			{entry.pair ? <PairDisc model={model} index={index} size={3.2} /> : <Disc entry={entry} size={entry.rings.length ? 2.3 : 3.2} />}
			<div>
				<h3>{entry.fullName}</h3>
				<p>{kindName(model, index)}</p>
				{entry.pair && <p>Made of {link(entry.pair[0])} and {link(entry.pair[1])}</p>}
				{host && <p>Orbits {host.pair?.includes(index) && "in "}{link(host.index)}</p>}
			</div>
			<button type="button" className="orr-close" aria-label="Close" onClick={close}>×</button>
		</header>
		{orrery && setClock && days && <Watch key={index} days={days} setClock={setClock} listen={listen} />}
		{orrery && <PlaceNote model={model} index={index} listen={listen} />}
		<dl>{entry.pair && <PairDistance model={model} index={index} listen={listen} orrery={orrery} />}{bodyFacts(model, index).map(({ label, value, title }) => <div key={label}><dt>{label}</dt><dd title={title}>{value}</dd></div>)}</dl>
		{(signals.length > 0 || genera.length > 0) && <section><h4>Signals</h4>
			{signals.length > 0 && <p>{signals.join(", ")}</p>}
			{genera.length > 0 && <p><small>Life found:</small> {genera.join(", ")}</p>}
		</section>}
		{rings.length > 0 && <section><h4>{rings.length === 1 ? "Ring" : "Rings"}</h4>
			<ul>{rings.map(ring => <li key={ring.name}><strong>{ring.name}</strong> {ring.kind}<small>{ring.span}</small>
				{ring.hotspots.length > 0 && <small className="orr-hot">Hotspots: {ring.hotspots.join(", ")}</small>}
			</li>)}</ul>
		</section>}
		{entry.belts.length > 0 && <section><h4>{entry.belts.length === 1 ? "Belt" : "Belts"}</h4>
			<ul>{ringFacts({ ...entry, rings: entry.belts }).map(belt => <li key={belt.name}><strong>{belt.name}</strong> {belt.kind}</li>)}</ul>
		</section>}
		{stations.length > 0 && <section><h4>{stations.length === 1 ? "Station" : "Stations"}</h4><StationList stations={stations} /></section>}
		{age && <p className="orr-age" title={age.title}>{age.label} {age.value}</p>}
	</section>;
}

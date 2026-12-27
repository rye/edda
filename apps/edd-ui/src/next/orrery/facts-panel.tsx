import { useEffect, useState } from "react";
import { Link } from "@tanstack/react-router";
import type { Listen } from "./controls";
import { Disc } from "./disc";
import { bodyFacts, className, onSurface, placeNote, ringFacts, scanAge, stationType, surfaceSignals } from "./facts";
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

export function FactsPanel({ model, index, select, close, orrery, listen }: {
	model: SystemModel; index: number; select: (index: number) => void; close: () => void; orrery: boolean; listen: Listen;
}) {
	const entry = model.entries[index]!;
	const { body, stations } = entry;
	const { signals, genera } = surfaceSignals(body);
	const rings = ringFacts(entry);
	const age = scanAge(body);
	const { parent } = model.orrery.nodes[index]!;
	const host = parent >= 0 && model.entries[parent]!.kind !== "barycenter" ? model.entries[parent] : undefined;
	return <section className="orr-facts" aria-label={`About ${entry.fullName}`}>
		<header>
			<Disc entry={entry} size={entry.rings.length ? 2.3 : 3.2} />
			<div>
				<h3>{entry.fullName}</h3>
				<p>{className(body)}</p>
				{host && <p>Orbits <button type="button" className="orr-link" onClick={() => select(host.index)}>{host.name}</button></p>}
			</div>
			<button type="button" className="orr-close" aria-label="Close" onClick={close}>×</button>
		</header>
		{orrery && <PlaceNote model={model} index={index} listen={listen} />}
		<dl>{bodyFacts(model, index).map(({ label, value, title }) => <div key={label}><dt>{label}</dt><dd title={title}>{value}</dd></div>)}</dl>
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

import { Disc } from "./disc";
import { bodyFacts, className, onSurface, placeNote, ringFacts, scanAge, stationType, surfaceSignals } from "./facts";
import { lightSeconds } from "./settings";
import { StationIcon } from "./station-icon";
import type { SystemModel, SystemStation } from "./system";

export function StationList({ stations }: { stations: readonly SystemStation[] }) {
	return <ul className="orr-stations">{stations.map(station => <li key={station.id}>
		<StationIcon station={station} />
		<span>{station.name ?? "Unnamed station"}<small>{stationType(station)}{onSurface(station) ? " on the surface" : ""}</small></span>
	</li>)}</ul>;
}

export function FactsPanel({ model, index, select, close, orrery }: {
	model: SystemModel; index: number; select: (index: number) => void; close: () => void; orrery: boolean;
}) {
	const entry = model.entries[index]!;
	const { body, stations } = entry;
	const { signals, genera } = surfaceSignals(body);
	const rings = ringFacts(entry);
	const age = scanAge(body);
	const note = placeNote(model, index);
	const { parent } = model.orrery.nodes[index]!;
	const host = parent >= 0 && model.entries[parent]!.kind !== "barycenter" ? model.entries[parent] : undefined;
	return <section className="orr-facts" aria-label={`About ${entry.fullName}`}>
		<header>
			<Disc entry={entry} size={entry.rings.length ? 2.3 : 3.2} />
			<div>
				<h3>{entry.fullName}</h3>
				<p>{className(body)}{host && <> · orbits <button type="button" className="orr-link" onClick={() => select(host.index)}>{host.name}</button></>}</p>
			</div>
			<button type="button" className="orr-close" aria-label="Close" onClick={close}>×</button>
		</header>
		{note && orrery && <p className="orr-note">{note}</p>}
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

export function FreeStations({ stations }: { stations: readonly SystemStation[] }) {
	return stations.length ? <section className="orr-free"><h3>Stations without a known body</h3>
		<ul className="orr-stations">{stations.map(station => <li key={station.id}><StationIcon station={station} />
			<span>{station.name ?? "Unnamed station"}<small>{stationType(station)}{station.arrival_ls != null && ` · ${lightSeconds(station.arrival_ls)}`}</small></span>
		</li>)}</ul></section> : null;
}

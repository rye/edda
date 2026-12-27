import { useCallback, useEffect, useState, type MouseEvent } from "react";
import { Link } from "@tanstack/react-router";
import type { Listen } from "./controls";
import { Disc, PairDisc } from "./disc";
import { blurredPair, bodyFacts, kindName, pairDistance, pairMoves, pairNote, pairOrbit, pairPeriod, placeNote, ringFacts, scanAge, surfaceSignals, type Fact } from "./facts";
import { isLive, realTime, speedFor, type Clock } from "./settings";
import { CopyButton } from "../ui/copy";
import { portKind, stationName } from "../places/names";
import { guessText, whereIs } from "../places/whereabouts";
import { StationIcon } from "./station-icon";
import type { SystemModel, SystemStation } from "./system";

export function StationList({ stations }: { stations: readonly SystemStation[] }) {
	return <ul className="orr-stations">{stations.map(station => <li key={station.id}>
		<StationIcon station={station} />
		<span><Link to="/station/$id" params={{ id: station.id }}>{stationName(station)}</Link><small>{portKind(station)}</small>{station.guess && <small>{guessText(station.guess)}</small>}</span>
	</li>)}</ul>;
}

/** The time and speed that the orrery shows, and whether the selected body is too fast for it, again whenever that changes what `say` says about it. */
function useClock(listen: Listen | undefined, say: (time: number, rate: number, left: boolean) => unknown) {
	const [{ time, rate, left }, set] = useState(() => ({ time: Date.now(), rate: 0, left: false }));
	useEffect(() => listen ? listen(({ clock, left }) => {
		const next = { time: clock.time, rate: clock.playing ? clock.rate : 0, left: left.selected };
		set(before => say(before.time, before.rate, before.left) === say(next.time, next.rate, next.left) ? before : next);
	}) : set({ time: Date.now(), rate: 0, left: false }), [listen, say]);
	return [time, rate, left] as const;
}

/** How sure the place of a body is depends on the time that the orrery shows. */
function PlaceNote({ model, index, listen }: { model: SystemModel; index: number; listen: Listen }) {
	const say = useCallback((time: number, rate: number, left: boolean) => placeNote(model, index, time, rate, left), [model, index]);
	const note = say(...useClock(listen, say));
	return note && <p className="orr-note">{note}</p>;
}

const Facts = ({ facts }: { facts: readonly Fact[] }) => facts.map(({ label, value, title }) => <div key={label}><dt>{label}</dt><dd title={title}>{value}</dd></div>);

/** How far apart two stars are at the time that the orrery shows. */
function PairDistance({ model, index, listen, orrery }: { model: SystemModel; index: number; listen: Listen; orrery: boolean }) {
	// A number that changes too fast to read says nothing.
	const fact = useCallback((time: number, rate: number) => rate && blurredPair(model, index, rate) >= 0 ? undefined : pairDistance(model, index, time), [model, index]);
	const say = useCallback((time: number, rate: number) => fact(time, rate)?.value, [fact]);
	const [time, rate] = useClock(orrery ? listen : undefined, say), now = fact(time, rate);
	return now && <Facts facts={[now]} />;
}

/** Lets the time pass so fast that one can see the two of a pair move, and leads back from any other time to the real one. */
function Passing({ days, setClock, listen }: { days?: number; setClock: (change: Partial<Clock>) => void; listen: Listen }) {
	const [{ live, rate }, set] = useState({ live: true, rate: 1 });
	useEffect(() => listen(({ clock }) => {
		const next = { live: isLive(clock), rate: clock.playing ? clock.rate : 0 };
		set(before => before.live === next.live && before.rate === next.rate ? before : next);
	}), [listen]);
	const wanted = days ? speedFor(days) : undefined, waits = wanted !== undefined && (live || rate !== wanted);
	if (live && !waits) return null;
	const change = (next: Partial<Clock>, goes: boolean, { currentTarget }: MouseEvent<HTMLElement>) => {
		// The keyboard stays in the panel when the button that it is on goes.
		if (goes) currentTarget.closest<HTMLElement>(".orr-facts")?.focus({ preventScroll: true });
		setClock(next);
		set({ live: !!next.time, rate: next.rate! });
	};
	return <div className="orr-passing">
		{/* While there is one button, it is the same one, so that whoever pressed it can press it again. */}
		{waits && <button key={live ? "one" : "watch"} type="button" onClick={event => change({ rate: wanted, playing: true }, !live, event)}>Watch them move</button>}
		{!live && <button key={waits ? "back" : "one"} type="button" onClick={event => change(realTime(), !wanted || waits, event)}>Back to now</button>}
	</div>;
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
	const days = pairMoves(model, index) ? pairPeriod(model, index) : undefined;
	const mismatch = pairNote(model, index), trip = pairOrbit(model, index);
	return <section className="orr-facts" tabIndex={-1} aria-label={`About ${entry.fullName}`}>
		<header>
			{entry.pair ? <PairDisc model={model} index={index} size={3.2} /> : <Disc entry={entry} size={entry.rings.length ? 2.3 : 3.2} />}
			<div>
				<h3>{entry.fullName}{!entry.pair && <CopyButton text={entry.fullName} />}</h3>
				<p>{kindName(model, index)}</p>
				{entry.pair && <p>Made of {link(entry.pair[0])} and {link(entry.pair[1])}</p>}
				{host && <p>Orbits {host.pair?.includes(index) && "in "}{link(host.index)}</p>}
			</div>
			<button type="button" className="orr-close" aria-label="Close" onClick={close}>×</button>
		</header>
		{orrery && setClock && <Passing days={days} setClock={setClock} listen={listen} />}
		{orrery && <PlaceNote model={model} index={index} listen={listen} />}
		{mismatch && <p className="orr-note">{mismatch}</p>}
		<dl>{entry.pair && <PairDistance model={model} index={index} listen={listen} orrery={orrery} />}<Facts facts={bodyFacts(model, index)} /></dl>
		{entry.pair && <p className="orr-term">Their barycenter is the point that {entry.pair.every(at => model.entries[at]!.kind === "star") ? "both stars" : "both of them"} circle.</p>}
		{trip && <section><h4>Around {trip.around}</h4><dl><Facts facts={trip.facts} /></dl></section>}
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
		{([["space", "In space"], ["ground", "On the surface"], [undefined, "Ports"]] as const).map(([where, title]) => {
			const some = stations.filter(station => whereIs(station) === where);
			return some.length > 0 && <section key={title}><h4>{title}</h4><StationList stations={some} /></section>;
		})}
		{age && <p className="orr-age" title={age.title}>{age.label} {age.value}</p>}
	</section>;
}

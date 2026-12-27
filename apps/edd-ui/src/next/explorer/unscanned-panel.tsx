// The "Exploration potential" panel: the nearest stars without a scan on file, and the way to the estimates of unlisted systems.
import { useQuery } from "@tanstack/react-query";
import { useEffect, useId, useRef, useState } from "react";
import { number, type Credentials } from "../feeds";
import { systemPlace } from "../bookmarks/api";
import { BookmarkButton } from "../bookmarks/button";
import { classWords } from "../places/names";
import { runSearch, SearchFailure } from "../search-api";
import { Ago, Button, CopyButton, Icon } from "../ui";
import type { Vec3 } from "./camera";
import { failureText } from "./expedition/areas";
import { ly, nameOf } from "./expedition/words";
import { shareStops } from "./splat";
import type { TileCache } from "./tile-cache";
import type { Manifest } from "./tile-format";
import type { Toggle } from "./toolbar";
import { knowsScans, nearestUnscanned, placeOf, type Near, type Places, type Unscanned } from "./unscanned";

const nowhere: readonly Unscanned[] = [];
const nearLabels: Record<Near, string> = { spot: "The spot I pressed", commander: "My position", view: "Middle of the view" };
const nearText: Record<Near, string> = { spot: "the spot that you pressed", commander: "your last confirmed position", view: "the middle of the view" };
const placeText = ({ x, y, z }: Vec3) => `X ${number(Math.round(x))} · Y ${number(Math.round(y))} · Z ${number(Math.round(z))}`;

/** What the colors mean, in short. */
export const unscannedRamp = { title: "Stars without a scan", stops: shareStops, ends: ["Most are scanned", "None are"] };
export const UnscannedLegend = ({ known }: { known: boolean }) => <>
	<p className="readout">Brighter means more stars that nobody shared a scan of, per square light year of the view. The color is their share of the known stars there, so a crowded place where most are scanned stays dark blue.</p>
	<p className="readout">Up close, a large bright point is a star without a scan, and a small dark one was scanned. Four corners with a number are around the stars of the list.</p>
	{!known && <OldMap />}
</>;
const OldMap = () => <p className="readout">The map wasn’t updated for this yet. It shows only the stars without a dated visit, most of them known from plotted routes, and leaves out those that somebody visited without a scan.</p>;

/** How long the view has to be still before the catalog is read. */
export const stillMs = 700;
interface Asked { near: Near; at: Vec3 }
const same = (a: Asked, b: Asked) => a.near === b.near && a.at.x === b.at.x && a.at.y === b.at.y && a.at.z === b.at.z;

/** The place to search from: once the view is still, and the last one while nobody can see the list. */
function useAsked(wanted: Asked, listening: boolean) {
	const [asked, setAsked] = useState(wanted);
	const changed = !same(asked, wanted), latest = useRef(wanted);
	latest.current = wanted;
	const { near, at: { x, y, z } } = wanted;
	useEffect(() => {
		if (!listening || !changed) return;
		const timer = setTimeout(() => setAsked(latest.current), near === "view" ? stillMs : 0);
		return () => clearTimeout(timer);
	}, [listening, changed, near, x, y, z]);
	return { asked, waiting: listening && changed };
}

export function UnscannedPanel({ tiles, places, near: chosen, setNear, credentials, covered, show, fly, plan, estimates }: {
	/** Undefined while the map has no single systems. */
	tiles?: { generation: string; manifest: Manifest; cache: TileCache };
	places: Places;
	near?: Near;
	setNear: (near: Near) => void;
	credentials: Credentials;
	/** Something else is in the place of the panel. */
	covered: boolean;
	/** Marks these on the map, in the order of the list. */
	show: (stars: readonly Unscanned[]) => void;
	fly: (star: Unscanned) => void;
	/** Opens the planner of a trip to these. */
	plan: (stars: readonly Unscanned[]) => void;
	estimates: Toggle;
}) {
	const heading = useId(), details = useId(), hint = useId();
	const { revision, onRefused } = credentials;
	// It would cover half of the map of a phone.
	const [open, setOpen] = useState(() => !window.matchMedia?.("(width < 52rem)").matches);
	const wanted = placeOf(places, chosen), listening = open && !covered;
	const { asked: { near, at }, waiting } = useAsked({ near: wanted, at: places[wanted]! }, listening);
	useEffect(() => { if (places.spot) setOpen(true); }, [places.spot]);
	// In a crowd where all are scanned, the nearest one can be behind many tiles. Those that were read are still there when it goes on.
	const place = `${at.x} ${at.y} ${at.z}`;
	const [farther, setFarther] = useState<{ place: string; times: number }>();
	const times = farther?.place === place ? farther.times : 1;
	const query = useQuery({
		queryKey: ["explorer-unscanned", revision, tiles?.generation, place, times],
		enabled: !!tiles && listening && !waiting,
		queryFn: ({ signal }) => nearestUnscanned({ center: at, effort: times, manifest: tiles!.manifest, loadTile: key => tiles!.cache.load(key) }, request => runSearch(request, signal, credentials)),
		staleTime: 300_000, gcTime: 300_000, retry: false, networkMode: "always", refetchOnWindowFocus: false, refetchOnReconnect: false,
	});
	const refused = query.error instanceof SearchFailure && query.error.reason === "unauthorized";
	useEffect(() => { if (refused) onRefused?.(); }, [refused, onRefused]);
	const found = query.data, stars = found?.stars ?? nowhere;
	useEffect(() => show(stars), [stars, show]);
	useEffect(() => () => show(nowhere), [show]);
	const end = found?.onlyWithinLy, searching = !!tiles && (waiting || query.isFetching);
	const result = !tiles ? "The list needs the detailed map, which is not ready yet."
		: query.error ? failureText(query.error)
		: !found ? ""
		: !stars.length ? found.gap ? `None found${end === undefined ? "" : ` within ${ly(Math.floor(end))}`}, but a part of the map could not be read.`
			: end !== undefined ? `None within ${ly(Math.floor(end))}. There can be some farther away.` : "There is none on the map."
		: `The ${stars.length === 1 ? "one" : number(stars.length)} nearest to ${nearText[near]}${end === undefined ? "" : `. The search ended ${ly(Math.floor(end))} away`}`;
	return <section className="panel explorer-nearest" aria-labelledby={heading}>
		<h2 id={heading}><button type="button" aria-expanded={open} aria-controls={details} onClick={() => setOpen(!open)}>
			Exploration potential<Icon name={open ? "chevron-up" : "chevron-down"} /></button></h2>
		{listening && searching && <p className="caption">Looking for the nearest…</p>}
		<p className="caption" role="status">{listening && !searching && result}</p>
		<div id={details} hidden={!open}>{open && <>
			{found?.gap && stars.length > 0 && <p className="readout">A part of the map could not be read, so some near ones can be missing here.</p>}
			<p className="readout">Nobody has shared a scan of these stars. Others may have been there without sharing it, so a first discovery is a chance and not a promise.</p>
			{tiles && !knowsScans(tiles.manifest) && <OldMap />}
			{tiles?.manifest.unscanned?.check === "totals" && <p className="readout">The light also counts stars that were scanned before anybody reported how many bodies they have. The list leaves those out.</p>}
			<div className="controls">
				<label>Near <select value={wanted} onChange={event => setNear(event.target.value as Near)}>
					{(["spot", "commander", "view"] as const).filter(one => places[one]).map(one => <option key={one} value={one}>{nearLabels[one]}</option>)}
				</select></label>
				<span className="readout">{placeText(places[wanted]!)}</span>
			</div>
			{!places.spot && <p className="readout">Press a spot on the map to look there.</p>}
			{query.error && !searching && <Button onClick={() => void query.refetch()}>Try again</Button>}
			{end !== undefined && !searching && <Button onClick={() => setFarther({ place, times: times + 1 })}>Look farther</Button>}
			{stars.length > 0 && <>
				{found!.unread && <p className="readout">Their names could not be read now. Some may have been scanned since the map was built.</p>}
				<ol className="explorer-unscanned" aria-label="Nearest stars without a scan">{stars.map((star, i) => <li key={star.address}>
					<div><strong>{i + 1}. {nameOf(star)}</strong>{star.name && <CopyButton text={star.name} />}
						<BookmarkButton place={systemPlace({ ...star, position: [star.position.x, star.position.y, star.position.z] })} /></div>
					<div><small>{ly(star.distanceLy)} · {star.star ? classWords({ class: star.star, kind: "star" }) : "star class unknown"} · {star.routeOnly ? "known only from a plotted route"
						: star.seenAt ? <>visited <Ago time={star.seenAt} /></> : star.undated ? "no dated visit" : "visited"}</small>
						<Button look="quiet" aria-label={`Fly to ${nameOf(star)}`} onClick={() => fly(star)}>Fly there</Button></div>
				</li>)}</ol>
				<div className="controls"><Button icon="flag" data-plan-trip onClick={() => plan(stars)}>Plan expedition to these</Button></div>
			</>}
			<label className="explorer-unscanned-more"><input type="checkbox" checked={estimates.on} onChange={estimates.toggle} aria-describedby={hint} /> Estimate unlisted systems</label>
			<p id={hint} className="readout">Advanced. Guesses where systems are missing from the catalog altogether, from gaps in their numbered names. Nobody knows where such a system is.</p>
		</>}</div>
	</section>;
}

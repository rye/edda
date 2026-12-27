// The "Exploration potential" panel: the nearest stars without a scan on file, and the way to the estimates of unlisted systems.
import { useQuery } from "@tanstack/react-query";
import { useEffect, useId, useState } from "react";
import { number, type Credentials } from "../feeds";
import { classWords } from "../places/names";
import { runSearch, SearchFailure } from "../search-api";
import { Ago, Badge, Button, CopyButton, Icon } from "../ui";
import type { Vec3 } from "./camera";
import { failureText } from "./expedition/areas";
import { ly, nameOf } from "./expedition/words";
import { shareStops } from "./splat";
import { defaultStaleTileBudget } from "./stale";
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
	<p className="readout">Up close, a large bright point is a star without a scan, and a small dark one was scanned.</p>
	{!known && <OldMap />}
</>;
const OldMap = () => <p className="readout">The map wasn’t updated for this yet. It shows only the stars that are known from plotted routes alone, and leaves out those that somebody visited without a scan.</p>;

export function UnscannedPanel({ tiles, places, near: chosen, setNear, credentials, show, fly, plan, estimates }: {
	/** Undefined while the map has no single systems. */
	tiles?: { generation: string; manifest: Manifest; cache: TileCache };
	places: Places;
	near?: Near;
	setNear: (near: Near) => void;
	credentials: Credentials;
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
	const near = placeOf(places, chosen), at = places[near]!;
	useEffect(() => { if (places.spot) setOpen(true); }, [places.spot]);
	// In a crowd where all are scanned, the nearest one can be behind many tiles. Those that were read are still there when it goes on.
	const [farther, setFarther] = useState<{ at: Vec3; times: number }>();
	const times = farther?.at === at ? farther.times : 1;
	const query = useQuery({
		queryKey: ["explorer-unscanned", revision, tiles?.generation, at.x, at.y, at.z, times],
		enabled: !!tiles,
		queryFn: ({ signal }) => nearestUnscanned({ center: at, tileBudget: times * defaultStaleTileBudget, manifest: tiles!.manifest, loadTile: key => tiles!.cache.load(key) }, request => runSearch(request, signal, credentials)),
		staleTime: 300_000, gcTime: 300_000, retry: false, networkMode: "always", refetchOnWindowFocus: false, refetchOnReconnect: false,
	});
	const refused = query.error instanceof SearchFailure && query.error.reason === "unauthorized";
	useEffect(() => { if (refused) onRefused?.(); }, [refused, onRefused]);
	const found = query.data, stars = found?.stars ?? nowhere;
	useEffect(() => show(stars), [stars, show]);
	useEffect(() => () => show(nowhere), [show]);
	const end = found?.onlyWithinLy;
	const status = !tiles ? "The list needs the detailed map, which is not ready yet."
		: query.isFetching ? "Looking for the nearest…"
		: query.error ? failureText(query.error)
		: !stars.length ? end !== undefined ? `None within ${ly(Math.floor(end))}. There can be some farther away.` : "There is none on the map."
		: `The ${stars.length === 1 ? "one" : number(stars.length)} nearest to ${nearText[near]}${end === undefined ? "" : `. The search ended ${ly(Math.floor(end))} away`}`;
	return <section className="panel explorer-nearest" aria-labelledby={heading}>
		<h2 id={heading}><button type="button" aria-expanded={open} aria-controls={details} onClick={() => setOpen(!open)}>
			Exploration potential<Icon name={open ? "chevron-up" : "chevron-down"} /></button></h2>
		<p className="caption" role="status">{status}</p>
		<div id={details} hidden={!open}>{open && <>
			<p className="readout">Nobody has shared a scan of these stars. Others may have been there without sharing it, so a first discovery is a chance and not a promise.</p>
			{tiles && !knowsScans(tiles.manifest) && <OldMap />}
			{tiles?.manifest.unscanned?.check === "totals" && <p className="readout">A few can have an old scan, from before systems had a reported number of bodies.</p>}
			<div className="controls">
				<label>Near <select value={near} onChange={event => setNear(event.target.value as Near)}>
					{(["spot", "commander", "view"] as const).filter(one => places[one]).map(one => <option key={one} value={one}>{nearLabels[one]}</option>)}
				</select></label>
				<span className="readout">{placeText(at)}</span>
			</div>
			{!places.spot && <p className="readout">Press a spot on the map to look there.</p>}
			{query.error && !query.isFetching && <Button onClick={() => void query.refetch()}>Try again</Button>}
			{end !== undefined && !query.isFetching && <Button onClick={() => setFarther({ at, times: times + 1 })}>Look farther</Button>}
			{stars.length > 0 && <>
				{found!.unread && <p className="readout">Their names could not be read now. Some may have been scanned since the map was built.</p>}
				<ol className="explorer-unscanned" aria-label="Nearest stars without a scan">{stars.map((star, i) => <li key={star.address}>
					<div><strong>{i + 1}. {nameOf(star)}</strong>{star.name && <CopyButton text={star.name} />}<Button look="quiet" aria-label={`Fly to ${nameOf(star)}`} onClick={() => fly(star)}>Fly there</Button></div>
					<small>{ly(star.distanceLy)} · {star.star ? classWords({ class: star.star, kind: "star" }) : "star class unknown"}</small>
					{star.routeOnly ? <Badge>Known only from a plotted route</Badge> : star.seenAt && <small>Last report <Ago time={star.seenAt} />, without a scan</small>}
				</li>)}</ol>
				<div className="controls"><Button icon="flag" data-plan-trip onClick={() => plan(stars)}>Plan expedition to these</Button></div>
			</>}
			<label className="explorer-unscanned-more"><input type="checkbox" checked={estimates.on} onChange={estimates.toggle} aria-describedby={hint} /> Estimate unlisted systems</label>
			<p id={hint} className="readout">Advanced. Guesses where systems are missing from the catalog altogether, from gaps in their numbered names. Nobody knows where such a system is.</p>
		</>}</div>
	</section>;
}

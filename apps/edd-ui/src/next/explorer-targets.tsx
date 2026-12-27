// The explorer's "Nearest targets" panel: runs a search of the Search page from
// the map and lists what it finds by system. The map marks each system.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useEffect, useId, useMemo, useRef, useState } from "react";
import { BookmarkButton } from "./bookmarks/button";
import { number, type Credentials } from "./feeds";
import { StationLink } from "./places/stations";
import { failures, roundDown, runSearch, SearchFailure, type SearchRequest } from "./search-api";
import { encodeSearch, type Draft } from "./search-fields";
import { sourceText, type Farm } from "./search-modes";
import { Icon } from "./ui";
import { ageText } from "./ui/time";
import type { Vec3 } from "./explorer/camera";
import {
	defaultTargetRadius, parseTargets, targetDraft, targetKinds, targetRadii, targetRequest, type TargetAnswer, type TargetKind, type TargetPlace, type TargetSystem,
} from "./explorer/targets";

type Near = "commander" | "selected" | "view";
type Submitted = { request: SearchRequest; kind: TargetKind; draft: Draft; radius: number; form: string; from: string };

/** Places listed under one system before the rest are counted. */
const placesShown = 4;
const ly = (value: number) => `${number(Math.round(value * 10) / 10, 1)} ly`;
const several = (value: number, [one, many]: readonly [string, string]) => `${number(value)} ${value === 1 ? one : many}`;
const groups = [...Map.groupBy(targetKinds, ({ group }) => group)];

const farmText = ({ method, coordinates, landmark }: Farm["farm"]) =>
	`${method}${coordinates ? ` at ${coordinates[0]}, ${coordinates[1]}` : ""}${landmark ? `, near ${landmark}` : ""}`;

function PlaceLine({ place: { place, name, station, facts, seen, observedAt, farm }, now }: { place: TargetPlace; now: number }) {
	const age = ageText(observedAt, now);
	return <li>
		<small>{station ? <StationLink station={{ id: station }}>{name}</StationLink> : <b>{name}</b>}
			{farm && <> · Farm that players reported: {farmText(farm)} ({sourceText(farm.source)})</>}
			{facts.map(fact => ` · ${fact}`)}
			{/* A farm whose body is not among the results has no scan here. */}
			{(!farm || facts.length > 0) && ` · ${age ? `${seen} ${age}` : seen === "scanned" ? "scan age unknown" : "age of the report unknown"}`}</small>
		<BookmarkButton place={place} />
	</li>;
}

/** Says where the distances were measured from. */
function originText(answer: TargetAnswer, from: string) {
	const commander = answer.commander;
	if (!commander) return `Measured from ${from}.`;
	const age = ageText(commander.observedAt);
	return `Measured from your last confirmed position, ${commander.system ?? "an unnamed system"} (${age ? `seen ${age}` : "age unknown"}).` +
		(commander.gap ? " Some journal data is missing, so you may have moved since." : "");
}

function failureText(error: Error) {
	const reason = error instanceof SearchFailure ? error.reason : "unavailable";
	// The shared advice for an unknown position names the Search page's own control.
	if (reason === "center") return "Your position is unknown. Measure from the view center or the selected system instead.";
	const failure = failures[reason];
	return `${failure.title} ${failure.next}`;
}

export function TargetsPanel({ credentials, commanderKnown, selected, viewCenter, onTargets, choose, close }: {
	credentials: Credentials;
	/** Whether the commander feed reports a confirmed location. */
	commanderKnown: boolean;
	selected?: { label: string; address: string; position: Vec3 };
	/** The view's target when the search starts. */
	viewCenter: () => Vec3;
	/** Receives the systems to mark on the map; an empty list clears them. */
	onTargets: (systems: readonly TargetSystem[]) => void;
	choose: (system: TargetSystem) => void;
	close: () => void;
}) {
	const { token, commander, revision, onRefused } = credentials;
	const client = useQueryClient();
	const heading = useId();
	const [kindId, setKind] = useState(targetKinds[0].id);
	const kind = targetKinds.find(({ id }) => id === kindId)!;
	/** What the kinds ask for, such as the material. The ones that ask for the same share it. */
	const [choices, setChoices] = useState<Draft>({});
	const [radius, setRadius] = useState<number>(defaultTargetRadius);
	// Until chosen, measure from the commander when a position is known.
	const [chosenNear, setNear] = useState<Near>();
	const near: Near = chosenNear === "selected" && !selected ? "view" : chosenNear ?? (commanderKnown ? "commander" : "view");
	const [submitted, setSubmitted] = useState<Submitted>();
	const draft = targetDraft(kind, radius, choices, near === "selected" ? selected?.address : undefined);
	const form = JSON.stringify([kindId, draft, near]);

	const query = useQuery({
		queryKey: ["explorer-targets", revision, submitted?.request],
		enabled: submitted !== undefined,
		queryFn: ({ signal }) => runSearch(submitted!.request, signal, { token, commander }),
		// A search runs when asked for.
		staleTime: Infinity, gcTime: 300_000, retry: false, networkMode: "always",
		refetchOnWindowFocus: false, refetchOnReconnect: false,
	});
	const unauthorized = query.error instanceof SearchFailure && query.error.reason === "unauthorized";
	useEffect(() => {
		if (unauthorized) onRefused?.();
	}, [unauthorized, onRefused]);
	const answer = useMemo(() => submitted && query.isSuccess ? parseTargets(query.data, submitted.kind, submitted.draft) : undefined, [submitted, query.isSuccess, query.data]);
	useEffect(() => onTargets(answer?.systems ?? []), [answer, onTargets]);
	useEffect(() => () => onTargets([]), [onTargets]);

	const statusLine = useRef<HTMLParagraphElement>(null);
	useEffect(() => {
		// On a phone the form fills what there is of the panel, so its results come into view.
		const line = statusLine.current;
		if (answer && line && line.closest(".explorer-panels")!.clientHeight < 480) line.scrollIntoView?.({ block: "start" });
	}, [answer]);

	const run = () => {
		const view = viewCenter();
		const center = near === "commander" ? undefined : near === "selected" ? selected!.position : view;
		const from = near === "selected" ? selected!.label
			: `the view center (X ${number(Math.round(view.x))}, Y ${number(Math.round(view.y))}, Z ${number(Math.round(view.z))})`;
		const next: Submitted = { request: targetRequest(kind, draft, center), kind, draft, radius, form, from };
		if (submitted && JSON.stringify(next.request) === JSON.stringify(submitted.request)) {
			setSubmitted(next);
			void query.refetch();
			return;
		}
		client.removeQueries({ queryKey: ["explorer-targets", revision, next.request], exact: true });
		setSubmitted(next);
	};

	const now = Date.now();
	const changed = submitted !== undefined && submitted.form !== form;
	const covered = roundDown(answer?.searchedRadiusLy ?? 0);
	const coverage = answer && !answer.complete && submitted
		? covered > 0 ? `Searched only ${number(covered, 20)} of ${number(submitted.radius)} ly. ` : "Coverage was not established. "
		: "";
	const status = query.isFetching ? "Searching…"
		: query.error ? failureText(query.error)
		: !answer ? "Search for the nearest targets."
		: answer.systems.length === 0 ? answer.complete ? "No matches. Try a wider radius."
			: `${coverage}No targets returned before time ran out.${changed ? " · options changed" : ""}`
		: `${coverage}${[answer.farms && several(answer.farms, ["reported farm", "reported farms"]), answer.found && several(answer.found, submitted!.kind.noun)].filter(Boolean).join(" and ")} in ${several(answer.systems.length, ["system", "systems"])}, ${answer.farms ? "farms first and then the nearest" : "nearest first"}${changed ? " · options changed" : ""}`;
	const material = submitted?.draft.material;
	return <section className="panel explorer-targets" aria-labelledby={heading}>
		<div className="system-panel-header"><h2 id={heading}>Nearest targets</h2>
			<button type="button" onClick={close} aria-label="Close nearest targets">×</button></div>
		<div className="controls">
			<label>Find <select value={kindId} onChange={event => setKind(event.target.value)}>
				{groups.map(([group, kinds]) => <optgroup key={group} label={group}>
					{kinds.map(({ id, label }) => <option key={id} value={id}>{label}</option>)}
				</optgroup>)}
			</select></label>
			{kind.asks.map(key => {
				const field = kind.mode.fields.find(field => field.key === key)!;
				return <label key={key}>{field.label} <select name={key} value={draft[key]} onChange={event => setChoices({ ...choices, [key]: event.target.value })}>
					{field.kind === "choice" && field.options.map(([value, label]) => <option key={value} value={value}>{label}</option>)}
				</select></label>;
			})}
			<label>Near <select value={near} onChange={event => setNear(event.target.value as Near)}>
				<option value="commander">My position</option>
				{selected && <option value="selected">Selected system</option>}
				<option value="view">View center</option>
			</select></label>
			<label>Within <select value={radius} onChange={event => setRadius(Number(event.target.value))}>
				{targetRadii.map(value => <option key={value} value={value}>{number(value)} ly</option>)}
			</select></label>
		</div>
		<p className="readout">{kind.note}</p>
		<div className="controls">
			<button type="button" disabled={query.isFetching} onClick={run}>{submitted ? "Search again" : "Find targets"}</button>
			<Link to="/search" search={encodeSearch(kind.mode, draft) as never}><Icon name="search" /> Open on the Search page</Link>
		</div>
		{near === "view" && <p className="readout">The Search page measures from your position, not from the view center.</p>}
		<p ref={statusLine} className="caption" role="status">{status}</p>
		{answer && !query.isFetching && <>
			{!answer.complete && <p className="readout">Try a smaller radius or a different center.</p>}
			<p className="readout">{originText(answer, submitted!.from)}</p>
			{material && !answer.farmsComplete && <p className="readout">Looking up the reported farms took too long, so some may be missing.</p>}
			{material && answer.farmsComplete && answer.farms + answer.unplaced.length === 0 && <p className="readout">No player has reported a farm of {material} in this area that Eddington knows of.</p>}
			{answer.farms > 0 && <p className="readout">Eddington has not checked the farms that players reported.</p>}
			{answer.unplaced.map(farm => <p key={farm.body} className="readout">Also reported, but Eddington does not know where it is: {farm.body}. {farmText(farm)} ({sourceText(farm.source)}).</p>)}
			{answer.systems.length > 0 && <ol className="system-results explorer-target-list">{answer.systems.map((system, index) => <li key={system.address}>
				<button type="button" onClick={() => choose(system)}>
					<strong>{index + 1}. {system.name ?? `System ${system.address}`}</strong>
					<small>{system.distanceLy !== undefined ? `${ly(system.distanceLy)} away` : "Distance unknown"}{system.places.length > 1 && ` · ${several(system.places.length, submitted!.kind.noun)}`}</small>
				</button>
				<ul>{system.places.slice(0, placesShown).map(place => <PlaceLine key={place.farm?.body ?? place.place.place} place={place} now={now} />)}</ul>
				{system.places.length > placesShown && <small>and {number(system.places.length - placesShown)} more</small>}
			</li>)}</ol>}
		</>}
	</section>;
}

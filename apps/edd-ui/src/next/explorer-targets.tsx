// The explorer's "Nearest targets" panel: asks the API for the nearest
// exploration targets and lists them by system. The map marks each system.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useId, useMemo, useState } from "react";
import { number, type Credentials } from "./feeds";
import { failures, roundDown, runSearch, SearchFailure, type SearchRequest } from "./search-api";
import { ageText } from "./ui/time";
import type { BodyKind } from "./bodies";
import type { Vec3 } from "./explorer/camera";
import {
	defaultTargetRadius, parseTargets, targetKinds, targetRadii, targetRequest, type TargetAnswer, type TargetBody, type TargetSystem,
} from "./explorer/targets";

type Near = "commander" | "selected" | "view";
type Submitted = { request: SearchRequest; kind: BodyKind; radius: number; form: string; from: string };

/** Bodies listed under one system before the rest are counted. */
const bodiesShown = 4;
const ly = (value: number) => `${number(Math.round(value * 10) / 10, 1)} ly`;

function bodyLine(body: TargetBody, now: number) {
	const age = ageText(body.observedAt, now);
	return [
		body.name ?? `Body ${body.id}`, body.subType, body.arrivalLs !== undefined && `${number(Math.round(body.arrivalLs))} ls`,
		body.fact, age ? `scanned ${age}` : "scan age unknown",
	].filter(Boolean).join(" · ");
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
	selected?: { label: string; position: Vec3 };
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
	const [kind, setKind] = useState<BodyKind>("first_footfall");
	const [radius, setRadius] = useState<number>(defaultTargetRadius);
	// Until chosen, measure from the commander when a position is known.
	const [chosenNear, setNear] = useState<Near>();
	const near: Near = chosenNear === "selected" && !selected ? "view" : chosenNear ?? (commanderKnown ? "commander" : "view");
	const [submitted, setSubmitted] = useState<Submitted>();
	const form = JSON.stringify([kind, radius, near, near === "selected" ? selected?.position : undefined]);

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
	const answer = useMemo(() => submitted && query.isSuccess ? parseTargets(query.data, submitted.kind) : undefined, [submitted, query.isSuccess, query.data]);
	useEffect(() => onTargets(answer?.systems ?? []), [answer, onTargets]);
	useEffect(() => () => onTargets([]), [onTargets]);

	const run = () => {
		const view = viewCenter();
		const center = near === "commander" ? undefined : near === "selected" ? selected!.position : view;
		const from = near === "selected" ? selected!.label
			: `the view center (X ${number(Math.round(view.x))}, Y ${number(Math.round(view.y))}, Z ${number(Math.round(view.z))})`;
		const next: Submitted = { request: targetRequest(kind, radius, center), kind, radius, form, from };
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
	const note = targetKinds.find(([candidate]) => candidate === kind)![2];
	const covered = roundDown(answer?.searchedRadiusLy ?? 0);
	const coverage = answer && !answer.complete && submitted
		? covered > 0 ? `Searched only ${number(covered, 20)} of ${number(submitted.radius)} ly. ` : "Coverage was not established. "
		: "";
	const status = query.isFetching ? "Searching…"
		: query.error ? failureText(query.error)
		: !answer ? "Search for the nearest targets."
		: answer.bodies === 0 ? answer.complete ? "No matches. Try a wider radius."
			: `${coverage}No targets returned before time ran out.${changed ? " · options changed" : ""}`
		: `${coverage}${number(answer.bodies)} ${answer.bodies === 1 ? "body" : "bodies"} in ${number(answer.systems.length)} ${answer.systems.length === 1 ? "system" : "systems"}, nearest first${changed ? " · options changed" : ""}`;
	return <section className="panel explorer-targets" aria-labelledby={heading}>
		<div className="system-panel-header"><h2 id={heading}>Nearest targets</h2>
			<button type="button" onClick={close} aria-label="Close nearest targets">×</button></div>
		<div className="controls">
			<label>Find <select value={kind} onChange={event => setKind(event.target.value as BodyKind)}>
				{targetKinds.map(([value, label]) => <option key={value} value={value}>{label}</option>)}
			</select></label>
			<label>Near <select value={near} onChange={event => setNear(event.target.value as Near)}>
				<option value="commander">My position</option>
				{selected && <option value="selected">Selected system</option>}
				<option value="view">View center</option>
			</select></label>
			<label>Within <select value={radius} onChange={event => setRadius(Number(event.target.value))}>
				{targetRadii.map(value => <option key={value} value={value}>{number(value)} ly</option>)}
			</select></label>
		</div>
		<p className="readout">{note}</p>
		<div className="controls">
			<button type="button" disabled={query.isFetching} onClick={run}>{submitted ? "Search again" : "Find targets"}</button>
		</div>
		<p className="caption" role="status">{status}</p>
		{answer && !query.isFetching && <>
			{!answer.complete && <p className="readout">Try a smaller radius or a different center.</p>}
			<p className="readout">{originText(answer, submitted!.from)}</p>
			{answer.systems.length > 0 && <ol className="system-results explorer-target-list">{answer.systems.map((system, index) => <li key={system.address}>
				<button type="button" onClick={() => choose(system)}>
					<strong>{index + 1}. {system.name ?? `System ${system.address}`}</strong>
					<small>{system.distanceLy !== undefined ? `${ly(system.distanceLy)} away` : "Distance unknown"} · {system.bodies.length === 1 ? "1 body" : `${number(system.bodies.length)} bodies`}</small>
					{system.bodies.slice(0, bodiesShown).map(body => <small key={body.id}>{bodyLine(body, now)}</small>)}
					{system.bodies.length > bodiesShown && <small>and {number(system.bodies.length - bodiesShown)} more</small>}
				</button>
			</li>)}</ol>}
		</>}
	</section>;
}

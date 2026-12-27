// The "Exploration potential" panel: reads the estimates of the cubes in view or in a
// box, explains them in words, and looks up names for the gaps when asked.
import { useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { useEffect, useId, useMemo, useState } from "react";
import { number, type Credentials } from "../feeds";
import { failures, runSearch, SearchFailure } from "../search-api";
import { Ago, Badge, Button, CopyButton, Icon } from "../ui";
import {
	bandColors, bandFrom, bandOf, edgeOf, estimateRequest, gapRequest, longestGapEdge, parseEstimates, parseNames, ranked, sizeClasses, summarize,
	type Cube, type Estimates, type Plan, type Potential, type SizeClass,
} from "./potential";
import { RegionChoice, type RegionControl } from "./region-choice";

/** A view that moves on within this time is not asked about. The API has only two places for searches. */
const askAfterMs = 300;
const listed = 8;
/** Cubes of an earlier view stay on the map this long while the next ones are read. */
const keptMs = 300_000;

/** A busy API is asked again. Anything else waits until somebody presses the button. */
const again = { retry: (count: number, error: Error) => count < 2 && error instanceof SearchFailure && error.reason === "busy", retryDelay: 2000 };
const still = { ...again, staleTime: keptMs, gcTime: keptMs, networkMode: "always", refetchOnWindowFocus: false, refetchOnReconnect: false } as const;

const failureText = (error: Error) => {
	const failure = failures[error instanceof SearchFailure ? error.reason : "unavailable"];
	return `${failure.title} ${failure.next}`;
};

function useRefusal(error: Error | null, onRefused?: () => void) {
	const refused = error instanceof SearchFailure && error.reason === "unauthorized";
	useEffect(() => { if (refused) onRefused?.(); }, [refused, onRefused]);
}

export interface PotentialReading {
	/** What the map draws. While the view changes, these are of the view before. */
	cubes: readonly Potential[];
	/** The answer about the cubes of the plan, and never about others. */
	answer?: Estimates;
	waiting: boolean;
	error: Error | null;
	retry: () => void;
}

const none: readonly Potential[] = [];
const keyOf = (plan?: Plan) => plan && [plan.size, plan.low.join(), plan.high.join()].join(" ");

/** Reads the estimates of a plan. Without one, and so while the map shows something else, it asks for nothing. */
export function usePotential(plan: Plan | undefined, credentials: Credentials): PotentialReading {
	const { revision, onRefused } = credentials;
	const [asked, setAsked] = useState<Plan>();
	const key = keyOf(plan);
	useEffect(() => {
		if (!plan) return setAsked(undefined);
		const timer = window.setTimeout(() => setAsked(plan), askAfterMs);
		return () => window.clearTimeout(timer);
	}, [key]);
	const query = useQuery({
		queryKey: ["explorer-potential", revision, asked?.size, asked?.low[1], keyOf(asked)],
		enabled: !!asked && !!plan,
		queryFn: async ({ signal }) => parseEstimates(await runSearch(estimateRequest(asked!), signal, credentials)),
		// Cubes have places of their own, so those of the last view are still right until the next ones are here.
		placeholderData: (last: Estimates | undefined, from) =>
			[revision, asked?.size, asked?.low[1]].every((part, i) => from?.queryKey[i + 1] === part) ? last : undefined,
		...still,
	});
	useRefusal(query.error, onRefused);
	const current = keyOf(asked) === key, { refetch } = query;
	return {
		cubes: plan && query.data && plan.size === asked?.size && plan.low[1] === asked.low[1] ? query.data.cubes : none,
		answer: plan && current && !query.isPlaceholderData && !query.isFetching ? query.data : undefined,
		waiting: !!plan && (!current || query.isFetching),
		error: plan && current && !query.isFetching ? query.error : null,
		retry: () => void refetch(),
	};
}

const between = (cube: Cube, axis: 0 | 1 | 2) => `${number(cube.low[axis])} to ${number(cube.high[axis])}`;
export const boundsText = (cube: Cube) => `X ${between(cube, 0)} · Y ${between(cube, 1)} · Z ${between(cube, 2)} ly`;
const systems = (value: number) => value < 0.5 ? "fewer than 1 more system" : `about ${number(value, value < 10 ? 1 : 0)} more systems`;
const reasons: Readonly<Record<string, string>> = {
	unknown_reporting: "Too few numbers are known around here to tell a thin region from one that nobody reported.",
	few_neighbors: "Too few of the cubes around it have reports.",
	unbounded: "The known numbers do not fit the cubes around it.",
};
const upper = (text: string) => text[0].toUpperCase() + text.slice(1);

/** One cube in a few words, for the list and the readout under the pointer. */
export function cubeText({ state, additional, supported, known }: Potential) {
	if (state === "unavailable") return "not read, so nothing is known about it";
	const about = state === "insufficient" ? "too little evidence for an estimate"
		: `${systems(additional!.expected)}, likely ${number(additional!.low)} to ${number(additional!.high)}${supported ? "" : ", little evidence"}`;
	return `${about} · ${number(known)} known`;
}

const bands = [
	["low", `Low, under ${bandFrom.some}`], ["some", `Some, ${bandFrom.some} to under ${bandFrom.high}`], ["high", `High, ${bandFrom.high} or more`],
] as const;
/** The marks on the map, each with its words. */
export const PotentialKey = ({ size }: { size?: SizeClass }) => <div className="explorer-potential-key">
	<p className="readout">More systems likely per {size ? `${number(edgeOf(size))} ly cube, class ${size}` : "cube of one size class"}</p>
	<p className="readout">{bands.map(([band, label]) => <span key={band}><i style={{ color: bandColors[band] }} aria-hidden="true" />{label}</span>)}</p>
	<p className="readout">
		<span><i data-mark="unsure" style={{ color: bandColors.some }} aria-hidden="true" />Little evidence</span>
		<span><i data-mark="insufficient" style={{ color: bandColors.insufficient }} aria-hidden="true" />No estimate</span>
		<span><i data-mark="unavailable" style={{ color: bandColors.insufficient }} aria-hidden="true" />Not read</span>
	</p>
</div>;

/** The title and colors of the legend: three steps, not a ramp. */
export const potentialRamp = {
	title: "Exploration potential",
	stops: [`${bandColors.low} 0 33%`, `${bandColors.some} 33% 67%`, `${bandColors.high} 67%`],
	ends: ["Low", "High"],
};

/** The explanation in the help. */
export const PotentialLegend = ({ size }: { size?: SizeClass }) => <>
	<PotentialKey size={size} />
	<p className="readout">Color estimates how many systems are missing from this catalog. It uses gaps in numbered names and reports in nearby cubes. A missing system may already have visitors.</p>
	<p className="readout">An estimate does not prove that a system exists. Gray and broken outlines do not mean that a cube is empty. Systems of other size classes share the same space and are not in the number.</p>
	<p className="readout">Points and haze are the systems on the map, as in the realistic reading.</p>
</>;

function Names({ where, size, credentials }: { where: Cube; size: SizeClass; credentials: Credentials }) {
	const query = useInfiniteQuery({
		queryKey: ["explorer-names", credentials.revision, size, where.low, where.high],
		queryFn: async ({ signal, pageParam }) => parseNames(await runSearch(gapRequest(where, size, pageParam), signal, credentials)),
		initialPageParam: undefined as string | undefined,
		getNextPageParam: last => last.continueAt,
		...still,
	});
	useRefusal(query.error, credentials.onRefused);
	const pages = query.data?.pages ?? [];
	const cubes = pages.flatMap(page => page.cubes);
	const found = cubes.reduce((total, { candidates }) => total + candidates.length, 0);
	const unread = pages.some(page => page.unread > 0), limited = pages.some(page => page.limited);
	const incomplete = unread || limited || !pages.at(-1)?.complete;
	const several = where.high[0] - where.low[0] > edgeOf(size) || where.high[2] - where.low[2] > edgeOf(size);
	const status = query.isFetching ? "Looking up the numbers…" : query.error ? failureText(query.error)
		: !found && incomplete ? "Incomplete search. No gaps found in the numbers checked."
		: `${found ? `${number(found)} ${found === 1 ? "number" : "numbers"} without a public record` : "No gaps in the known numbers"}${query.hasNextPage ? " so far" : incomplete ? " in a partial search" : ""}.`;
	return <div className="explorer-names">
		<h3>Names to try</h3>
		<p className="caption" role="status">{status}</p>
		{!query.isFetching && unread && <p className="readout">A part of the area took too long to read. It may have more gaps.</p>}
		{limited && <p className="readout">Cubes of this class have so many numbers that only 0 to 4,095 are checked.</p>}
		{found > 0 && <>
			<p className="readout">A name is a lead, not a position. The system can be anywhere in its {number(edgeOf(size))} ly cube, if it exists. Copy a name and search for it in the galaxy map of the game.</p>
			<div className="explorer-names-list">{cubes.map(({ where, candidates }, index) => <div key={`${where.low} ${index}`}>
				{several && <p className="readout">In {boundsText(where)}</p>}
				<ul>{candidates.map(({ address, number: at, names }) => <li key={address}>
					{names.length ? names.map((name, i) => <span key={name}>{i > 0 && <small>or </small>}{name}<CopyButton text={name} /></span>)
						: <span>Number {number(at)} <small>The name of this sector is unknown.</small></span>}
				</li>)}</ul>
			</div>)}</div>
		</>}
		{query.error && <Button onClick={() => void (pages.length ? query.fetchNextPage() : query.refetch())}>Try again</Button>}
		{query.hasNextPage && !query.error && <Button disabled={query.isFetching} onClick={() => void query.fetchNextPage()}>More names</Button>}
	</div>;
}

function CubeDetails({ cube, size, credentials, fly, close }: { cube: Potential; size: SizeClass; credentials: Credentials; fly: () => void; close: () => void }) {
	const [names, setNames] = useState(false);
	const { state, additional, beyond, supported, known, gaps, highest, reason, neighbors, reportedShare } = cube;
	return <div className="explorer-cube">
		<div className="system-panel-header"><h3>Cube of class {size}</h3><button type="button" onClick={close} aria-label="Close the cube">×</button></div>
		<p className="readout">{boundsText(cube)}</p>
		<p>{state === "estimated" ? <><strong>{upper(systems(additional!.expected))}</strong>, likely {number(additional!.low)} to {number(additional!.high)}. {!supported && <Badge tone="warn">Little evidence</Badge>}</>
			: state === "insufficient" ? <><strong>No estimate.</strong> {reasons[reason ?? ""] ?? "The records do not say enough."} This does not mean that nothing is missing.</>
				: <><strong>Not read.</strong> The records of this cube could not be read, so nothing is known about it.</>}</p>
		{state !== "unavailable" && <dl className="explorer-potential-facts">
			<div><dt>Known systems</dt><dd>{number(known)}</dd></div>
			<div><dt>Highest known number</dt><dd>{highest === undefined ? "None" : number(highest)}</dd></div>
			<div><dt>Gaps in the numbers</dt><dd>{number(gaps)}{beyond && !!gaps && <small> in the estimate</small>}</dd></div>
			{beyond && <div><dt>Above the highest number</dt><dd>{number(beyond.expected, 1)}<small> likely {number(beyond.low)} to {number(beyond.high)}</small></dd></div>}
			{reportedShare !== undefined && <div><dt>Estimated reporting nearby</dt><dd>{number(reportedShare * 100, 0)}%<small> of systems</small></dd></div>}
			{neighbors !== undefined && neighbors > 0 && <div><dt>Nearby evidence</dt><dd><small>Equivalent to </small>{number(neighbors, 1)}<small> fully reported cubes</small></dd></div>}
		</dl>}
		<div className="controls">
			<Button onClick={fly}>Fly there</Button>
			{!!gaps && !names && <Button onClick={() => setNames(true)}>Find names</Button>}
		</div>
		{!gaps && state !== "unavailable" && <p className="readout">Without a gap below the highest known number there is no name to suggest.</p>}
		{names && <Names where={cube} size={size} credentials={credentials} />}
	</div>;
}

export function PotentialPanel({ plan, reading, credentials, region, choice, choose, selected, select, fly, changeHeight, mapSource }: {
	plan?: Plan;
	reading: PotentialReading;
	credentials: Credentials;
	region: RegionControl;
	/** The size class that somebody chose, or none for the one that suits the view. */
	choice?: SizeClass;
	choose: (size?: SizeClass) => void;
	selected?: Potential;
	select: (cube?: Potential) => void;
	fly: (cube: Potential) => void;
	/** Moves the view up or down by some light years. */
	changeHeight: (by: number) => void;
	/** Which tiles or snapshot the map itself is from. */
	mapSource: string;
}) {
	const heading = useId(), details = useId();
	const { answer, waiting, error, retry } = reading;
	// It would cover half of the map of a phone.
	const [open, setOpen] = useState(() => !window.matchMedia?.("(width < 52rem)").matches);
	useEffect(() => { if (selected) setOpen(true); }, [selected?.id]);
	const [all, setAll] = useState(false);
	const [namesOf, setNamesOf] = useState<string>();
	const sum = useMemo(() => answer && summarize(answer.cubes), [answer]);
	const best = useMemo(() => answer ? ranked(answer.cubes) : [], [answer]);
	const read = sum && sum.estimated + sum.insufficient;
	const status = !plan ? "This area is outside of the galaxy's grid of cubes."
		: waiting ? "Estimating…"
		: error ? failureText(error)
		: !sum || !answer!.cubes.length ? "There is no answer for this area."
		: !read ? "The records could not be read in time, so nothing is known about this area."
		: !sum.estimated ? "Too little evidence for an estimate in this area. This does not mean that nothing is missing."
		: `${upper(systems(sum.additional))} of class ${plan.size} in ${number(sum.estimated)} ${sum.estimated === 1 ? "cube" : "cubes"}`;
	const key = keyOf(plan);
	const searchable = !!plan && plan.high[0] - plan.low[0] <= longestGapEdge && plan.high[2] - plan.low[2] <= longestGapEdge;
	return <section className="panel explorer-potential" aria-labelledby={heading}>
		<h2 id={heading}><button type="button" aria-expanded={open} aria-controls={details} onClick={() => setOpen(!open)}>
			Exploration potential<Icon name={open ? "chevron-up" : "chevron-down"} /></button></h2>
		<PotentialKey size={plan?.size} />
		<p className="caption" role="status">{status}
			{plan?.clipped && <> · Center only</>}
			{!!read && !!sum?.unavailable && <> · {number(sum.unavailable)} unread</>}
			{!!sum?.estimated && !!sum.insufficient && <> · {number(sum.insufficient)} without estimates</>}
		</p>
		{!waiting && (error || sum && (!read || sum.unavailable > 0)) && <Button onClick={retry}>Try again</Button>}
		<div id={details} hidden={!open}>{open && <>
			<RegionChoice {...region} />
			<div className="controls">
				<label>Size class <select value={choice ?? ""} onChange={event => choose(event.target.value ? event.target.value as SizeClass : undefined)}>
					<option value="">Suits the view{plan && !choice ? ` (${plan.size})` : ""}</option>
					{sizeClasses.map(size => <option key={size} value={size}>{size} · {number(edgeOf(size))} ly</option>)}
				</select></label>
				<span className="explorer-potential-height" role="group" aria-label="Height of the cubes">
					<Button icon="chevron-down" disabled={!plan} onClick={() => plan && changeHeight(-plan.edgeLy)}>Lower</Button>
					<Button icon="chevron-up" disabled={!plan} onClick={() => plan && changeHeight(plan.edgeLy)}>Higher</Button>
				</span>
			</div>
			{plan && <p className="readout">{number(plan.cubes)} whole {plan.cubes === 1 ? "cube" : "cubes"}: {boundsText(plan)}. Nothing above or below them is counted.
				{plan.clipped && <> <strong>This is only the middle of the {region.region === "box" ? "box" : "view"}.</strong> {region.region === "box" ? "Draw a smaller box" : "Zoom in"} for the rest.</>}</p>}
			{selected && plan && <CubeDetails key={selected.id} cube={selected} size={plan.size} credentials={credentials} fly={() => fly(selected)} close={() => select()} />}
			{sum && !!read && <>
				<dl className="explorer-potential-facts">
					<div><dt>Known systems of class {plan!.size}</dt><dd>{number(sum.known)}</dd></div>
					{sum.estimated > 0 && <>
						<div><dt>Estimated additional systems</dt><dd>{number(sum.additional, 1)}</dd></div>
						<div><dt>Of these, gaps in the numbers</dt><dd>{number(sum.gaps)}</dd></div>
						<div><dt>Of these, above the highest numbers</dt><dd>{number(sum.beyond, 1)}</dd></div>
					</>}
					{sum.otherGaps > 0 && <div><dt>Gaps in cubes without an estimate</dt><dd>{number(sum.otherGaps)}</dd></div>}
					<div><dt>Cubes with an estimate</dt><dd>{number(sum.estimated)}{sum.unsure > 0 && <small> {number(sum.unsure)} with little evidence</small>}</dd></div>
					<div><dt>Too little evidence</dt><dd>{number(sum.insufficient)}</dd></div>
					{sum.unavailable > 0 && <div><dt>Not read</dt><dd>{number(sum.unavailable)}</dd></div>}
				</dl>
				{best.length > 0 && <>
					<h3>Highest estimates</h3>
					<p className="readout">Each range shows the middle 80% of the model’s predictions for one cube. Tests used simulated class d regions only. Accuracy in the galaxy is unknown. Ranges of several cubes cannot be added.</p>
					<ol className="system-results explorer-potential-list">{(all ? best : best.slice(0, listed)).map(cube => <li key={cube.id}>
						<button type="button" aria-pressed={cube.id === selected?.id} onClick={() => select(cube)}>
							<strong><i style={{ color: bandColors[bandOf(cube)!] }} data-mark={cube.supported ? undefined : "unsure"} aria-hidden="true" />{upper(systems(cube.additional!.expected))}</strong>
							<small>Likely {number(cube.additional!.low)} to {number(cube.additional!.high)} · {number(cube.known)} known · {number(cube.gaps)} {cube.gaps === 1 ? "gap" : "gaps"}{cube.supported ? "" : " · little evidence"}</small>
							<small>{boundsText(cube)}</small>
						</button>
					</li>)}</ol>
					{best.length > listed && <Button onClick={() => setAll(!all)}>{all ? "Show fewer" : `Show all ${number(best.length)}`}</Button>}
				</>}
				{sum.gaps + sum.otherGaps > 0 && !selected && (namesOf === key ? <Names key={key} where={plan!} size={plan!.size} credentials={credentials} />
					: searchable ? <div className="controls"><Button onClick={() => setNamesOf(key)}>Find names in these cubes</Button></div>
						: <p className="readout">For names, choose a cube or an area of at most {number(longestGapEdge)} ly.</p>)}
				<p className="readout">Records read <Ago time={answer!.readAt} unknown="at an unknown time" />, newest report <Ago time={answer!.newestReportAt} unknown="unknown" />, calculation {number(answer!.model)}. The points on the map are from {mapSource}, which was read at another time.</p>
			</>}
		</>}</div>
	</section>;
}

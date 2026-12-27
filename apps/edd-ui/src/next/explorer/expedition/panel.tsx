// The "Plan expedition" panel: asks for the start and the ship, reads the known targets of the
// area, and explains the order in which to visit them. docs/EXPEDITION-PLANNER.md
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useDeferredValue, useEffect, useId, useMemo, useRef, useState, type FormEvent } from "react";
import { number, type Credentials } from "../../feeds";
import { failures, roundDown, runSearch, SearchFailure } from "../../search-api";
import { Ago, Badge, Button, CopyButton, Field, Icon } from "../../ui";
import type { Vec3 } from "../camera";
import { commanderPlace, gapText, type CommanderLocation } from "../commander";
import type { Plan } from "../potential";
import { boundsText, type PotentialReading } from "../potential-panel";
import { Areas, failureText } from "./areas";
import { overview, type Route } from "./draw";
import { limits, readForm, rememberedForm, rememberForm, type Form, type NumberField, type Problems } from "./form";
import { fuelAt, mergeLeads, pointsOf, weights, type Lead, type Place } from "./leads";
import { planExpedition, type Expedition, type Itinerary, type Leg, type Refuel, type Rules, type SkipReason } from "./planner";
import { changeTrip, isMissing, keepAnswer, mostStops, stopsOf, useExpeditions } from "./progress";
import { readRegion, type Coverage } from "./read";
import { findsText, fuelText, legText, listText, ly, nameOf, plural, pointsText, skipText, skipTitles, yieldOf } from "./words";
import styles from "./panel.module.css";

type From = "commander" | "selected";
/** What was planned. The start stays what it was then, wherever the commander is by now. */
interface Asked { start: Place; seen?: string; rules: Rules; form: string }

const sameSpot = (a: Vec3, b?: Vec3) => a.x === b?.x && a.y === b.y && a.z === b.z;
/** Skipped targets listed before the rest are counted. */
const skippedShown = 20;
const refuelChoices: readonly (readonly [Refuel, string, string])[] = [
	["known", "Known stars only", "Fuel counts only at a stop whose star is known to give it."],
	["assumed", "Assume fuel on the way", "Longer legs pass, if there is fuel somewhere on the way. Nobody has checked that."],
	["none", "No fuel scoop", "The whole trip has to fit into one tank."],
];

const coverageText = ({ label, readLy, failed }: Coverage) => failed ? `The search for ${label} failed: ${failures[failed].title} Plan again to repeat it.`
	: `The search for ${label} came only ${ly(roundDown(readLy))} into the area. There can be more behind that.`;

function Stop({ leg, number: at, rules, fly }: { leg: Leg; number?: number; rules: Rules; fly: (to: Vec3) => void }) {
	const { to, kind, lead, unverified, assumesFuel, sinceFuel, detour, jumps } = leg;
	const fuel = fuelAt(to);
	return <li data-kind={kind}>
		<div className={styles.name}>
			<button type="button" onClick={() => fly(to.position)}>{at !== undefined ? `${at}. ` : kind === "fuel" ? "Fuel: " : "Back to "}{nameOf(to)}</button>
			{to.name && <CopyButton text={to.name} />}
		</div>
		<small>{legText(leg)}{jumps > 0 && ` · ${number(sinceFuel)} of ${number(rules.tankJumps)} jumps on this tank`}</small>
		{(unverified || assumesFuel || kind !== "return") && <div className={styles.badges}>
			{unverified && <Badge tone="warn">Way not checked</Badge>}
			{assumesFuel && <Badge tone="warn">Assumes fuel on the way</Badge>}
			{kind !== "return" && <Badge tone={fuel === "yes" ? "ok" : fuel === "no" ? "quiet" : "warn"}>{fuelText(to)}</Badge>}
		</div>}
		{lead && <>
			<small>{findsText(lead.finds).join(", ")}.</small>
			<small>{pointsText(pointsOf(lead.finds))}{detour > 0 ? ` for at least ${plural(detour, "jump")}` : ", without a detour"} · {lead.routeOnly ? "only named by plotted routes" : <>last report <Ago time={lead.seenAt} unknown="without a date" /></>}
				{lead.claimsAt && <> · oldest scan behind this <Ago time={lead.claimsAt} /></>}</small>
		</>}
	</li>;
}

function Trip({ itinerary, rules, start, fly, showTrip }: { itinerary: Itinerary; rules: Rules; start: Place; fly: (to: Vec3) => void; showTrip: () => void }) {
	const { legs, leads, jumps, points, home } = itinerary, found = yieldOf(leads);
	let at = 0;
	return <>
		<dl className={styles.facts}>
			<div><dt>Stops</dt><dd>{number(leads.length)}</dd></div>
			<div><dt>Jumps</dt><dd>{number(jumps)} <small>or more</small></dd></div>
			<div><dt>Points</dt><dd>{number(points, 2)}</dd></div>
			<div><dt>Per jump</dt><dd>{jumps > 0 ? <>{number(points / jumps, 1)} <small>at best</small></> : "No jump"}</dd></div>
		</dl>
		<p className={styles.yield}><strong>What it could add:</strong> {[
			found.bodies && plural(found.bodies, "missing body", "missing bodies"), found.noTotal && plural(found.noTotal, "system without a number of bodies", "systems without a number of bodies"),
			found.details && plural(found.details, "known body to scan", "known bodies to scan"), found.unmapped && plural(found.unmapped, "planet to map", "planets to map"),
			found.footfalls && plural(found.footfalls, "possible first footfall"),
		].filter(Boolean).join(", ")}. <small>Somebody may have been there without a report.</small></p>
		<div className={styles.heading}><h3>Stops in order</h3><Button look="quiet" onClick={showTrip}>Show the trip</Button><CopyButton text={listText(legs)} label="Copy all stops" /></div>
		<p className="readout">From {nameOf(start)}, with a full tank.</p>
		<ol className={styles.stops} aria-label="Stops in order">{legs.map((leg, i) => <Stop key={`${i} ${leg.to.address}`} leg={leg} number={leg.kind === "lead" ? ++at : undefined} rules={rules} fly={fly} />)}</ol>
		{home && home.jumps > 0 && <p className="readout">The trip ends there. The start is {ly(home.distanceLy)} away, at least {plural(home.jumps, "jump")}, and that is not in the plan.</p>}
		<p className="readout">All of it is {ly(itinerary.distanceLy)} in straight lines. A solid line on the map is one jump long at most. A broken one needs more systems on the way, which were not looked for.</p>
	</>;
}

/** Hands the plan to the server, which follows it in the journal from then on. */
function StartTrip({ legs, credentials, started }: { legs: readonly Leg[]; credentials: Credentials; started: () => void }) {
	const client = useQueryClient(), { feed, error } = useExpeditions(credentials);
	const here = useRef(true), active = feed?.selected;
	useEffect(() => { here.current = true; return () => { here.current = false; }; }, []);
	const start = useMutation({
		// On the way, the plan takes the place of the stops that are left.
		mutationFn: () => changeTrip(active ? { action: "change_aim", expedition: active.id, aim: "survey", stops: stopsOf(legs) } : { action: "start", stops: stopsOf(legs) }, credentials),
		// Another commander can be chosen by now, whose map this must not open.
		onSuccess: async answer => { await keepAnswer(client, credentials.revision, answer); if (here.current) started(); },
		onError: () => client.invalidateQueries({ queryKey: ["expeditions", credentials.revision] }),
	});
	if (isMissing(error)) return null;
	const why = credentials.canMaintain === false ? "Only an administrator can start an expedition."
		: legs.length > mostStops ? `An expedition can have ${mostStops} stops, with those for fuel. Plan fewer.` : undefined;
	return <div className={styles.start}>
		<div className="controls"><Button look="primary" icon="flag" disabled={!!why || start.isPending} onClick={() => start.mutate()}>{start.isPending ? "Starting…" : active ? "Continue your expedition with this" : "Start this expedition"}</Button>
			{active && <Button onClick={started}>Show the active one</Button>}</div>
		<p className="readout" role="status">{why ?? (start.error ? start.error.message : active ? "It becomes the next leg. The stops that are left now are dropped, and all that you did stays." : "Track visits and compare your scans with the public catalog. Your itinerary stays private.")}</p>
	</div>;
}

function SkippedTargets({ skipped, rules, fly }: { skipped: Expedition["skipped"]; rules: Rules; fly: (to: Vec3) => void }) {
	const counts = [...Map.groupBy(skipped, ({ reason }) => reason)] as [SkipReason, Expedition["skipped"]][];
	return <details className={styles.more}>
		<summary>{plural(skipped.length, "skipped target")}: {counts.map(([reason, { length }]) => `${number(length)} ${skipTitles[reason]}`).join(", ")}</summary>
		<ul className={styles.stops}>{skipped.slice(0, skippedShown).map(entry => <li key={entry.lead.address}>
			<div className={styles.name}><button type="button" onClick={() => fly(entry.lead.position)}>{nameOf(entry.lead)}</button></div>
			<small>{skipText(entry, rules)}.</small>
			<small>{findsText(entry.lead.finds).join(", ")} · {pointsText(pointsOf(entry.lead.finds))}</small>
		</li>)}</ul>
		{skipped.length > skippedShown && <p className="readout">And {number(skipped.length - skippedShown)} more with fewer points.</p>}
	</details>;
}

const Explanation = () => <details className={styles.more}>
	<summary>How this is chosen</summary>
	<p className="readout">A missing body counts {weights.bodies} point, a system without a number of bodies {weights.noTotal}, a known body to scan {weights.details}, and a planet to map or a possible first footfall {weights.unmapped} each. These are preferences and not probabilities. Each jump costs a point, so a stop is only added if it earns more than its detour takes.</p>
	<p className="readout">Jumps are the distance in a straight line, divided by the jump range. The real way is as long or longer. Every jump counts as one of full range against the tank. O, B, A, F, G, K and M stars count as fuel. A star of an unknown class never does.</p>
	<p className="readout">Neutron boosts, heat, dangerous stars, permits and damage are not looked at. Plot each leg in the galaxy map of the game before you go.</p>
</details>;

export function ExpeditionPanel({ area, goals, reading, credentials, commander, selected, show, fly, started, close }: {
	area: Plan;
	/** Targets that somebody chose already. What a search of the area finds comes on top. */
	goals?: readonly Lead[];
	/** The estimates for the same area, while the map shows them. */
	reading: PotentialReading;
	credentials: Credentials;
	/** The last confirmed position. */
	commander?: CommanderLocation;
	selected?: { label: string; address: string; position: Vec3 };
	/** Draws a trip on the map, or none. */
	show: (route?: Route) => void;
	fly: (to: Vec3, distance?: number) => void;
	/** An expedition is active, and its own panel takes over. */
	started: () => void;
	close: () => void;
}) {
	const { revision, onRefused } = credentials;
	const headingId = useId(), contentId = useId(), heading = useRef<HTMLHeadingElement>(null);
	useEffect(() => heading.current?.focus(), []);
	const [form, setForm] = useState<Form>(rememberedForm);
	const [problems, setProblems] = useState<Problems & { start?: string }>({});
	const [chosen, setFrom] = useState<From>();
	const [open, setOpen] = useState(true);
	/** Nothing else covers the map of a phone after "Show the trip", until somebody selects a system or opens the plan. */
	const [alone, setAlone] = useState(false);
	useEffect(() => setAlone(false), [selected?.address]);
	const [formOpen, setFormOpen] = useState(true);
	const [asked, setAsked] = useState<Asked>();
	const [added, setAdded] = useState<readonly Lead[]>(goals ?? []);
	const from: From | undefined = chosen === "selected" && selected || chosen === "commander" && commander ? chosen : commander ? "commander" : selected ? "selected" : undefined;
	const place: Place | undefined = from === "commander" ? { address: commander!.address, name: commander!.name, position: commander!.position }
		: from === "selected" ? { address: selected!.address, name: selected!.label, position: selected!.position } : undefined;
	const keyOf = (form: Form, place?: Place) => JSON.stringify([form, place?.position]);

	const query = useQuery({
		queryKey: ["explorer-expedition", revision, area.low, area.high, asked?.start.position],
		enabled: !!asked,
		queryFn: ({ signal }) => readRegion(area, asked!.start.position, request => runSearch(request, signal, credentials), signal),
		// It is read when somebody asks for a plan. Other rules plan with the same answer.
		staleTime: 300_000, gcTime: 300_000, retry: false, networkMode: "always", refetchOnWindowFocus: false, refetchOnReconnect: false,
	});
	const refused = query.error instanceof SearchFailure && query.error.reason === "unauthorized";
	useEffect(() => { if (refused) onRefused?.(); }, [refused, onRefused]);
	const region = asked && !query.isFetching ? query.data : undefined;
	const input = useMemo(() => asked && region && { asked, region, leads: mergeLeads([...region.leads, ...added]) }, [asked, region, added]);
	// The calculation can take a moment. The page says so before it begins.
	const current = useDeferredValue(input);
	const result = useMemo(() => current && { ...current, ...planExpedition(current.asked.start, current.leads, current.region.stations, current.asked.rules) }, [current]);
	const planning = query.isFetching || input !== current;
	const shown = planning ? undefined : result;
	// Collapsing the form moves the results up. Keep the plan above the fold
	// even when the selected system has a long inspector before it.
	useEffect(() => {
		if (shown && open) heading.current?.closest("section")?.scrollIntoView?.({ block: "start" });
	}, [shown, open]);

	const itinerary = shown?.itinerary;
	useEffect(() => {
		if (!itinerary) return show();
		let stop = 0;
		show({ start: asked!.start.position, legs: itinerary.legs, marks: itinerary.legs.flatMap(({ kind, to }) => kind === "return" ? []
			: [{ position: to.position, address: to.address, label: kind === "fuel" ? "Fuel" : `Stop ${++stop}` }]) });
	}, [itinerary, show]);
	useEffect(() => () => show(), [show]);

	const submit = (next: Form) => {
		const read = readForm(next);
		if (!("rules" in read) || !place) {
			setFormOpen(true);
			return setProblems({ ..."problems" in read && read.problems, start: place ? undefined : "Choose a system on the map to start from." });
		}
		setProblems({});
		rememberForm(next);
		setFormOpen(false);
		setAsked({ start: place, seen: from === "commander" ? `${commanderPlace(commander!)}.${commander!.gap ? gapText : ""}` : undefined, rules: read.rules, form: keyOf(next, place) });
		// What failed is read again. With another start, everything is.
		if ((query.error || query.data?.coverage.some(({ failed }) => failed)) && sameSpot(place.position, asked?.start.position)) void query.refetch();
	};
	const change = (part: Partial<Form>) => setForm(form => ({ ...form, ...part }));
	const numeric = (field: NumberField, label: string, hint: string) => <Field label={label} hint={hint} problem={problems[field]}>
		<input type="number" inputMode={limits[field][2] ? "decimal" : "numeric"} min={limits[field][0]} max={limits[field][1]} step={limits[field][2] ? "any" : 1}
			value={form[field]} onChange={event => change({ [field]: event.target.value })} />
	</Field>;

	const showTrip = () => {
		// The panel would cover half of the map of a phone.
		if (window.matchMedia?.("(width < 52rem)").matches) {
			setOpen(false);
			setAlone(true);
		}
		const { center, distance } = overview([asked!.start.position, ...itinerary!.legs.map(({ to }) => to.position)]);
		fly(center, distance);
	};
	const short = shown?.region.coverage.filter(({ complete }) => !complete) ?? [];
	const changed = asked && asked.form !== keyOf(form, place);
	const fuelSkips = shown?.skipped.some(({ reason }) => reason === "fuel" || reason === "return");
	const status = !asked ? "Say where you start and how far your ship jumps."
		: query.isFetching ? "Reading the known targets of the area…"
		: planning ? "Planning…"
		: query.error ? failureText(query.error)
		: !shown ? "" : !shown.leads.length ? short.length ? "No target was found, but not all of the area was read." : "No matching survey targets were found. Unreported systems may still be here."
		: !itinerary ? shown.stopped ? "The calculation stopped before it found a trip." : `No trip found within these limits for ${plural(shown.leads.length, "known target")}.`
		: `${plural(itinerary.leads.length, "stop")} of ${plural(shown.leads.length, "known target")}, at least ${plural(itinerary.jumps, "jump")}${shown.missingReturn ? ", no return leg found" : ""}`;
	return <section className={`panel ${styles.expedition}`} data-alone={alone || undefined} aria-labelledby={headingId}>
		<div className="system-panel-header"><h2 id={headingId} ref={heading} tabIndex={-1}>Plan expedition</h2>
			<button type="button" aria-expanded={open} aria-controls={contentId} aria-label={open ? "Fold the plan" : "Unfold the plan"} onClick={() => { setOpen(!open); setAlone(false); }}><Icon name={open ? "chevron-down" : "chevron-up"} /></button>
			<button type="button" onClick={close} aria-label="Close the expedition">×</button></div>
		<p className={styles.status} role="status">{status}{changed && !planning ? " · options changed" : ""}</p>
		<div id={contentId} hidden={!open}>
		<p className="readout">{boundsText(area)}{area.clipped && ". This is only the middle of the region."}</p>
		{query.error && !query.isFetching && <Button onClick={() => void query.refetch()}>Try again</Button>}
		<details className={styles.more} open={formOpen} onToggle={event => setFormOpen(event.currentTarget.open)}>
			<summary>Start and ship</summary>
			<form noValidate onSubmit={(event: FormEvent) => { event.preventDefault(); submit(form); }}>
				<Field label="Start" problem={problems.start} hint={from === "commander" ? `Your last confirmed position: ${commanderPlace(commander!)}.${commander!.gap ? gapText : ""}` : from ? selected!.label : "Choose a system on the map."}>
					<select value={from ?? ""} onChange={event => setFrom(event.target.value as From)}>
						{!from && <option value="">No place yet</option>}
						{commander && <option value="commander">My position</option>}
						{selected && <option value="selected">Selected system</option>}
					</select>
				</Field>
				<div className={styles.pair}>
					{numeric("range", "Jump range, ly", "Fully laden, from the outfitting screen.")}
					{numeric("tank", "Jumps per tank", "At full range. Four is only a guess.")}
				</div>
				<Field label="Fuel" hint={refuelChoices.find(([value]) => value === form.refuel)![2]}>
					<select value={form.refuel} onChange={event => change({ refuel: event.target.value as Refuel })}>
						{refuelChoices.map(([value, label]) => <option key={value} value={value}>{label}</option>)}
					</select>
				</Field>
				<label className={styles.check}><input type="checkbox" checked={form.back} onChange={event => change({ back: event.target.checked })} /> Return to the start</label>
				<div className={styles.pair}>
					{numeric("jumps", "Most jumps", "For the whole trip.")}
					{numeric("stops", "Most stops", "Without stops for fuel.")}
				</div>
				<Button type="submit" look="primary" disabled={planning}>{asked ? "Plan again" : "Plan"}</Button>
			</form>
		</details>
		{shown && <>
			{asked!.seen && <p className="readout">Planned from your last confirmed position, {asked!.seen}</p>}
			{shown.missingReturn && <p className={styles.warning}><strong>No return leg found.</strong> This itinerary ends away from the start. Check your fuel and plot the return separately.</p>}
			{shown.stopped && <p className={styles.warning}><strong>The calculation stopped early.</strong> {itinerary ? "This is the best trip so far, and there may be a better one." : "This does not mean that there is none."} A smaller area or fewer stops need less.</p>}
			{short.map(coverage => <p key={coverage.kind} className={styles.warning}>{coverageText(coverage)}</p>)}
			{itinerary && <p className={styles.warning}>Plot each leg in game. Straight-line distances alone cannot confirm a safe route.</p>}
			{itinerary && <StartTrip legs={itinerary.legs} credentials={credentials} started={started} />}
			{itinerary && <Trip itinerary={itinerary} rules={asked!.rules} start={asked!.start} fly={fly} showTrip={showTrip} />}
			{(!itinerary || shown.missingReturn) && fuelSkips && asked!.rules.refuel === "known" && <div className="controls">
				<Button onClick={() => { const next = { ...form, refuel: "assumed" as const }; setForm(next); submit(next); }}>Assume fuel on the way</Button></div>}
			{shown.skipped.length > 0 && <SkippedTargets skipped={shown.skipped} rules={asked!.rules} fly={fly} />}
			<Explanation />
		</>}
		{/* It stays while another plan is made, so that names that somebody is looking at do too. */}
		{result && !goals && <Areas reading={reading} size={area.size} credentials={credentials} rangeLy={result.asked.rules.rangeLy} planned={new Set(result.leads.map(({ address }) => address))}
			from={[{ place: result.asked.start, label: "the start" }, ...(result.itinerary?.leads ?? []).map((place, i) => ({ place, label: `stop ${i + 1}` }))]}
			add={lead => setAdded(added => [...added, lead])} />}
		</div>
	</section>;
}

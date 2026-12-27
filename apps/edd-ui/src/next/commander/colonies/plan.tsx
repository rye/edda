/** One plan, one view at a time. */
import { useMemo, useState } from "react";
import { buildingOf, canBeFirst, effectNames, type Effects } from "../../colony/buildings";
import { shipyardTechnology } from "../../colony/effects";
import { goalOf, goals } from "../../colony/goals";
import { trips, tonnes } from "../../colony/materials";
import { overviewOf, shopping, type Overview, type SiteReport } from "../../colony/overview";
import { clean, limits, type GoalId, type Plan } from "../../colony/plan";
import { pointsText } from "../../colony/points";
import { missingFrom, standingIn, standingStep, type Standing } from "../../colony/standing";
import { explain, useDepots, useSites } from "../../places/api";
import { usePageLocation } from "../../page-location";
import { Badge, Button, ErrorNotice, Field, Hero, Loading, Menu, MenuItem, Notice, Panel, Stat, StatStrip, SystemName, Tabs, useTab } from "../../ui";
import { plural } from "../words";
import { Add } from "./add";
import { Bodies } from "./bodies";
import styles from "./colonies.module.css";
import { about, siteReport, tons, useColonySystem, useGo, useShip, type ColonySystem, type Place } from "./data";
import { Forecasts } from "./forecast";
import { Load, Needs, useRoom } from "./needs";
import { Back, BuildingOptions, NotDone, NotKept, Rules, standingWords, useDraft, type PlanView } from "./parts";
import { Steps } from "./steps";
import type { Plans } from "./store";

const views = [{ id: "order", label: "Build order" }, { id: "bodies", label: "Bodies" }, { id: "economies", label: "Economies" }, { id: "shopping", label: "Shopping list" }] as const;

export function PlanPage({ plan, update, remove }: { plan: Plan; update: Plans["update"]; remove: (plan: Plan) => void }) {
	const view = useTab(views, "view"), adding = (usePageLocation().search as Place).add !== undefined;
	const system = useColonySystem(plan.system.address), record = system.data ?? undefined;
	const linked = useMemo(() => plan.steps.flatMap(({ market }) => market ?? []), [plan.steps]);
	const depots = useDepots(linked), ship = useShip(), go = useGo();
	const [rejected, setRejected] = useState(false);
	const reports = useMemo(() => new Map([...depots.data ?? []].flatMap(([id, depot]): [string, SiteReport][] => {
		const report = siteReport(depot);
		return report ? [[id, report]] : [];
	})), [depots.data]);
	const sites = useSites(true), known = useMemo(() => standingIn(plan.system, record?.stations ?? [], sites.data ?? []), [plan.system, record, sites.data]);
	const overview = useMemo(() => overviewOf(plan, record ?? { name: plan.system.name }, reports, known), [plan, record, reports, known]);
	const change: PlanView["change"] = async next => { const kept = await update(plan.id, next); setRejected(!kept); return kept; };
	const left = useMemo(() => tonnes(shopping(overview.steps)), [overview]), exact = overview.steps.every(({ exact, state }) => exact || state === "built"), built = overview.steps.filter(({ state }) => state === "built").length;
	const shared: PlanView = { plan, overview, record, change };
	return <>
		<Hero size="small" seed={plan.system.address} eyebrow={<Back />} title={<span className={styles.title}><SystemName name={plan.system.name} address={plan.system.address} /></span>} lede={goalOf(plan.goal)?.title ?? "A plan without a goal"}
			actions={<Menu label="More" name="More about this plan" icon="ellipsis"><MenuItem icon="x" note="Nothing changes in the game." onClick={() => { remove(plan); void go({}, true); }}>Delete this plan</MenuItem></Menu>}
			strip={<StatStrip>
				<Stat label="Built" value={`${built} of ${plan.steps.length}`} /><Stat label="Still to bring" value={exact ? tons(left) : `~${about(left)}`} note={ship && left > 0 ? `${plural(trips(left, ship.room)!, "trip")} with ${tons(ship.room)} each` : undefined} />
				<Stat label="Points at the end" value={pointsText(overview.ledger.left)?.replaceAll(/tier (\d) points?/g, "T$1").replace(" and ", ", ") ?? "0"} />
			</StatStrip>} tabs={<Tabs tabs={views} label="Plan" name="view" />} />
		<NotKept />
		{rejected && <Notice tone="danger">Your last change could not be kept. The plan is as it was before.</Notice>}
		{Boolean(system.error) && !record && <ErrorNotice retry={() => void system.refetch()}>The bodies and stations of this system could not be loaded, so the plan can't check what fits. {explain(system.error)}</ErrorNotice>}
		{Boolean(depots.error) && <ErrorNotice retry={() => void depots.refetch()}>Your construction reports could not be loaded, so the plan may be behind. {explain(depots.error)}</ErrorNotice>}
		{system.isPending ? <Panel><Loading label="Loading the system" lines={8} /></Panel>
			: adding ? <Add {...shared} /> : view === "bodies" ? <Bodies {...shared} /> : view === "economies" ? <Forecasts {...shared} /> : view === "shopping" ? <Shopping {...shared} /> : <Order {...shared} missing={missingFrom(plan, known)} />}
	</>;
}

function Order(shared: PlanView & { missing: readonly Standing[] }) {
	const { plan, overview, change } = shared, go = useGo(), first = firstWords(overview);
	const { stuck } = overview.ledger;
	const number = plan.steps.findIndex(({ id }) => id === stuck?.id);
	return <div className={styles.split}>
		<div className={styles.stack}>
			<Found {...shared} />
			<Panel title="Build order" note="T2 and T3 are tier 2 and tier 3 construction points. A step costs its points when it starts, and gives others once it is finished."
				actions={<Button look="primary" icon="plus" onClick={() => void go({ plan: plan.id, add: "" })}>Add a building</Button>}>
				{stuck && <Notice tone="warn">Step {number + 1} can't be paid: you lack {pointsText(stuck.missing!)}. Put something before it that gives points, such as {stuck.missing!.two ? "a satellite or a small settlement" : "a hub or a large settlement"}.</Notice>}
				{first && <p className={styles.caution}>{first}</p>}
				<Steps {...shared} />
			</Panel>
		</div>
		<div className={styles.stack}>
			<Panel title="Goal">
				<Field label="What this system is for"><select value={plan.goal ?? ""} onChange={({ target }) => change(plan => ({ ...plan, goal: (target.value || null) as GoalId | null }))}>
					<option value="">Something else</option>{goals.map(({ id, title }) => <option key={id} value={id}>{title}</option>)}</select></Field>
				{overview.goal && <p className={styles.verdict}><Badge tone={overview.goal.reached ? "ok" : "warn"} icon={overview.goal.reached ? "check" : "clock"}>{overview.goal.reached ? "Likely" : "Not yet"}</Badge> {overview.goal.text}</p>}
			</Panel>
			<Panel title="The whole system" note={`What all buildings do together, by estimate.${overview.large === 1 && overview.effects.technology === shipyardTechnology ? ` With a single large port, technology counts as ${shipyardTechnology} at least.` : ""}`}><Totals effects={overview.effects} /></Panel>
			<Panel title="Points you already have" note="From buildings that this plan doesn't list."><Balance plan={plan} change={change} /></Panel>
			<Notes key={plan.id} plan={plan} change={change} />
			<Rules />
		</div>
	</div>;
}

const Totals = ({ effects }: { effects: Effects }) => <dl className={styles.totals}>{(Object.keys(effectNames) as (keyof Effects)[]).map(key =>
	<div key={key}><dt>{effectNames[key]}</dt><dd data-low={effects[key] < 0 || undefined}>{effects[key] < 0 ? `−${Math.abs(effects[key])}` : effects[key]}</dd></div>)}</dl>;

function Balance({ plan, change }: Pick<PlanView, "plan" | "change">) {
	const field = (key: "two" | "three", label: string) => <Field label={label}><input type="number" inputMode="numeric" min={0} max={limits.points} value={plan.points[key]}
		onChange={({ target }) => { const value = Math.trunc(Number(target.value)); if (value >= 0 && value <= limits.points) change(plan => ({ ...plan, points: { ...plan.points, [key]: value } })); }} /></Field>;
	return <div className={styles.pair}>{field("two", "Tier 2")}{field("three", "Tier 3")}</div>;
}

function Notes({ plan, change }: Pick<PlanView, "plan" | "change">) {
	const { text, set, done, failed } = useDraft(plan.notes, text => clean(text, limits.notes, true), notes => change(plan => ({ ...plan, notes })));
	return <Panel title="Notes"><textarea className={styles.notes} aria-label="Notes" rows={5} maxLength={limits.notes} value={text} onChange={({ target }) => set(target.value)} onBlur={() => void done()} />
		{failed && <NotDone again={() => void done()} />}</Panel>;
}

/** What is in the system already and isn't in the plan: construction sites of the commander, and what somebody reported. */
function Found({ plan, change, missing }: PlanView & { missing: readonly Standing[] }) {
	const free = plan.steps.filter(({ market }) => market === null), full = plan.steps.length >= limits.steps;
	// What stands comes before everything that is still planned.
	const add = (one: Standing, building: string) => change(plan => ({ ...plan, steps: [...plan.steps.filter(({ state }) => state !== "planned"), standingStep(one, building), ...plan.steps.filter(({ state }) => state === "planned")] }));
	if (!missing.length) return null;
	return <Panel title="Already in this system" note="The points and links of these only count once they are part of the plan.">
		{full && <Notice tone="warn">A plan holds {limits.steps} buildings at most. You can still say which step one of these is.</Notice>}
		<ul className={styles.found}>
			{missing.slice(0, 20).map(one => { const { ids: [id], name, guess, state, place } = one, fits = (building: string) => !place || buildingOf(building)!.place === place; return <li key={id}><div><strong>{name}</strong><small>{standingWords(one)}</small></div>
				{guess ? <Button icon="plus" disabled={full} onClick={() => add(one, guess.id)}>Add<span className="visually-hidden"> {name}</span></Button>
				: <select aria-label={`Which building is ${name}?`} value="" onChange={({ target }) => {
					const [kind, chosen] = target.value.split(" ");
					if (kind === "step") change(plan => ({ ...plan, steps: plan.steps.map(step => step.id === chosen ? { ...step, market: id!, state } : step) }));
					else add(one, chosen!);
				}}>
					<option value="" disabled>Which building is it?</option>
					{free.some(({ building }) => fits(building)) && <optgroup label="A step of this plan">{free.filter(({ building }) => fits(building)).map(step => <option key={step.id} value={`step ${step.id}`}>{plan.steps.indexOf(step) + 1}. {step.name || buildingOf(step.building)!.name}</option>)}</optgroup>}
					{!full && <optgroup label="Another building"><BuildingOptions place={place} prefix="new " /></optgroup>}
				</select>}</li>; })}
		</ul>
		{missing.length > 20 && <p className={styles.quiet}>And {plural(missing.length - 20, "more place")}.</p>}
	</Panel>;
}

/** Which port the plan takes for the first one, if that isn't plain. */
function firstWords({ steps, outside }: Overview) {
	const first = steps.find(({ entry }) => entry.first), others = outside.length - 1;
	if (!first) return outside.length ? `No port here is the free first one, because ${outside[0]!.name} ${others ? `and ${plural(others, "other place")} are` : "is"} in this system and not in the plan.` : undefined;
	return first.state !== "planned" && steps.filter(({ building, state }) => state !== "planned" && canBeFirst(building)).length > 1
		? `Nobody reported which port came first. The plan takes ${first.name}. Move another one above it if you know better.` : undefined;
}

function Shopping({ plan, overview }: PlanView) {
	const open = overview.steps.filter(({ state }) => state !== "built");
	const [chosen, setChosen] = useState<string>();
	const next = open.find(({ state }) => state === "building") ?? open[0];
	const scope = chosen === "all" || open.some(({ step }) => step.id === chosen) ? chosen! : next?.step.id ?? "all";
	const steps = scope === "all" ? open : open.filter(({ step }) => step.id === scope), needs = useMemo(() => shopping(steps), [steps.map(({ step }) => step.id).join(), overview]);
	const { room, field } = useRoom();
	const title = scope === "all" ? `${plan.system.name}: everything that is left` : `${plan.system.name}: ${steps[0]?.name}`;
	const exact = steps.filter(({ exact }) => exact).length;
	return <Panel title="Shopping list" note={!steps.length ? undefined : exact === steps.length ? "From the construction site itself, as it was when you last docked there." : `${exact ? "Some of it comes from your construction sites. The rest are" : "These are"} the usual amounts. A real site asks for a few percent more or less.`}>
		<div className={styles.scope}>
			<Field label="For"><select value={scope} onChange={({ target }) => setChosen(target.value)}>
				{open.map(({ step, name }) => <option key={step.id} value={step.id}>{plan.steps.indexOf(step) + 1}. {name}</option>)}<option value="all">Everything that is left</option></select></Field>
			{field}
			<Load needs={needs} room={room} exact={exact === steps.length} />
		</div>
		<Needs key={plan.id} title={title} needs={needs} address={plan.system.address} room={room} />
	</Panel>;
}

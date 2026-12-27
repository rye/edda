/** One plan, one view at a time. */
import { useMemo, useRef, useState } from "react";
import { buildings, effectNames, type Effects } from "../../colony/buildings";
import { goalOf, goals } from "../../colony/goals";
import { trips, tonnes } from "../../colony/materials";
import { overviewOf, shopping, type SiteReport } from "../../colony/overview";
import { limits, newStep, type GoalId, type Plan } from "../../colony/plan";
import { pointsText } from "../../colony/points";
import { buildingFor } from "../../colony/standing";
import { explain, useDepots, useSites } from "../../places/api";
import { stationName } from "../../places/names";
import { usePageLocation } from "../../page-location";
import { Badge, Button, ErrorNotice, Field, Hero, Loading, Menu, MenuItem, Notice, Panel, Stat, StatStrip, SystemName, Tabs, useTab } from "../../ui";
import { plural } from "../words";
import { Add } from "./add";
import { Bodies } from "./bodies";
import styles from "./colonies.module.css";
import { about, siteReport, tons, useColonySystem, useGo, useShip, type ColonySystem, type Place } from "./data";
import { Forecasts } from "./forecast";
import { Load, Needs, useRoom } from "./needs";
import { Back, NotKept, Rules, type PlanView } from "./parts";
import { isIn, siteName } from "./sites";
import { Steps } from "./steps";
import type { Plans } from "./store";

const views = [{ id: "order", label: "Build order" }, { id: "bodies", label: "Bodies" }, { id: "economies", label: "Economies" }, { id: "shopping", label: "Shopping list" }] as const;

export function PlanPage({ plan, update, remove }: { plan: Plan; update: Plans["update"]; remove: Plans["remove"] }) {
	const view = useTab(views, "view"), adding = (usePageLocation().search as Place).add !== undefined;
	const system = useColonySystem(plan.system.address), record = system.data ?? undefined;
	const linked = useMemo(() => plan.steps.flatMap(({ market }) => market ?? []), [plan.steps]);
	const depots = useDepots(linked), ship = useShip(), go = useGo();
	const [rejected, setRejected] = useState(false);
	const reports = useMemo(() => new Map([...depots.data ?? []].flatMap(([id, depot]): [string, SiteReport][] => {
		const report = siteReport(depot);
		return report ? [[id, report]] : [];
	})), [depots.data]);
	const overview = useMemo(() => overviewOf(plan, record ?? { name: plan.system.name }, reports), [plan, record, reports]);
	const change: PlanView["change"] = next => void update(plan.id, next).then(kept => setRejected(!kept));
	const left = useMemo(() => tonnes(shopping(overview.steps)), [overview]), exact = overview.steps.every(({ exact, state }) => exact || state === "built"), built = overview.steps.filter(({ state }) => state === "built").length;
	const shared: PlanView = { plan, overview, record, change };
	return <>
		<Hero size="small" seed={plan.system.address} eyebrow={<Back />} title={<span className={styles.title}><SystemName name={plan.system.name} address={plan.system.address} /></span>} lede={goalOf(plan.goal)?.title ?? "A plan without a goal"}
			actions={<Menu label="More" name="More about this plan" icon="ellipsis"><MenuItem icon="x" note="The plan is gone for good. Nothing changes in the game." onClick={() => { void remove(plan.id); void go({}, true); }}>Delete this plan</MenuItem></Menu>}
			strip={<StatStrip>
				<Stat label="Built" value={`${built} of ${plan.steps.length}`} /><Stat label="Still to bring" value={exact ? tons(left) : `~${about(left)}`} note={ship && left > 0 ? `${plural(trips(left, ship.room)!, "trip")} with ${tons(ship.room)} each` : undefined} />
				<Stat label="Points at the end" value={pointsText(overview.ledger.left)?.replaceAll(/tier (\d) points?/g, "T$1").replace(" and ", ", ") ?? "0"} />
			</StatStrip>} tabs={<Tabs tabs={views} label="Plan" name="view" />} />
		<NotKept />
		{rejected && <Notice tone="danger">Your last change could not be kept. You see the plan as it was before.</Notice>}
		{Boolean(system.error) && !record && <ErrorNotice retry={() => void system.refetch()}>The bodies and stations of this system could not be loaded, so the plan can't check what fits. {explain(system.error)}</ErrorNotice>}
		{Boolean(depots.error) && <ErrorNotice retry={() => void depots.refetch()}>Your construction reports could not be loaded, so the plan may be behind. {explain(depots.error)}</ErrorNotice>}
		{system.isPending ? <Panel><Loading label="Loading the system" lines={8} /></Panel>
			: adding ? <Add {...shared} /> : view === "bodies" ? <Bodies {...shared} /> : view === "economies" ? <Forecasts {...shared} /> : view === "shopping" ? <Shopping {...shared} /> : <Order {...shared} />}
	</>;
}

function Order(shared: PlanView) {
	const { plan, overview, change } = shared, go = useGo();
	const { stuck } = overview.ledger;
	const number = plan.steps.findIndex(({ id }) => id === stuck?.id);
	return <div className={styles.split}>
		<div className={styles.stack}>
			<Found {...shared} />
			<Panel title="Build order" note="T2 and T3 are tier 2 and tier 3 construction points. A step costs its points when it starts, and gives others once it is finished."
				actions={<Button look="primary" icon="plus" onClick={() => void go({ plan: plan.id, add: "" })}>Add a building</Button>}>
				{stuck && <Notice tone="warn">Step {number + 1} can't be paid: you lack {pointsText(stuck.missing!)}. Put something before it that gives points, such as {stuck.missing!.two ? "a satellite or a small settlement" : "a hub or a large settlement"}.</Notice>}
				<Steps {...shared} />
			</Panel>
		</div>
		<div className={styles.stack}>
			<Panel title="Goal">
				<Field label="What this system is for"><select value={plan.goal ?? ""} onChange={({ target }) => change(plan => ({ ...plan, goal: (target.value || null) as GoalId | null }))}>
					<option value="">Something else</option>{goals.map(({ id, title }) => <option key={id} value={id}>{title}</option>)}</select></Field>
				{overview.goal && <p className={styles.verdict}><Badge tone={overview.goal.reached ? "ok" : "warn"} icon={overview.goal.reached ? "check" : "clock"}>{overview.goal.reached ? "Likely" : "Not yet"}</Badge> {overview.goal.text}</p>}
			</Panel>
			<Panel title="The whole system" note="What all buildings do together, by estimate."><Totals effects={overview.effects} /></Panel>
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
	const [text, setText] = useState(plan.notes), latest = useRef(text);
	return <Panel title="Notes"><textarea className={styles.notes} aria-label="Notes" rows={5} maxLength={limits.notes} value={text}
		onChange={({ target }) => { setText(target.value); latest.current = target.value; }} onBlur={() => { if (latest.current !== plan.notes) change(plan => ({ ...plan, notes: latest.current })); }} /></Panel>;
}

/** What is in the system already and isn't in the plan: construction sites of the commander, and stations that somebody reported. */
function Found({ plan, change, record }: PlanView) {
	const sites = useSites(true);
	const listed = new Set(plan.steps.flatMap(({ market }) => market ?? []));
	const own = (sites.data ?? []).filter(site => isIn(site, plan.system) && !listed.has(site.market_id) && !site.construction_failed);
	const known = new Set(own.map(({ market_id }) => market_id));
	const standing = ((record as ColonySystem | undefined)?.stations ?? []).flatMap(station => {
		const guess = !listed.has(station.id) && !known.has(station.id) ? buildingFor(station) : undefined;
		return guess ? [{ station, guess }] : [];
	});
	const free = plan.steps.filter(({ market }) => market === null);
	const add = (building: string, body: number | null, name: string, market: string, state: "building" | "built") =>
		// What stands comes before everything that is still planned.
		change(plan => ({ ...plan, steps: [...plan.steps.filter(step => step.state === "built"), newStep(building, body, { name: name.slice(0, limits.name), market, state }), ...plan.steps.filter(step => step.state !== "built")] }));
	if (!own.length && !standing.length) return null;
	return <Panel title="Already in this system" note="The points and links of these only count once they are part of the plan.">
		<ul className={styles.found}>
			{own.map(site => <li key={site.market_id}><div><strong>{siteName(site)}</strong><small>Your construction site{site.construction_complete && ", finished"}</small></div>
				<select aria-label={`Which building is ${siteName(site)}?`} value="" onChange={({ target }) => {
					const [kind, id] = target.value.split(" ");
					if (kind === "step") change(plan => ({ ...plan, steps: plan.steps.map(step => step.id === id ? { ...step, market: site.market_id, state: site.construction_complete ? "built" : "building" } : step) }));
					else add(id!, null, siteName(site), site.market_id, site.construction_complete ? "built" : "building");
				}}>
					<option value="" disabled>Which building is it?</option>
					{free.length > 0 && <optgroup label="A step of this plan">{free.map(step => <option key={step.id} value={`step ${step.id}`}>{plan.steps.indexOf(step) + 1}. {step.name || buildings.find(({ id }) => id === step.building)!.name}</option>)}</optgroup>}
					<optgroup label="Another building">{buildings.map(({ id, name }) => <option key={id} value={`new ${id}`}>{name}</option>)}</optgroup>
				</select></li>)}
			{standing.slice(0, 20).map(({ station, guess }) => <li key={station.id}><div><strong>{stationName(station)}</strong><small>{guess.sure ? "" : "Probably a "}{buildings.find(({ id }) => id === guess.id)!.name}</small></div>
				<Button icon="plus" onClick={() => add(guess.id, typeof station.body_id === "number" ? station.body_id : null, stationName(station), station.id, "built")}>Add<span className="visually-hidden"> {stationName(station)}</span></Button></li>)}
		</ul>
		{standing.length > 20 && <p className={styles.quiet}>And {plural(standing.length - 20, "more station")}.</p>}
	</Panel>;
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

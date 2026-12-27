/** The beginning of a plan: what stands in the system, what the player wants from it, and what Eddington suggests for that. */
import { useMemo, useState } from "react";
import { settingOf, type Setting } from "../../colony/bodies";
import { buildingOf, isPort } from "../../colony/buildings";
import { goals, suggest, type Suggestion } from "../../colony/goals";
import { limits, newPlan, newStep, type GoalId, type Plan, type Step } from "../../colony/plan";
import { inLikelyOrder, outsideOf, portLike, standingIn, standingStep, type Standing } from "../../colony/standing";
import { explain, useSites } from "../../places/api";
import { usePorts } from "../../places/stations";
import { guessText } from "../../places/whereabouts";
import { Button, Empty, ErrorNotice, Grid, Hero, Loading, Notice, Panel, SystemName } from "../../ui";
import { count, plural } from "../words";
import styles from "./colonies.module.css";
import { useColonySystem, useGo, type ColonySystem } from "./data";
import { Back, BodySelect, bodyWords, BuildingOptions, standingWords } from "./parts";

/** What the player says about something that stands. An empty building leaves it out of the plan. */
type Answers = Readonly<Record<string, { building?: string; body?: number | null }>>;

/** Where something is: what somebody reported, or else what the player says, or else what fits its distance. */
const bodyOf = ({ body, worked }: Standing, answer?: Answers[string]) => body ?? (answer?.body === undefined ? worked ?? null : answer.body);
const these = ({ length }: Suggestion["steps"]) => length === 1 ? "this one" : `these ${length}`;

export function Start({ address, add }: { address: string; add: (plan: Plan) => void }) {
	const system = useColonySystem(address), record = system.data, sites = useSites(true), go = useGo();
	const setting = useMemo(() => record && settingOf(record), [record]);
	const ports = usePorts(record ?? undefined);
	const known = useMemo(() => record ? standingIn({ address, name: record.name }, ports, sites.data ?? []) : [], [address, record, ports, sites.data]);
	const [answers, setAnswers] = useState<Answers>({});
	const { offers, standing, asks } = useMemo(() => {
		const answered = known.map(one => { const answer = answers[one.ids[0]!]; return { one: { ...one, body: bodyOf(one, answer) }, building: answer?.building ?? one.guess?.id }; });
		const standing = inLikelyOrder(answered.flatMap(({ one, building }) => building ? [standingStep(one, building)] : [])).slice(0, limits.steps / 2);
		const there = standing.map(({ building: id, body, name }) => ({ name: name || buildingOf(id)!.name, building: buildingOf(id)!, body }));
		const outside = outsideOf(portLike(answered.filter(({ building }) => !building).map(({ one }) => one)));
		return {
			standing, offers: setting && goals.map(goal => ({ goal, ...suggest(goal, setting, there, outside) })),
			// Without any port, a site whose building nobody named is likely the first one, and everything depends on it.
			asks: there.some(({ building }) => isPort(building)) || portLike(known).some(({ guess }) => guess) ? undefined : answered.find(({ building }) => building === undefined)?.one,
		};
	}, [answers, known, setting]);
	const listOf = (steps: Suggestion["steps"], first = 1) => <ol start={first}>{steps.map(({ building, body, why }, index) => <li key={index}><strong>{buildingOf(building)!.name}</strong>{body !== null && <span> at {bodyWords(setting!.grounds.get(body)!, record!.name)}</span>}<p>{why}</p></li>)}</ol>;
	const added = (steps: Suggestion["steps"]) => steps.map(({ building, body }) => newStep(building, body));
	const begin = (goal: GoalId | null, steps: Step[]) => {
		const plan = { ...newPlan({ address, name: record!.name }, goal), steps: [...standing, ...steps] };
		add(plan);
		void go({ plan: plan.id }, true);
	};
	return <>
		<Hero size="small" seed={address} eyebrow={<Back />} title="Plan a colony" lede={record && <>What do you want from <SystemName name={record.name} address={address} />?</>} />
		{Boolean(system.error) && !record && <ErrorNotice retry={() => void system.refetch()}>The system could not be loaded. {explain(system.error)}</ErrorNotice>}
		{(system.isPending || record && sites.isPending) && <Panel><Loading label="Loading the system" lines={6} /></Panel>}
		{record === null && <Panel><Empty title="Nobody reported this system" icon="telescope">Eddington knows neither its name nor its bodies. Visit it once with your collector running, then come back.</Empty></Panel>}
		{record && offers && !sites.isPending && <>
			{Boolean(sites.error) && !sites.data && <ErrorNotice retry={() => void sites.refetch()}>Your construction sites could not be loaded, so one that you have here may be missing. {explain(sites.error)}</ErrorNotice>}
			{Number(record.population ?? 0) > 0 && <Notice>{count(record.population)} people live here already, so nobody can claim it. You can still plan what comes next if the colony is yours.</Notice>}
			{!setting!.grounds.size && <Notice tone="warn">Nobody reported the bodies of this system. Scan it first, and the suggestions know where to build.</Notice>}
			{known.length > 0 && <There known={known} answers={answers} answer={(id, next) => setAnswers(old => ({ ...old, [id]: { ...old[id], ...next } }))} record={record} setting={setting!} />}
			{asks && <Notice tone="warn">First say above which building {asks.name} is. What comes next depends on it.</Notice>}
			<Grid min="19rem">{offers.map(({ goal, steps, extra, warning, uses }) => <Panel key={goal.id} title={goal.title} note={goal.about} className={styles.goal}>
				{warning && <p className={styles.caution}>{warning}</p>}
				{uses && <p>{uses} serves this goal.</p>}
				{steps.length > 0 && listOf(steps)}
				<Button look={warning ? "plain" : "primary"} disabled={asks !== undefined} onClick={() => begin(goal.id, added(steps))}>
					{steps.length ? standing.length ? `Add ${these(steps)}` : `Start with ${these(steps)}` : "Start with what stands here"}<span className="visually-hidden">, {goal.title}</span></Button>
				{extra && <><h3>Then, if you like</h3><p>{goal.better}</p>{listOf(extra, steps.length + 1)}
					<Button disabled={asks !== undefined} onClick={() => begin(goal.id, added([...steps, ...extra]))}>{standing.length ? "Add" : "Start with"} all {steps.length + extra.length}<span className="visually-hidden">, {goal.title}</span></Button></>}
			</Panel>)}</Grid>
			<Panel title="Something else" note={standing.length ? "Start with what stands here and choose every other building yourself." : "Start with an empty plan and choose every building yourself."}>
				<Button disabled={asks !== undefined} onClick={() => begin(null, [])}>{standing.length ? "Start with nothing else" : "Start from nothing"}</Button></Panel>
		</>}
	</>;
}

/** What is in the system already. All of it goes into the plan, unless the player says otherwise. */
function There({ known, answers, answer, record, setting }: { known: readonly Standing[]; answers: Answers; answer: (id: string, next: Answers[string]) => void; record: ColonySystem; setting: Setting }) {
	const row = (one: Standing) => {
		const id = one.ids[0]!, given = answers[id], building = given?.building ?? one.guess?.id, body = bodyOf(one, given);
		const isWorkedOut = one.body === null && body !== null && given?.body === undefined, ground = one.body !== null || isWorkedOut ? setting.grounds.get(body!) : undefined;
		return <li key={id}><div><strong>{one.name}</strong><small>{standingWords(one)}{ground && <span title={isWorkedOut ? guessText("at") : undefined}>, at {bodyWords(ground, record.name)}{isWorkedOut && " (worked out)"}</span>}</small></div>
			<div className={styles.answers}>
				<select aria-label={`Which building is ${one.name}?`} value={building ?? "?"} onChange={({ target }) => answer(id, { building: target.value })}>
					{building === undefined && <option value="?" disabled>Which building is it?</option>}
					<option value="">{one.guess ? "Not in my plan" : "I don't know yet"}</option><BuildingOptions place={one.place} />
				</select>
				{building && one.body === null && <BodySelect aria-label={`Which body is ${one.name} at?`} value={body} onChange={body => answer(id, { body })} record={record} setting={setting} system={record.name} any="Which body is it at?" />}
			</div></li>;
	};
	const main = portLike(known), others = known.filter(one => !main.includes(one));
	return <Panel title="Already in this system" note="These go into your plan as they are. Correct what is wrong.">
		{main.length > 0 && <ul className={styles.found}>{main.map(row)}</ul>}
		{others.length > 0 && <details className={styles.more}><summary>{plural(others.length, "settlement")}</summary><ul className={styles.found}>{others.map(row)}</ul></details>}
	</Panel>;
}

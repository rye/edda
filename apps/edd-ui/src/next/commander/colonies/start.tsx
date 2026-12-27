/** The beginning of a plan: what the player wants from the system, and what Eddington suggests for it. */
import { useMemo } from "react";
import { settingOf } from "../../colony/bodies";
import { buildingOf } from "../../colony/buildings";
import { goals, suggest } from "../../colony/goals";
import { newPlan, newStep, type GoalId, type Step } from "../../colony/plan";
import { explain } from "../../places/api";
import { Button, Empty, ErrorNotice, Grid, Hero, Loading, Notice, Panel, SystemName } from "../../ui";
import { count } from "../words";
import styles from "./colonies.module.css";
import { useColonySystem, useGo } from "./data";
import { Back, bodyWords, NotKept } from "./parts";
import type { Plans } from "./store";

export function Start({ address, save }: { address: string; save: Plans["save"] }) {
	const system = useColonySystem(address), record = system.data, go = useGo();
	const setting = useMemo(() => record && settingOf(record), [record]);
	const offers = useMemo(() => setting && goals.map(goal => ({ goal, ...suggest(goal, setting) })), [setting]);
	const begin = (goal: GoalId | null, steps: Step[]) => {
		const plan = { ...newPlan({ address, name: record!.name }, goal), steps };
		void save(plan);
		void go({ plan: plan.id }, true);
	};
	return <>
		<Hero size="small" seed={address} eyebrow={<Back />} title="Plan a colony" lede={record && <>What do you want from <SystemName name={record.name} address={address} />?</>} />
		{Boolean(system.error) && !record && <ErrorNotice retry={() => void system.refetch()}>The system could not be loaded. {explain(system.error)}</ErrorNotice>}
		{system.isPending && <Panel><Loading label="Loading the system" lines={6} /></Panel>}
		{record === null && <Panel><Empty title="Nobody reported this system" icon="telescope">Eddington knows neither its name nor its bodies. Visit it once with your collector running, then come back.</Empty></Panel>}
		{record && offers && <>
			<NotKept />
			{Number(record.population ?? 0) > 0 && <Notice>{count(record.population)} people live here already, so nobody can claim it. You can still plan what comes next if the colony is yours.</Notice>}
			{!setting!.grounds.size && <Notice tone="warn">Nobody reported the bodies of this system. Scan it first, and the suggestions know where to build.</Notice>}
			<Grid min="19rem">{offers.map(({ goal, steps, warning }) => <Panel key={goal.id} title={goal.title} note={goal.about} className={styles.goal}>
				{warning && <p className={styles.caution}>{warning}</p>}
				<ol>{steps.map(({ building, body, why }, index) => <li key={index}><strong>{buildingOf(building)!.name}</strong>{body !== null && <span> at {bodyWords(setting!.grounds.get(body)!, record.name)}</span>}<p>{why}</p></li>)}</ol>
				<Button look={warning ? "plain" : "primary"} onClick={() => begin(goal.id, steps.map(({ building, body }) => newStep(building, body)))}>Start with these {steps.length}<span className="visually-hidden">, {goal.title}</span></Button>
			</Panel>)}</Grid>
			<Panel title="Something else" note="Start with an empty plan and choose every building yourself."><Button onClick={() => begin(null, [])}>Start from nothing</Button></Panel>
		</>}
	</>;
}

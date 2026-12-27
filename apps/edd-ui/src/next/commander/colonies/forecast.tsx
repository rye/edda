/** What the ports of a plan will likely be, and why. */
import { economyNames } from "../../colony/buildings";
import { reserves, type Reserve } from "../../colony/bodies";
import type { Forecast } from "../../colony/economy";
import { marketNeeds, sells } from "../../colony/goods";
import { words } from "../../words";
import { Badge, ButtonLink, Empty, Field, Grid, Meter, Notice, Panel } from "../../ui";
import styles from "./colonies.module.css";
import { toColonies } from "./data";
import { bodyWords, Rules, type PlanView } from "./parts";

const strength = (value: number) => value.toLocaleString("en", { minimumFractionDigits: 1, maximumFractionDigits: 2 });

export function Forecasts({ plan, overview, change }: PlanView) {
	const { ports, setting, steps } = overview;
	const unplaced = steps.filter(({ step }) => step.body === null).length;
	return <>
		<Notice>These are estimates for the time when everything in this plan is built. A market sells more once more people live there, which takes weeks.</Notice>
		{unplaced > 0 && <Notice tone="warn">{unplaced === 1 ? "One building has" : `${unplaced} buildings have`} no body yet, so {unplaced === 1 ? "it is" : "they are"} missing here.</Notice>}
		{ports.length ? <Grid min="22rem">{ports.map(port => <Port key={port.port.id} forecast={port} plan={plan} overview={overview} />)}</Grid>
			: <Panel><Empty title="No port yet" icon="store" action={<ButtonLink icon="plus" {...toColonies({ plan: plan.id, add: "" })}>Add a building</ButtonLink>}>Ports have markets. Settlements, installations and hubs make their economies stronger.</Empty></Panel>}
		<Grid min="22rem">
			<Panel title="Reserves of the system" note="Major and pristine reserves make mining, industry and refining stronger. The game shows them for bodies with rings.">
				<Field label="Reserves" hint={plan.reserve ? "This is what you say." : setting.reserve ? `Reported: ${setting.reserve}.` : "Nobody reported them. The estimates leave them out."}><select value={plan.reserve ?? ""} onChange={({ target }) => change(plan => ({ ...plan, reserve: (target.value || null) as Reserve | null }))}>
					<option value="">As reported</option>{reserves.map(reserve => <option key={reserve} value={reserve}>{words(reserve)}</option>)}</select></Field>
			</Panel>
			<Rules />
		</Grid>
	</>;
}

function Port({ forecast, plan, overview: { steps, setting } }: { forecast: Forecast } & Pick<PlanView, "plan" | "overview">) {
	const { port, mix, parts, linked, unknown } = forecast;
	const sold = sells(forecast), likely = sold.filter(({ likely }) => likely), maybe = sold.filter(({ likely }) => !likely);
	const most = Math.max(1, mix[0]?.strength ?? 1);
	const missing = marketNeeds(forecast, steps.flatMap(({ building, step }) => step.body === null ? [] : [{ building, body: step.body }]));
	return <Panel title={port.name} note={`${port.name === port.building.name ? "" : `${port.building.name}, `}${port.building.place === "orbit" ? "in orbit of" : "on"} ${bodyWords(setting.grounds.get(port.body)!, plan.system.name)}`} className={styles.port}>
		{!linked && <p className={styles.caution}>A better port at this body takes all links, so this one only has its own economy.</p>}
		{mix.length ? <div className={styles.mix}>{mix.map(({ economy, strength: value, share }, index) => <Meter key={economy} label={economyNames[economy]} value={value} max={most} tone={index < 2 ? "accent" : "quiet"} text={`${strength(value)}, ${Math.round(share * 100)}%`} />)}</div>
			: <p className={styles.quiet}>Its economy is unknown, because nobody reported what this body is.</p>}
		{missing && <p className={styles.caution}>{missing}</p>}
		{likely.length > 0 && <div><h3>Will likely sell</h3><p className={styles.tags}>{likely.map(({ good }) => <Badge key={good.id} tone="ok">{good.name}</Badge>)}</p></div>}
		{maybe.length > 0 && <div><h3>May sell</h3><p className={styles.quiet}>Sources disagree about these, or they come from a weaker economy, whose goods the others may use up.</p><p className={styles.tags}>{maybe.map(({ good }) => <Badge key={good.id}>{good.name}</Badge>)}</p></div>}
		{unknown.length > 0 && <div><h3>Not known</h3><ul className={styles.unknown}>{unknown.map(text => <li key={text}>{text}</li>)}</ul></div>}
		<details className={styles.more}><summary>Why these economies</summary>{mix.map(({ economy, strength: value }) => <div key={economy} className={styles.reasons}><h4>{economyNames[economy]}<b>{strength(value)}</b></h4>
			<ul>{parts.filter(part => part.economy === economy).map(({ amount, why }, index) => <li key={index}><span>{why}</span><b data-low={amount < 0 || undefined}>{amount < 0 ? "−" : "+"}{strength(Math.abs(amount))}</b></li>)}</ul></div>)}</details>
	</Panel>;
}

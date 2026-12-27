/** The bodies of the system by what they orbit, with what stands and what is planned at each. */
import { useMemo, useState } from "react";
import type { Correction, Ground } from "../../colony/bodies";
import type { Planned } from "../../colony/overview";
import { corrected, limits } from "../../colony/plan";
import type { Station } from "../../places/api";
import { BodyArt } from "../../places/bodies";
import { bodyTree, isBody, type Orbiting } from "../../places/body-tree";
import { arrival, classWords, isCarrier, portKind, portLook, stationName } from "../../places/names";
import { Badge, ButtonLink, Chip, Chips, Empty, Field, Has, Icon, Panel, StationIcon } from "../../ui";
import styles from "./colonies.module.css";
import { toColonies } from "./data";
import { EconomyBadges, shortBody, type PlanView } from "./parts";

type Node = PlanView & { node: Orbiting; at: ReadonlyMap<number, { steps: Planned[]; stations: Station[] }>; shown: ReadonlySet<number> };

export function Bodies(shared: PlanView) {
	const { record, plan, overview } = shared;
	const [landable, setLandable] = useState(false), [used, setUsed] = useState(false);
	const tree = useMemo(() => bodyTree(record?.bodies ?? []), [record]);
	const at = useMemo(() => {
		const listed = new Set(plan.steps.flatMap(({ market }) => market ?? []));
		const all = new Map([...overview.setting.grounds.keys()].map(id => [id, { steps: [] as Planned[], stations: [] as Station[] }]));
		for (const planned of overview.steps) if (planned.step.body !== null) all.get(planned.step.body)?.steps.push(planned);
		for (const station of record?.stations ?? []) if (typeof station.body_id === "number" && !listed.has(station.id) && !isCarrier(station.type)) all.get(station.body_id)?.stations.push(station);
		return all;
	}, [overview, record, plan.steps]);
	const shown = useMemo(() => new Set([...overview.setting.grounds.values()].filter(ground => (!landable || ground.landable) && (!used || at.get(ground.id)!.steps.length + at.get(ground.id)!.stations.length > 0)).map(({ id }) => id)), [overview, landable, used, at]);
	if (!tree.length) return <Panel title="Bodies"><Empty title="No bodies known" icon="orbit">Nobody reported the bodies of this system. Scan it, and they appear here.</Empty></Panel>;
	return <Panel title="Bodies" note="Only the game shows how many building sites a body has. Look at the system map in architect mode, and enter them here.">
		<div className={styles.filters}><Chips label="Show"><Chip pressed={landable} onClick={() => setLandable(!landable)}>Landable</Chip><Chip pressed={used} onClick={() => setUsed(!used)}>With buildings</Chip></Chips></div>
		{shown.size ? <ul className={styles.tree}>{tree.map(node => <Branch key={node.body.body_id} {...shared} node={node} at={at} shown={shown} />)}</ul> : <Empty title="No body fits" icon="orbit" />}
	</Panel>;
}

/** Whether a body or anything around it is shown. */
const visible = ({ body, children }: Orbiting, shown: ReadonlySet<number>): boolean => shown.has(body.body_id) || children.some(child => visible(child, shown));

function Branch(props: Node) {
	const { node: { body, children }, overview, plan, at, shown } = props;
	const ground = overview.setting.grounds.get(body.body_id);
	const inside = children.filter(child => visible(child, shown));
	const below = inside.length > 0 && <ul>{inside.map(child => <Branch key={child.body.body_id} {...props} node={child} />)}</ul>;
	if (!isBody(body) || !ground) return below ? <li className={styles.pairOf}><span><Icon name="git-fork" />These orbit each other</span>{below}</li> : null;
	const { steps, stations } = at.get(ground.id)!;
	return <li>
		<div className={styles.body} data-other={!shown.has(ground.id) || undefined}>
			<BodyArt body={body} address={plan.system.address} />
			<div className={styles.bodyName}><strong>{shortBody(ground.name, plan.system.name)}</strong><small>{[classWords(body) ?? "Class unknown", arrival(body.arrival_ls), ground.gravity !== null && `${ground.gravity.toFixed(2)} g`].filter(Boolean).join(", ")}</small></div>
			<div className={styles.marks}>
				{ground.landable && <Has icon="plane-landing">Landable</Has>}{ground.rings && <Has icon="orbit">{body.kind === "star" ? "Belt" : "Rings"}</Has>}{ground.terraformable && <Has icon="sprout">Terraformable</Has>}
				{ground.biological && <Has icon="leaf">Life</Has>}{ground.geological && <Has icon="mountain">Geological</Has>}<EconomyBadges ground={ground} />
			</div>
			<ButtonLink icon="plus" {...toColonies({ plan: plan.id, view: "bodies", add: String(ground.id) })}>Build<span className="visually-hidden"> at {ground.name}</span></ButtonLink>
			{(steps.length > 0 || stations.length > 0) && <ul className={styles.here}>
				{steps.map(({ step, name, state, building }) => <li key={step.id}><Icon name={building.place === "orbit" ? "orbit" : "map-pin"} /><span>{plan.steps.indexOf(step) + 1}. {name}</span>{state !== "planned" && <Badge tone={state === "built" ? "ok" : "info"}>{state === "built" ? "Built" : "Under construction"}</Badge>}</li>)}
				{stations.map(station => <li key={station.id}><StationIcon type={portLook(station)} size="1.2em" /><span>{stationName(station)}<span className="visually-hidden">, {portKind(station)}</span></span><Badge>Not in the plan</Badge></li>)}
			</ul>}
			<Facts {...props} ground={ground} steps={steps} />
		</div>
		{below}
	</li>;
}

const answers = [["", "As reported"], ["yes", "Yes"], ["no", "No"]] as const;
const reported = (value: boolean | null) => value === null ? "nobody knows" : value ? "yes" : "no";
/** What the player adds or corrects: how many sites there are, and what nobody reported. */
function Facts({ plan, change, overview, ground, steps }: PlanView & { ground: Ground; steps: readonly Planned[] }) {
	const own = plan.bodies.find(({ id }) => id === ground.id), set = (next: Correction) => change(plan => corrected(plan, ground.id, next));
	const sites = (key: "orbit" | "surface", label: string) => <Field label={label}><input type="number" inputMode="numeric" min={0} max={limits.sites} placeholder="Unknown" value={own?.[key] ?? ""}
		onChange={({ target }) => { const value = target.value === "" ? undefined : Math.trunc(Number(target.value)); if (value === undefined || value >= 0 && value <= limits.sites) set({ [key]: value }); }} /></Field>;
	const fact = (key: "biological" | "geological" | "locked", label: string) => <Field label={label} hint={own?.[key] === undefined ? `Reported: ${reported(ground[key])}.` : "This is what you say."}>
		<select value={own?.[key] === undefined ? "" : own[key] ? "yes" : "no"} onChange={({ target }) => set({ [key]: target.value === "" ? undefined : target.value === "yes" })}>{answers.map(([id, text]) => <option key={id} value={id}>{text}</option>)}</select></Field>;
	const here = [...steps, ...overview.tenants.filter(({ body }) => body === ground.id)];
	const taken = (place: "orbit" | "surface") => here.filter(({ building }) => building.place === place).length;
	const line = ([["orbit", "in orbit"], ["surface", "on the ground"]] as const).filter(([place]) => ground.sites[place] !== null).map(([place, where]) => `${taken(place)} of ${ground.sites[place]} sites ${where} taken`).join(", ");
	const planet = ground.kind !== "star" && ground.kind !== "remnant";
	return <details className={styles.facts}><summary>{line || "Enter its building sites"}</summary><div className={styles.fields}>
		{sites("orbit", "Sites in orbit")}{ground.landable !== false && sites("surface", "Sites on the ground")}
		{/* Without ground to land on, these two don't count. */}{ground.landable !== false && <>{fact("biological", "Life on it")}{fact("geological", "Geological sites")}</>}
		{planet && <>{fact("locked", "Always the same side to its star")}</>}
	</div></details>;
}

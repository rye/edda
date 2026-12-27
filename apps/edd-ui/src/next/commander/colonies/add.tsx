/** Everything that can be built, with what each is good for, and what speaks against it at the chosen body. */
import { useMemo, useState } from "react";
import { bestPad, buildings, isPort, type Building } from "../../colony/buildings";
import { obstacles } from "../../colony/check";
import { materials, tonnes } from "../../colony/materials";
import { limits, newStep } from "../../colony/plan";
import { ledger } from "../../colony/points";
import { outsideOf } from "../../colony/standing";
import { usePageLocation } from "../../page-location";
import { Badge, Button, ButtonLink, Chip, Chips, Empty, Field, Notice, Panel } from "../../ui";
import styles from "./colonies.module.css";
import { about, toColonies, useGo, type Place } from "./data";
import { BodySelect, bodyWords, economyText, effectText, Obstacles, Price, type PlanView } from "./parts";

const groups: { id: string; label: string; test: (building: Building) => boolean }[] = [
	{ id: "ports", label: "Ports", test: isPort }, { id: "installations", label: "Installations in orbit", test: ({ kind }) => kind === "installation" },
	{ id: "settlements", label: "Settlements", test: ({ kind }) => kind === "settlement" }, { id: "hubs", label: "Hubs on the ground", test: ({ kind }) => kind === "hub" },
];
const matches = (building: Building, text: string) => !text || `${building.name} ${economyText(building)} ${building.good} ${building.layouts.map(({ name }) => name).join(" ")}`.toLowerCase().includes(text.toLowerCase());

export function Add({ plan, overview, record, change }: PlanView) {
	const place = usePageLocation().search as Place, go = useGo();
	const chosen = /^\d+$/.test(String(place.add)) && overview.setting.grounds.has(Number(place.add)) ? Number(place.add) : null;
	const ground = chosen === null ? undefined : overview.setting.grounds.get(chosen);
	const [group, setGroup] = useState<string>(), [text, setText] = useState(""), [possible, setPossible] = useState(false), [said, setSaid] = useState("");
	const offers = useMemo(() => {
		const now = overview.steps.map(({ step, building, state }) => ({ id: step.id, building, body: step.body, state }));
		return buildings.map(building => {
			const entry = ledger([...now, { id: "new", building }], plan.points, outsideOf(overview.outside)).entries.at(-1)!;
			return { building, entry, against: obstacles(building, ground, now, [...now, ...overview.tenants], entry) };
		});
	}, [overview, plan.points, ground]);
	const shown = offers.filter(({ building, against }) => matches(building, text.trim()) && (!possible || against.every(({ kind }) => kind === "note")));
	const full = plan.steps.length >= limits.steps;
	const add = (building: Building) => {
		change(plan => ({ ...plan, steps: [...plan.steps, newStep(building.id, chosen)] }));
		setSaid(`${building.name} is now step ${plan.steps.length + 1}.`);
	};
	return <Panel title={ground ? `Build at ${bodyWords(ground, plan.system.name)}` : "Add a building"} note="New buildings go to the end of the build order." actions={<ButtonLink icon="check" {...toColonies({ plan: plan.id, ...place.view && { view: place.view } })}>Done</ButtonLink>}>
		<div className={styles.scope}>
			<Field label="Body"><BodySelect value={chosen} onChange={body => void go({ plan: plan.id, ...place.view && { view: place.view }, add: body === null ? "" : String(body) }, true)} record={record} setting={overview.setting} system={plan.system.name} any="Choose later" /></Field>
			<Field label="Find"><input type="search" value={text} placeholder="Name, economy or what it does" maxLength={60} onChange={({ target }) => setText(target.value)} /></Field>
		</div>
		<div className={styles.filters}><Chips label="Show">
			<Chip pressed={group === undefined} onClick={() => setGroup(undefined)}>All</Chip>{groups.map(({ id, label }) => <Chip key={id} pressed={group === id} onClick={() => setGroup(id)}>{label}</Chip>)}
			<Chip pressed={possible} onClick={() => setPossible(!possible)}>Only what works now</Chip>
		</Chips></div>
		{full && <Notice tone="warn">A plan holds {limits.steps} buildings at most.</Notice>}
		<p className={styles.said} role="status">{said}</p>
		{groups.filter(({ id }) => group === undefined || id === group).map(({ id, label, test }) => {
			const list = shown.filter(({ building }) => test(building));
			return list.length > 0 && <section key={id} className={styles.group}><h3>{label}</h3><ul>{list.map(({ building, entry, against }) => {
				const never = against.some(({ kind }) => kind === "never"), pad = bestPad(building);
				return <li key={building.id} data-never={never || undefined}>
					<div className={styles.offer}><h4>{building.name}</h4><Price cost={entry.cost} gives={entry.gives} first={entry.first} /></div>
					<p>{building.good}</p>
					<p className={styles.tags}><Badge>Tier {building.tier}</Badge><Badge tone={building.economy ? "info" : "quiet"}>{economyText(building)}</Badge>{pad && <Badge>{pad} pad</Badge>}<Badge>about {about(tonnes(materials(building.id, entry.first)))}</Badge></p>
					{effectText(building.effects) && <p className={styles.quiet}>{effectText(building.effects)}</p>}
					{building.unsure && <p className={styles.quiet}>{building.unsure}</p>}
					<Obstacles list={against} />
					<Button icon="plus" disabled={never || full} onClick={() => add(building)}>{never ? "Not possible here" : against.some(({ kind }) => kind === "later") ? "Add anyway" : "Add"}<span className="visually-hidden">: {building.name}</span></Button>
				</li>;
			})}</ul></section>;
		})}
		{!shown.some(({ building }) => group === undefined || groups.find(({ id }) => id === group)!.test(building)) && <Empty title="Nothing fits" icon="search">Choose another body, or show more kinds of buildings.</Empty>}
	</Panel>;
}

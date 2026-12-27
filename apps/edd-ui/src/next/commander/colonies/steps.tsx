/** The build order. Steps move by dragging their handle, or with the arrow keys while it has the focus. */
import { useLayoutEffect, useRef, useState, type PointerEvent } from "react";
import { buildingOf } from "../../colony/buildings";
import { tonnes } from "../../colony/materials";
import type { Planned } from "../../colony/overview";
import { clean, limits, moved, states, type State, type Step } from "../../colony/plan";
import { isIn, siteName } from "../../colony/standing";
import { useSites } from "../../places/api";
import { Badge, Button, Empty, Field, Icon, type Tone } from "../../ui";
import styles from "./colonies.module.css";
import { about, tons } from "./data";
import { BodySelect, bodyWords, BuildingOptions, economyText, effectText, NotDone, Obstacles, Price, useDraft, type PlanView } from "./parts";

const stateWords: Record<State, [text: string, tone: Tone]> = { planned: ["Planned", "quiet"], building: ["Under construction", "info"], built: ["Built", "ok"] };

/** Moves a step while the pointer holds its handle. `at` is the place where it would go. */
interface Drag { id: string; from: number; at: number; start: number; by: number; middles: number[] }

export function Steps(shared: PlanView) {
	const { plan, overview, change } = shared;
	const list = useRef<HTMLOListElement>(null), refocus = useRef<string>(undefined);
	const [drag, setDrag] = useState<Drag>(), [said, setSaid] = useState("");
	const move = (from: number, to: number, focus = false) => {
		const at = Math.max(0, Math.min(plan.steps.length - 1, to));
		if (at === from) return;
		const { id } = plan.steps[from]!;
		if (focus) refocus.current = id;
		setSaid(`${overview.steps[from]!.name} is now step ${at + 1} of ${plan.steps.length}.`);
		change(plan => ({ ...plan, steps: moved(plan.steps, plan.steps.findIndex(step => step.id === id), at) }));
	};
	// A row that moves in the page can lose the focus.
	useLayoutEffect(() => {
		if (!refocus.current) return;
		list.current?.querySelector<HTMLElement>(`[data-handle="${refocus.current}"]`)?.focus();
		refocus.current = undefined;
	}, [plan.steps]);
	const y = (event: PointerEvent) => event.clientY + window.scrollY;
	const hold = (event: PointerEvent<HTMLButtonElement>, from: number, id: string) => {
		if (event.button !== 0) return;
		event.currentTarget.setPointerCapture?.(event.pointerId);
		const middles = [...list.current!.children].map(row => { const { top, height } = row.getBoundingClientRect(); return top + window.scrollY + height / 2; });
		setDrag({ id, from, at: from, start: y(event), by: 0, middles });
	};
	const pull = (event: PointerEvent) => {
		if (!drag) return;
		const by = y(event) - drag.start, middle = drag.middles[drag.from]! + by;
		// Near an edge of the window the page moves along.
		if (event.clientY < 110) window.scrollBy(0, -14);
		else if (event.clientY > window.innerHeight - 90) window.scrollBy(0, 14);
		setDrag({ ...drag, by, at: drag.middles.filter((other, index) => index !== drag.from && other < middle).length });
	};
	const drop = () => { if (drag) { setDrag(undefined); move(drag.from, drag.at); } };
	if (!plan.steps.length) return <Empty title="Nothing planned yet" icon="hammer">{overview.outside.length ? "Add what stands here already, or what you want to build." : "Add a port in orbit first. It claims the system and costs no points."}</Empty>;
	return <>
		<p className="visually-hidden" role="status">{said}</p>
		<ol ref={list} className={styles.steps} data-dragging={drag ? true : undefined}>{overview.steps.map((planned, index) => <li key={planned.step.id} data-state={planned.state} data-stuck={planned.entry.missing && planned.state === "planned" ? true : undefined}
			data-held={drag?.id === planned.step.id || undefined} style={drag?.id === planned.step.id ? { transform: `translateY(${drag.by}px)` } : undefined}
			data-drop={drag && drag.at !== drag.from && drag.at === index ? drag.at > drag.from ? "after" : "before" : undefined}>
			<button type="button" className={styles.handle} data-handle={planned.step.id} aria-label={`Move ${planned.name}, step ${index + 1} of ${plan.steps.length}, with the arrow keys`} title="Drag, or press the arrow keys"
				onPointerDown={event => hold(event, index, planned.step.id)} onPointerMove={pull} onPointerUp={drop} onPointerCancel={() => setDrag(undefined)}
				onKeyDown={event => {
					const to = { ArrowUp: index - 1, ArrowDown: index + 1, Home: 0, End: plan.steps.length - 1 }[event.key];
					if (event.key === "Escape") setDrag(undefined);
					if (to === undefined) return;
					event.preventDefault();
					move(index, to, true);
				}}><b>{index + 1}</b><Icon name="arrow-up-down" /></button>
			<Row {...shared} planned={planned} index={index} move={to => move(index, to)} />
		</li>)}</ol>
	</>;
}

function Row({ planned, index, move, ...shared }: PlanView & { planned: Planned; index: number; move: (to: number) => void }) {
	const { step, building, name, ground, state, failed, entry, obstacles, needs, exact } = planned, { plan } = shared;
	const [open, setOpen] = useState(false);
	const [word, tone]: readonly [string, Tone] = failed ? ["Failed", "danger"] : stateWords[state];
	return <div><details className={styles.step} open={open} onToggle={event => setOpen(event.currentTarget.open)}>
		<summary>
			<span className={styles.stepName}><strong>{name}</strong><small>{name !== building.name && `${building.name}, `}{ground ? `at ${bodyWords(ground, plan.system.name)}` : "no body yet"}</small></span>
			<Price cost={entry.cost} gives={entry.gives} first={entry.first} stands={state !== "planned"} />
			<span className={styles.left}>{state !== "built" && <>Left: <b>{entry.left.two}</b> T2 <b>{entry.left.three}</b> T3</>}</span>
			<Badge tone={tone}>{word}</Badge>
			<Icon name="chevron-down" />
		</summary>
		{open && <Obstacles list={obstacles} />}
		{open && <Details {...shared} step={step} good={building.good} facts={[economyText(building), effectText(building.effects), needs.length > 0 && (exact ? `Still needs ${tons(tonnes(needs))}` : `Takes about ${about(tonnes(needs))}`), building.unsure]} index={index} move={move} state={state} failed={failed} />}
	</details>
		{/* What stops a step has to be seen without opening it, and a closed step hides all but its summary. */}
		{!open && <Obstacles list={obstacles.filter(({ kind }) => kind !== "note")} />}
	</div>;
}

function Details({ step, good, facts, index, move, state, failed, ...shared }: PlanView & { step: Step; good: string; facts: (string | false | undefined)[]; index: number; move: (to: number) => void; state: State; failed: boolean }) {
	const { plan, overview, change, record } = shared, building = buildingOf(step.building)!;
	const sites = useSites(true);
	const set = (next: Partial<Step>) => change(plan => ({ ...plan, steps: plan.steps.map(one => one.id === step.id ? { ...one, ...next } : one) }));
	const taken = new Set(plan.steps.filter(({ id }) => id !== step.id).flatMap(({ market }) => market ?? []));
	const here = (sites.data ?? []).filter(site => isIn(site, plan.system) && !taken.has(site.market_id));
	return <div className={styles.details}>
		<p>{good}</p>
		<p className={styles.quiet}>{facts.filter(Boolean).join(". ")}.</p>
		<div className={styles.fields}>
			{state !== "planned" && <Field label="Building" hint="Choose another one if this is wrong."><select value={building.id} onChange={({ target }) => set({ building: target.value, layout: null })}><BuildingOptions /></select></Field>}
			<Field label="Body"><BodySelect value={step.body} onChange={body => set({ body })} record={record} setting={overview.setting} system={plan.system.name} any="Not chosen yet" /></Field>
			<Field label="Name" hint="As you like. The game lets you name it, too."><Named value={step.name} onChange={name => set({ name })} placeholder={building.name} /></Field>
			{building.layouts.length > 1 && <Field label="Layout"><select value={step.layout ?? ""} onChange={({ target }) => set({ layout: target.value || null })}>
				<option value="">Any</option>{building.layouts.map(({ name, pads: [small, medium, large] }) => <option key={name} value={name}>{name}{small + medium + large > 0 && `: ${[[small, "small"], [medium, "medium"], [large, "large"]].filter(([amount]) => amount).map(([amount, size]) => `${amount} ${size}`).join(", ")} pads`}</option>)}</select></Field>}
			<Field label="State" hint={failed ? "Your journal says that the construction failed." : state !== step.state ? `Your journal says: ${stateWords[state][0].toLowerCase()}.` : undefined}><select value={step.state} onChange={({ target }) => set({ state: target.value as State })}>{states.map(id => <option key={id} value={id}>{stateWords[id][0]}</option>)}</select></Field>
			{(here.length > 0 || step.market) && <Field label="Station or construction site" hint="Then the plan follows what your journal says about it."><select value={step.market ?? ""} onChange={({ target }) => set({ market: target.value || null })}>
				<option value="">None</option>{here.map(site => <option key={site.market_id} value={site.market_id}>{siteName(site)}</option>)}{step.market && !here.some(({ market_id }) => market_id === step.market) && <option value={step.market}>{step.name || "A station"}</option>}</select></Field>}
		</div>
		<div className={styles.tools}>
			<Button icon="chevron-up" disabled={index === 0} onClick={() => move(index - 1)}>Earlier</Button><Button icon="chevron-down" disabled={index === plan.steps.length - 1} onClick={() => move(index + 1)}>Later</Button>
			<Button look="quiet" icon="x" onClick={() => change(plan => ({ ...plan, steps: plan.steps.filter(({ id }) => id !== step.id) }))}>Remove from the plan</Button>
		</div>
	</div>;
}

/** The name of a step. */
function Named({ value, onChange, ...rest }: { value: string; onChange: (value: string) => Promise<boolean>; placeholder: string }) {
	const { text, set, done, failed } = useDraft(value, text => clean(text, limits.name), onChange);
	return <><input type="text" maxLength={limits.name} value={text} onChange={({ target }) => set(target.value)} onBlur={() => void done()} onKeyDown={event => { if (event.key === "Enter") void done(); }} {...rest} />{failed && <NotDone again={() => void done()} />}</>;
}

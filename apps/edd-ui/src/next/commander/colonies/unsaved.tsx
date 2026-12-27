/** What the player has to know or decide about a change that isn't saved. */
import { useEffect, useRef, useState } from "react";
import { differences } from "../../colony/compare";
import type { Setting } from "../../colony/bodies";
import type { Plan } from "../../colony/plan";
import { Ago, Button, Notice, Panel } from "../../ui";
import { plural } from "../words";
import styles from "./colonies.module.css";
import { useGo } from "./data";
import { leftInBrowser } from "./keep";
import { bodyWords } from "./parts";
import type { Book, Draft } from "./store";

/** Nothing as long as the plan is saved, or on its way. */
export function Unsaved({ id, draft, book, setting }: { id: string; draft?: Draft; book: Book; /** The bodies of the system, where the page has them. */ setting?: Setting }) {
	const go = useGo(), [open, setOpen] = useState(false);
	const problem = draft?.problem;
	if (!draft || !problem) return null;
	const { plan, system: { name } } = draft;
	if ("why" in problem) return <div className={styles.unsaved}><Notice tone="danger" action={<div className={styles.choices}>
		<Button icon="refresh-cw" onClick={() => book.again(id)}>Try again</Button>
		<Button look="quiet" onClick={() => book.giveUp(id)}>{!plan ? "Keep it" : draft.was ? "Undo my changes" : "Discard it"}</Button></div>}>
		{plan ? `The plan for ${name} isn't saved. ${problem.why}` : `The plan for ${name} could not be deleted. ${problem.why}`}</Notice></div>;
	const { other } = problem;
	if (plan && other && open) return <Versions setting={setting} mine={plan} other={other.plan} choose={choice => { const copy = book.choose(id, choice); if (copy) void go({ plan: copy }, true); }} />;
	return <div className={styles.unsaved}><Notice tone="warn" action={<div className={styles.choices}>
		{plan && other ? <Button look="primary" onClick={() => setOpen(true)}>Compare and choose</Button> : <>
			<Button onClick={() => book.choose(id, "mine")}>{plan ? "Keep it" : "Delete it anyway"}</Button>
			<Button look="quiet" onClick={() => book.choose(id, "other")}>{plan ? "Delete it here, too" : "Keep it"}</Button></>}</div>}>
		{!plan ? `The plan for ${name} was changed in another tab or on another device, so it isn't deleted.`
			: other ? `The plan for ${name} was also changed in another tab or on another device, so yours isn't saved.`
				: `The plan for ${name} was deleted in another tab or on another device. What you have here isn't saved.`}</Notice></div>;
}

function Versions({ setting, mine, other, choose }: { setting?: Setting; mine: Plan; other: Plan; choose: (choice: "mine" | "other" | "both") => void }) {
	const box = useRef<HTMLDivElement>(null);
	useEffect(() => box.current?.focus(), []);
	const bodyOf = (id: number) => {
		const ground = setting?.grounds.get(id);
		return ground ? `at ${bodyWords(ground, mine.system.name)}` : `at body number ${id}`;
	};
	const version = (title: string, plan: Plan) => <div><strong>{title}</strong><small>{plural(plan.steps.length, "building")}, changed <Ago time={plan.updated_at} /></small></div>;
	return <div ref={box} tabIndex={-1} className={styles.versions}><Panel title={`Two versions of the plan for ${mine.system.name}`} note="It was changed here and in another tab or on another device. Nothing is lost until you choose.">
		<div className={styles.both}>{version("Yours", mine)}{version("The other one", other)}</div>
		<ul className={styles.differences}>{differences(mine, other, bodyOf).map(({ what, mine, other }) => <li key={what}><h3>{what}</h3>
			<p><span className="visually-hidden">Yours: </span>{mine}</p><p><span className="visually-hidden">The other one: </span>{other}</p></li>)}</ul>
		<div className={styles.tools}><Button look="primary" onClick={() => choose("both")}>Keep both as two plans</Button><Button onClick={() => choose("mine")}>Keep only yours</Button><Button onClick={() => choose("other")}>Keep only the other one</Button></div>
	</Panel></div>;
}

/** Plans from before the server had accounts, or this browser from before the player signed in. They wait until somebody takes them. */
export function LeftInBrowser({ book }: { book: Book }) {
	const [{ plans, unreadable }, look] = useState(leftInBrowser), [busy, setBusy] = useState(false), [failed, setFailed] = useState<string>();
	const names = [...plans.map(({ plan }) => plan.system.name), ...unreadable];
	if (!names.length) return null;
	const take = async () => {
		setBusy(true);
		setFailed(await book.takeFromBrowser());
		look(leftInBrowser());
		setBusy(false);
	};
	return <Panel title="Plans in this browser" note="They were made here without an account. Anybody who uses this browser can see them, and no other device has them.">
		<p className={styles.moving}>{names.join(", ")}</p>
		{failed && <Notice tone="danger">Not all of them could be moved. {failed}</Notice>}
		{plans.length > 0 ? <Button icon="user" disabled={busy} onClick={() => void take()}>{busy ? "Moving…" : `Move ${plans.length === 1 ? "it" : "them"} to your account`}</Button> : <p className={styles.quiet}>A newer version of this page made {names.length === 1 ? "it" : "them"}. Reload the page to move {names.length === 1 ? "it" : "them"}.</p>}
	</Panel>;
}

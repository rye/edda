/** Small parts that several pages about colonies share. */
import { Link } from "@tanstack/react-router";
import { useCallback, useEffect, useRef, useState } from "react";
import { bodyEconomies, type Ground, type Setting } from "../../colony/bodies";
import { buildings, economyNames, effectNames, type Building, type Effects, type Points } from "../../colony/buildings";
import type { Obstacle } from "../../colony/check";
import type { Plan } from "../../colony/plan";
import type { Overview } from "../../colony/overview";
import type { Standing } from "../../colony/standing";
import { doubts, sources } from "../../colony/sources";
import { classWords } from "../../places/names";
import type { SystemRecord } from "../../places/api";
import { bodyTree, isBody, type Orbiting } from "../../places/body-tree";
import { Badge, Button, classes, Icon, Notice, Panel } from "../../ui";
import styles from "./colonies.module.css";
import { toColonies } from "./data";
import { storage } from "./store";

/** What every view of a plan gets. */
export interface PlanView { plan: Plan; overview: Overview; record?: SystemRecord; /** Works on the plan as it is by then, so that two quick changes both count. False if it could not be kept. */ change: (next: (plan: Plan) => Plan) => Promise<boolean> }

/** Shown as long as plans are only kept in the page. */
export const NotKept = () => storage.current.lasting ? null : <Notice tone="warn">Plans aren't saved yet. They stay until you close or reload this page, so copy what you want to keep.</Notice>;
export const Back = () => <Link className={styles.back} {...toColonies()}><Icon name="arrow-left" />All colonies</Link>;

/**
 * Text that is kept a moment after the last key, and when the player leaves the field or the page.
 * If it can't be kept it stays in the field, and `failed` says so. `fit` makes it fit to be kept.
 */
export function useDraft(value: string, fit: (text: string) => string, keep: (text: string) => Promise<boolean>) {
	const [text, setText] = useState(value), [failed, setFailed] = useState(false);
	const now = useRef({ text: value, kept: value, fit, keep }), timer = useRef<ReturnType<typeof setTimeout>>(undefined);
	Object.assign(now.current, { fit, keep });
	const done = useCallback(async () => {
		clearTimeout(timer.current);
		const draft = now.current, next = draft.fit(draft.text), before = draft.kept;
		if (next === before) return;
		draft.kept = next;
		const kept = await draft.keep(next);
		if (!kept && draft.kept === next) draft.kept = before;
		setFailed(!kept);
	}, []);
	useEffect(() => {
		window.addEventListener("pagehide", done);
		return () => { window.removeEventListener("pagehide", done); void done(); };
	}, [done]);
	const set = (text: string) => {
		setText(text);
		now.current.text = text;
		clearTimeout(timer.current);
		timer.current = setTimeout(done, 600);
	};
	return { text, set, done, failed };
}
/** Below a field whose text could not be kept. */
export const NotDone = ({ again }: { again: () => void }) => <span className={styles.notDone} role="alert">This isn't kept yet. <Button look="quiet" onClick={again}>Try again</Button></span>;

const icons = { never: "x", later: "clock", note: "info" } as const;
/** What speaks against a building, one line each. */
export const Obstacles = ({ list }: { list: readonly Obstacle[] }) => list.length ? <ul className={styles.obstacles}>{list.map(({ kind, text }) =>
	<li key={text} data-kind={kind}><Icon name={icons[kind]} /><span>{text}</span></li>)}</ul> : null;

const tiers = [["two", "T2"], ["three", "T3"]] as const;
/** What a building costs and gives, as "−1 T2 +1 T3". */
export function Price({ cost, gives, first, stands }: { cost: Points; gives: Points; first?: boolean; /** Whether it is there already. */ stands?: boolean }) {
	const parts = [
		...tiers.flatMap(([key, tier]) => cost[key] ? [{ key: `cost ${tier}`, text: `−${cost[key]} ${tier}`, spoken: `costs ${cost[key]} ${tier}`, gain: false }] : []),
		...tiers.flatMap(([key, tier]) => gives[key] ? [{ key: `gives ${tier}`, text: `+${gives[key]} ${tier}`, spoken: `gives ${gives[key]} ${tier}`, gain: true }] : []),
	];
	return <span className={styles.price}>{first && <span className={styles.free}>{stands ? "First port" : "First port, free"}</span>}{parts.map(({ key, text, spoken, gain }) => <b key={key} data-gain={gain || undefined}><span aria-hidden="true">{text}</span><span className="visually-hidden">{spoken}</span></b>)}</span>;
}

const signed = (value: number) => value > 0 ? `+${value}` : `−${Math.abs(value)}`;
/** "Wealth +5, Standard of living −2", or undefined if it changes nothing. */
export const effectText = (effects: Effects) => (Object.keys(effectNames) as (keyof Effects)[]).filter(key => effects[key]).map(key => `${effectNames[key]} ${signed(effects[key])}`).join(", ") || undefined;
export const economyText = ({ economy }: Building) => economy === "body" ? "Economy of its body" : economy ? economyNames[economy] : "No economy";

export const EconomyBadges = ({ ground }: { ground: Ground }) => <>{bodyEconomies(ground).map(({ economy, why }) => <span key={economy} title={why}><Badge tone="info">{economyNames[economy]}</Badge></span>)}</>;

/** The bodies in the order of the tree, each with how deep it is. */
export function inOrder(record: SystemRecord | undefined, setting: Setting): { ground: Ground; depth: number }[] {
	const walk = (nodes: readonly Orbiting[], depth: number): { ground: Ground; depth: number }[] => nodes.flatMap(({ body, children }) => {
		const ground = setting.grounds.get(body.body_id);
		return [...isBody(body) && ground ? [{ ground, depth }] : [], ...walk(children, depth + Number(isBody(body)))];
	});
	return walk(bodyTree(record?.bodies ?? []), 0);
}
export const shortBody = (name: string, system: string) => name.startsWith(`${system} `) ? name.slice(system.length + 1) : name;

/** "body 2 a" or "star A". A body with a name of its own needs no such word. */
export function bodyWords(ground: Pick<Ground, "name" | "kind">, system: string) {
	const star = ground.kind === "star" || ground.kind === "remnant";
	if (ground.name === system) return star ? "the star" : "the body";
	const short = shortBody(ground.name, system);
	return short === ground.name ? short : `${star ? "star" : "body"} ${short}`;
}

/** Chooses one of the bodies. */
export function BodySelect({ value, onChange, record, setting, system, any, ...rest }: {
	value: number | null; onChange: (body: number | null) => void; record?: SystemRecord; setting: Setting; system: string; /** What it says without a body. */ any: string; id?: string; className?: string; "aria-label"?: string;
}) {
	return <select {...rest} className={classes(rest.className)} value={value ?? ""} onChange={({ target }) => onChange(target.value === "" ? null : Number(target.value))}>
		<option value="">{any}</option>
		{inOrder(record, setting).map(({ ground, depth }) => <option key={ground.id} value={ground.id}>{"\u2003".repeat(Math.min(3, depth))}{shortBody(ground.name, system)}, {[classWords({ kind: ground.kind === "star" || ground.kind === "remnant" ? "star" : "planet", class: ground.class } as never)?.toLowerCase() ?? "class unknown", ground.landable && "landable", ground.rings && "rings"].filter(Boolean).join(", ")}</option>)}
	</select>;
}

export const BuildingOptions = ({ place, prefix = "" }: { place?: Building["place"]; prefix?: string }) => <>{buildings.filter(one => !place || one.place === place).map(({ id, name }) => <option key={id} value={prefix + id}>{name}</option>)}</>;
/** "Your construction site, finished", or which building a station likely is. */
export const standingWords = ({ guess, own, state }: Standing) => guess ? `${guess.sure ? "" : "Probably a "}${buildings.find(({ id }) => id === guess.id)!.name}`
	: `${own ? "Your" : "A"} construction site${state === "built" ? ", finished" : ""}`;

/** What the forecasts rest on. */
export const Rules = () => <Panel title="How sure is this?">
	<p className={styles.quiet}>Points, links and economies are estimates. The game explains only a part of its rules, and players measured the rest.</p>
	<details className={styles.more}><summary>What is uncertain, and the sources</summary>
		<ul>{doubts.map(text => <li key={text}>{text}</li>)}</ul>
		<ul>{sources.map(({ name, url, date, gives }) => <li key={name}><a href={url} target="_blank" rel="noreferrer">{name}</a>, {date}. {gives}</li>)}</ul>
	</details>
</Panel>;

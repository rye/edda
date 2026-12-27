/** The Colonies section: the commander's plans and construction sites, or one plan. The address says which. */
import { Link } from "@tanstack/react-router";
import { useContext, useState } from "react";
import { sessionContext } from "../../access";
import { usePageLocation } from "../../page-location";
import { SystemSearch, useDirectory } from "../../system-directory";
import { Button, Empty, ErrorNotice, Hero, Icon, Loading, Notice, Panel, Ago } from "../../ui";
import { goalOf } from "../../colony/goals";
import type { Plan } from "../../colony/plan";
import { plural } from "../words";
import styles from "./colonies.module.css";
import { addressOf, toColonies, useGo, type Place } from "./data";
import { PlanPage } from "./plan";
import { SitesPanel } from "./sites";
import { Start } from "./start";
import { usePlans, type Plans } from "./store";
import { LeftInBrowser, Unsaved } from "./unsaved";

export function Colonies() {
	const place = usePageLocation().search as Place;
	const own = usePlans(), { plans, drafts, book } = own;
	const { revision } = useContext(sessionContext);
	// The plan that the player deleted last.
	const [gone, setGone] = useState<Plan>();
	const address = addressOf(place.system), asked = plans?.find(({ id }) => id === place.plan);
	// A link to a system opens the plan that is there already.
	const plan = asked ?? (address === undefined ? undefined : plans?.find(({ system }) => system.address === address));
	if (plan) return <PlanPage key={`${revision} ${plan.id}`} plan={plan} draft={drafts.get(plan.id)} book={book} remove={plan => { book.remove(plan.id); setGone(plan); }} />;
	if (address !== undefined && plans) return <Start key={address} address={address} add={plan => book.add(plan)} />;
	return <Overview own={own} gone={gone} forget={() => setGone(undefined)} lost={place.plan !== undefined && plans !== undefined} wrong={place.system !== undefined && address === undefined} />;
}

function PlanCard({ plan, unsaved }: { plan: Plan; unsaved: boolean }) {
	const built = plan.steps.filter(({ state }) => state === "built").length;
	return <li><Link className={styles.card} {...toColonies({ plan: plan.id })}>
		<strong>{plan.system.name}</strong><span>{goalOf(plan.goal)?.title ?? "No goal chosen"}</span>
		<span>{plan.steps.length ? `${built} of ${plural(plan.steps.length, "building")} done` : "Nothing planned yet"}</span><small>{unsaved ? "Not saved" : <>Changed <Ago time={plan.updated_at} /></>}</small>
	</Link></li>;
}

function Overview({ own: { plans, shelf, drafts, book, failed, retry }, gone, forget, lost, wrong }: { own: Plans; gone?: Plan; forget: () => void; lost: boolean; wrong: boolean }) {
	const go = useGo(), { available } = useDirectory();
	return <>
		<Hero size="small" seed="colonies" title="Colonies" lede="Plan what to build in a system, in which order, and what to haul there." />
		{gone && !drafts.get(gone.id)?.problem && !plans?.some(({ id }) => id === gone.id) && <Notice action={<Button onClick={() => { book.add(gone); forget(); }}>Undo</Button>}>The plan for {gone.system.name} is deleted.</Notice>}
		{[...drafts].map(([id, draft]) => <Unsaved key={id} id={id} draft={draft} book={book} />)}
		{lost && <Notice tone="warn">That plan is not here any more.</Notice>}
		{wrong && <Notice tone="warn">That link names no system.</Notice>}
		{failed && <ErrorNotice retry={retry}>Your plans could not be loaded.</ErrorNotice>}
		<Panel title="Your plans" note={shelf && (shelf.kept === "account" ? "Only you can see them." : "This browser keeps them. No other device has them, and they go when you clear its data.")}>
			{plans?.length ? <ul className={styles.plans}>{plans.map(plan => <PlanCard key={plan.id} plan={plan} unsaved={drafts.get(plan.id)?.problem !== undefined} />)}</ul>
				: !plans && !failed ? <Loading label="Loading your plans" /> : plans && <Empty title="No plans yet" icon="flag">Choose a system, and Eddington suggests the first buildings for what you want there.</Empty>}
			{shelf && shelf.unreadable.length > 0 && <Notice tone="warn">This page can't read the {shelf.unreadable.length === 1 ? "plan" : "plans"} for {shelf.unreadable.join(", ")}. A newer version made {shelf.unreadable.length === 1 ? "it" : "them"}. Reload the page.</Notice>}
			{available ? <div className={styles.new}><h3><Icon name="plus" />Plan a system</h3><SystemSearch label="Name of the system" onSelect={({ address }) => void go({ system: address })} /></div>
				: <p className={styles.quiet}>Systems can't be looked up by name right now.</p>}
		</Panel>
		{shelf?.kept === "account" && <LeftInBrowser book={book} />}
		<SitesPanel plans={plans ?? []} />
	</>;
}

/** The Colonies section: the commander's plans and construction sites, or one plan. The address says which. */
import { Link } from "@tanstack/react-router";
import { useContext } from "react";
import { sessionContext } from "../../access";
import { usePageLocation } from "../../page-location";
import { SystemSearch, useDirectory } from "../../system-directory";
import { Empty, ErrorNotice, Hero, Icon, Loading, Notice, Panel, Ago } from "../../ui";
import { goalOf } from "../../colony/goals";
import type { Plan } from "../../colony/plan";
import { plural } from "../words";
import styles from "./colonies.module.css";
import { addressOf, toColonies, useGo, type Place } from "./data";
import { NotKept } from "./parts";
import { PlanPage } from "./plan";
import { SitesPanel } from "./sites";
import { Start } from "./start";
import { usePlans } from "./store";

export function Colonies() {
	const place = usePageLocation().search as Place;
	const own = usePlans(), { plans } = own;
	const { revision } = useContext(sessionContext);
	const address = addressOf(place.system), asked = plans?.find(({ id }) => id === place.plan);
	// A link to a system opens the plan that is there already.
	const plan = asked ?? (address === undefined ? undefined : plans?.find(({ system }) => system.address === address));
	if (plan) return <PlanPage key={`${revision} ${plan.id}`} plan={plan} update={own.update} remove={own.remove} />;
	if (address !== undefined && plans) return <Start key={address} address={address} save={own.save} />;
	return <Overview own={own} lost={place.plan !== undefined && plans !== undefined} wrong={place.system !== undefined && address === undefined} />;
}

function PlanCard({ plan }: { plan: Plan }) {
	const built = plan.steps.filter(({ state }) => state === "built").length;
	return <li><Link className={styles.card} {...toColonies({ plan: plan.id })}>
		<strong>{plan.system.name}</strong><span>{goalOf(plan.goal)?.title ?? "No goal chosen"}</span>
		<span>{plan.steps.length ? `${built} of ${plural(plan.steps.length, "building")} done` : "Nothing planned yet"}</span><small>Changed <Ago time={plan.updated_at} /></small>
	</Link></li>;
}

function Overview({ own: { plans, failed, retry }, lost, wrong }: { own: ReturnType<typeof usePlans>; lost: boolean; wrong: boolean }) {
	const go = useGo(), { available } = useDirectory();
	return <>
		<Hero size="small" seed="colonies" title="Colonies" lede="Plan what to build in a system, in which order, and what to haul there." />
		{lost && <Notice tone="warn">That plan is not here any more.</Notice>}
		{wrong && <Notice tone="warn">That link names no system.</Notice>}
		{failed && <ErrorNotice retry={retry}>Your plans could not be loaded.</ErrorNotice>}
		<Panel title="Your plans">
			{plans?.length ? <><NotKept /><ul className={styles.plans}>{plans.map(plan => <PlanCard key={plan.id} plan={plan} />)}</ul></>
				: !plans && !failed ? <Loading label="Loading your plans" /> : plans && <Empty title="No plans yet" icon="flag">Choose a system, and Eddington suggests the first buildings for what you want there.</Empty>}
			{available ? <div className={styles.new}><h3><Icon name="plus" />Plan a system</h3><SystemSearch label="Name of the system" onSelect={({ address }) => void go({ system: address })} /></div>
				: <p className={styles.quiet}>Systems can't be looked up by name right now.</p>}
		</Panel>
		<SitesPanel plans={plans ?? []} />
	</>;
}

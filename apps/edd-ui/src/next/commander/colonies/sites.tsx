/** The construction sites that the commander's own journal reports. */
import { Link } from "@tanstack/react-router";
import { useMemo, useState } from "react";
import type { Plan } from "../../colony/plan";
import { trips } from "../../colony/materials";
import { explain, useDepot, useSites, type Site } from "../../places/api";
import { buildOf } from "../../places/construction-data";
import { stationName } from "../../places/names";
import { Ago, Badge, Button, ButtonLink, Empty, ErrorNotice, Loading, Meter, Panel } from "../../ui";
import { plural } from "../words";
import styles from "./colonies.module.css";
import { addressOf, needsOf, tons, toColonies, useShip } from "./data";
import { Needs } from "./needs";

export const siteName = (site: Site) => stationName({ name: site.identity?.station_name });
/** Whether a site belongs to a system, by its address, or by its name in reports without one. */
export const isIn = (site: Site, { address, name }: Plan["system"]) => site.identity?.system_address ? addressOf(site.identity.system_address) === address : site.identity?.system_name === name;

function Left({ site }: { site: Site }) {
	const depot = useDepot(site.market_id), ship = useShip();
	const needs = useMemo(() => needsOf(depot.data?.snapshot?.resources ?? []), [depot.data]);
	if (depot.isPending) return <Loading label="Loading what is left" lines={4} />;
	if (depot.error && !depot.data) return <ErrorNotice retry={() => void depot.refetch()}>What is left could not be loaded. {explain(depot.error)}</ErrorNotice>;
	if (!depot.data?.snapshot?.resources?.length) return <p className={styles.quiet}>Your last visit there listed no materials. Dock there once more, and they appear here.</p>;
	return <Needs title={`${siteName(site)}: still to bring`} needs={needs} address={addressOf(site.identity?.system_address)} room={ship?.room} />;
}

function SiteRow({ site, plan }: { site: Site; plan?: Plan }) {
	const [open, setOpen] = useState(false), ship = useShip();
	const build = buildOf(site, site), address = addressOf(site.identity?.system_address);
	const load = build.remaining === undefined ? undefined : trips(build.remaining, ship?.room);
	return <li className={styles.site}>
		<div className={styles.siteHead}>
			<div><strong><Link to="/station/$id" params={{ id: site.market_id }}>{siteName(site)}</Link></strong><small>{site.identity?.system_name ?? "System unknown"}</small></div>
			<Meter label="Built" value={build.progress} max={1} text={build.text} tone={build.stage === "delivered" ? "ok" : "accent"} />
			<p>{build.stage === "failed" ? <Badge tone="danger" icon="warning">Failed</Badge> : build.remaining === undefined ? "Nobody knows what is left." : build.remaining === 0 ? "Everything is delivered."
				: <><b>{tons(build.remaining)}</b> left{load !== undefined && ship && <>, about <b>{plural(load, "trip")}</b> with your {ship.name}</>}.</>}
				{build.at !== undefined && <small>You were there <Ago time={new Date(build.at)} />.{build.outdated && " You delivered more after that."}</small>}</p>
		</div>
		<div className={styles.tools}>
			{build.stage !== "failed" && build.remaining !== 0 && <Button icon="shopping-cart" aria-expanded={open} onClick={() => setOpen(!open)}>{open ? "Hide what is left" : "What is left, and where to buy it"}</Button>}
			{plan ? <ButtonLink look="quiet" {...toColonies({ plan: plan.id })}>Open its plan</ButtonLink> : address && <ButtonLink look="quiet" {...toColonies({ system: address })}>Plan this system</ButtonLink>}
		</div>
		{open && <Left site={site} />}
	</li>;
}

export function SitesPanel({ plans }: { plans: readonly Plan[] }) {
	const sites = useSites(true);
	const [open, done] = useMemo(() => {
		const all = [...sites.data ?? []];
		return [all.filter(site => !site.construction_complete), all.filter(site => site.construction_complete)];
	}, [sites.data]);
	return <Panel title="Your construction sites" note="From your journal, as they were when you last docked there.">
		{Boolean(sites.error) && <ErrorNotice retry={() => void sites.refetch()}>Your construction sites could not be {sites.data ? "refreshed" : "loaded"}. {explain(sites.error)}</ErrorNotice>}
		{open.length ? <ul className={styles.sites}>{open.map(site => <SiteRow key={site.market_id} site={site} plan={plans.find(({ system }) => isIn(site, system))} />)}</ul>
			: sites.isPending ? <Loading label="Loading your construction sites" lines={4} /> : !sites.error && <Empty title="Nothing under construction" icon="hard-hat">Dock at a construction site with your collector running, and what it still needs appears here.</Empty>}
		{done.length > 0 && <details className={styles.more}><summary>{plural(done.length, "finished site")}</summary><ul>{done.map(site => <li key={site.market_id}><Link to="/station/$id" params={{ id: site.market_id }}>{siteName(site)}</Link>{site.identity?.system_name && `, ${site.identity.system_name}`}</li>)}</ul></details>}
	</Panel>;
}

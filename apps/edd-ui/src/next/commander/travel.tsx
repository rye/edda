import type { ReactNode } from "react";
import type { CommanderReads } from "../commander-api";
import { Ago, Empty, Hero, Icon, Loading, Panel, Stat, StatStrip, SystemName, Tabs, useTab, type IconName } from "../ui";
import { milliseconds } from "../ui/time";
import styles from "./commander.module.css";
import { ExpeditionCard } from "./expedition-card";
import { LiveJournal } from "./journal";
import { Dated, PlaceLink, SystemLink, SystemLinks, Trust, usable } from "./parts";
import { useRead } from "./reads";
import { Routes } from "./routes";
import { count, credits, place, shipTitle, short } from "./words";

const views = [{ id: "recent", label: "Recent" }, { id: "routes", label: "Routes" }, { id: "live", label: "Live journal" }] as const;

export function Travel() {
	const view = useTab(views, "view");
	const profile = useRead("profile"), context = useRead("context");
	const totals = profile.data?.totals, location = context.data?.confirmed_location;
	return <>
		<Hero size="small" seed="travel" title="Travel" lede={location?.system_name ? <>You are in <SystemName name={location.system_name} address={usable(location.system_address)} /></> : "Where you have been."}
			strip={profile.data && <StatStrip>
				<Stat label="Systems visited" value={count(totals?.exploration.systems_visited)} /><Stat label="Distance jumped" value={short(totals?.exploration.hyperspace_distance_ly)} unit="ly" />
				<Stat label="Farthest from the start" value={short(totals?.exploration.greatest_distance_from_start_ly)} unit="ly" /><Stat label="Time played" value={totals?.time.played_seconds == null ? null : count(Number(totals.time.played_seconds) / 3600)} unit="hours" />
			</StatStrip>} tabs={<Tabs tabs={views} label="Travel" name="view" />} />
		{view === "live" ? <LiveJournal /> : view === "routes" ? <Routes /> : <Recent profile={profile} context={context} />}
	</>;
}

interface Moment { at: number; icon: IconName; title: ReactNode; detail?: ReactNode }

/** What the reads say happened, the latest first. No read has every jump, so this is not a route. */
export function moments(of: { context?: CommanderReads["context"]; survey?: CommanderReads["survey"]; ended?: CommanderReads["endedMissions"]; powerplay?: CommanderReads["powerplay"]; goals?: CommanderReads["communityGoals"]; ships?: CommanderReads["ships"]; wealth?: CommanderReads["wealth"] }) {
	const list: Moment[] = [];
	const add = (time: string | null | undefined, icon: IconName, title: ReactNode, detail?: ReactNode) => { const at = milliseconds(time); if (at !== undefined) list.push({ at, icon, title, detail }); };
	const system = of.survey?.current_system;
	if (system) add(system.arrived.observed_at, "route", <>Arrived in {system.name ? <SystemLink name={system.name} address={system.system_address} /> : "a system without a name"}</>);
	for (const mission of of.ended?.page.rows ?? []) if (mission.outcome !== "not_listed") add(mission.ended.observed_at, mission.outcome === "completed" ? "check" : "x", mission.title ?? "A mission",
		mission.outcome === "completed" ? mission.reward_paid === null ? "Mission done" : `Mission done, ${credits(mission.reward_paid)}` : `Mission ${mission.outcome}`);
	for (const gain of of.powerplay?.gains ?? []) add(gain.source.observed_at, "flag", gain.merits_gained === null ? `Merits for ${gain.power}` : `${count(gain.merits_gained)} merits for ${gain.power}`, gain.system?.name && <>In <SystemLink name={gain.system.name} address={gain.system.system_address} /></>);
	for (const goal of of.goals?.ended ?? []) if (goal.reward !== null) add(goal.ended?.observed_at, "users", goal.title ?? "A community goal", `Reward of ${credits(goal.reward)}`);
	for (const ship of of.ships?.page.rows ?? []) if (ship.place.kind === "in_transit") add(ship.place.source.observed_at, "rocket", `Sent for ${shipTitle(ship)}`, place(ship.place) && <>To <PlaceLink at={ship.place} /></>);
	for (const start of of.wealth?.page.rows.slice(0, 2) ?? []) add(start.credits_source?.observed_at, "play", "Started the game", start.credits !== null && `With ${credits(start.credits)}`);
	return list.sort((a, b) => b.at - a.at);
}

function Recent({ profile, context }: { profile: ReturnType<typeof useRead<"profile">>; context: ReturnType<typeof useRead<"context">> }) {
	const survey = useRead("survey"), ended = useRead("endedMissions"), powerplay = useRead("powerplay"), goals = useRead("communityGoals"), ships = useRead("ships"), wealth = useRead("wealth");
	const list = moments({ context: context.data, survey: survey.data, ended: ended.data, powerplay: powerplay.data, goals: goals.data, ships: ships.data, wealth: wealth.data });
	const asked = [context, survey, ended, powerplay, goals, ships, wealth], loading = asked.some(({ data, error }) => !data && !error), failed = asked.some(({ data, error }) => !data && error);
	const address = usable(context.data?.confirmed_location?.system_address);
	return <>
		<Trust of={{ "your lifetime totals": profile, "your location": context, "your last arrival": survey, "your past missions": ended, "your power": powerplay, "your community goals": goals, "your ships": ships, "your game starts": wealth }} />
		<Dated of={profile.data?.totals_source} says="The totals above are from your last game start," />
		<ExpeditionCard />
		<Panel title="Recent" actions={address && <span className={styles.tags}><SystemLinks address={address} /></span>}>
			{list.length ? <><ol className={styles.timeline}>{list.slice(0, 15).map(({ at, icon, title, detail }, index) => <li key={`${at} ${index}`}><Icon name={icon} /><div><strong>{title}</strong>{detail && <span>{detail}</span>}</div><Ago time={new Date(at)} /></li>)}</ol>
				{failed && <p className={styles.quiet}>This is not all of it, because a part could not be loaded.</p>}</>
				: loading ? <Loading lines={8} /> : failed ? <p className={styles.quiet}>Not available right now.</p> : <Empty title="Nothing yet" icon="route">Play, and what you do shows up here.</Empty>}
		</Panel>
	</>;
}

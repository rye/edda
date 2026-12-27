import { useMemo, type ReactNode } from "react";
import { shipValue, type CommanderReads, type ShipRow } from "../commander-api";
import { gradeCaps, materials, type Material } from "../names/materials";
import { shipName } from "../names/ships";
import { pictureOf } from "../orrery/looks";
import type { SystemBody } from "../orrery/system";
import { OpportunitiesNearby } from "../stances/nearby";
import { useSystemRecord } from "../system-directory";
import {
	Ago, ButtonLink, Empty, Facts, Hero, Icon, Loading, Meter, Panel, Rank, Ring, ShipArt, Stat, StatStrip, SystemName, starClass, useNow, type IconName,
} from "../ui";
import { LineChart, type Series } from "../ui/chart";
import { SystemArt } from "../ui/system-art";
import { milliseconds } from "../ui/time";
import styles from "./commander.module.css";
import { Dated, Loaded, maybeChanged, serviceSearch, StationLink, SystemLinks, Trust, usable } from "./parts";
import { closest, highest } from "./ranks";
import { useRead } from "./reads";
import { amount, count, credits, destination, exactCredits, missionsNow, newest, percent, plural, shipTitle, short, span } from "./words";

const hour = 3600_000;
const section = (tab: string, more: Record<string, string> = {}) => ({ tab, ...more }) as never;

/** The star and the planets of a system, from what everyone reported about it. Without a record it is only a star. */
export function useSystemArt(address?: string | null, name?: string | null) {
	const bodies = useSystemRecord(address ?? undefined).data?.bodies;
	return useMemo(() => {
		if (!name) return undefined;
		const star = bodies?.find(({ kind }) => kind === "star");
		// "Osk Tarrin 4 a" is a moon, and there is no room for those.
		const planets = bodies?.filter(body => body.kind === "planet" && !/ [a-z]$/.test(body.name ?? "")) ?? [];
		return <SystemArt name={name} star={starClass(star?.class)} planets={planets.map(body => ({ kind: body.class, picture: pictureOf(body as SystemBody, address ?? undefined) }))} />;
	}, [bodies, name, address]);
}

interface Task { key: string; icon: IconName; title: ReactNode; detail: ReactNode; link: ReactNode }

/** What is worth doing next, the most urgent first. */
export function nextTasks(of: {
	missions?: CommanderReads["openMissions"]; unsold?: CommanderReads["unsold"]; targets?: CommanderReads["opportunities"]; goals?: CommanderReads["communityGoals"];
	survey?: CommanderReads["survey"]; inventory?: CommanderReads["inventory"]; address?: string | null;
}, now: number): Task[] {
	const tasks: Task[] = [];
	const search = (service: string, label: string) => of.address
		? <ButtonLink to="/search" search={serviceSearch(service, of.address)}>{label}</ButtonLink> : <ButtonLink to="/search" search={{ mode: "stations", services: service } as never}>{label}</ButtonLink>;
	const soon = of.missions?.page.rows.flatMap(mission => {
		const end = milliseconds(mission.expires_at);
		return end !== undefined && end > now && end < now + 24 * hour ? [{ mission, end }] : [];
	}).sort((a, b) => a.end - b.end) ?? [];
	if (soon.length) tasks.push({
		key: "mission", icon: "clock", title: soon[0].mission.title ?? "A mission ends soon",
		detail: <>Ends <Ago time={new Date(soon[0].end)} />{destination(soon[0].mission.destination) && <> · {destination(soon[0].mission.destination)}</>}{soon.length > 1 && ` · ${soon.length - 1} more within a day`}</>,
		link: <ButtonLink to="/commander" search={section("missions")}>See missions</ButtonLink>,
	});
	for (const [kind, title, service] of [["exploration", "Sell your exploration data", "Universal Cartographics"], ["exobiology", "Sell your samples", "Vista Genomics"]] as const) {
		const held = of.unsold?.unsold[kind], since = milliseconds(held?.oldest?.observed_at);
		const value = Number(held?.estimated_credits ?? 0);
		if (!held || value < 1e6 && !(since !== undefined && since < now - 7 * 24 * hour)) continue;
		tasks.push({
			key: kind, icon: kind === "exploration" ? "telescope" : "dna", title,
			detail: <>{value ? `About ${credits(value)}` : "Of unknown value"}{since !== undefined && since < now && `, held for ${span((now - since) / 1000)}`}. You lose {kind === "exploration" ? "it if your ship is destroyed" : "them if you die"}.</>,
			link: search(service, "Find a buyer"),
		});
	}
	const target = of.targets?.opportunities.filter(({ was_mapped }) => was_mapped !== true).sort((a, b) => Number(b.biological_signals) - Number(a.biological_signals))[0];
	if (target) tasks.push({
		key: "target", icon: "leaf", title: `Look for life on ${target.body_name}`, detail: `${plural(target.biological_signals, "biological signal")} in this system`,
		link: <ButtonLink to="/commander" search={section("exploration")}>See the body</ButtonLink>,
	});
	const goal = of.goals?.joined.flatMap(goal => {
		const end = milliseconds(goal.expiry);
		return end !== undefined && end > now && end < now + 72 * hour && !goal.is_complete ? [{ goal, end }] : [];
	}).sort((a, b) => a.end - b.end)[0];
	if (goal) tasks.push({
		key: "goal", icon: "users", title: goal.goal.title ?? "A community goal", detail: <>Community goal, ends <Ago time={new Date(goal.end)} /></>,
		link: <ButtonLink to="/commander" search={section("missions")}>See the goal</ButtonLink>,
	});
	const full = of.inventory ? fullMaterials(of.inventory) : [];
	if (full.length) tasks.push({
		key: "materials", icon: "gem", title: full.length === 1 ? `${full[0].name} is full` : `${full.length} materials are full`, detail: "More of them would be lost. A material trader takes them for others.",
		link: search("Material Trader", "Find a trader"),
	});
	const survey = of.survey?.current_system?.survey;
	if (Number(survey?.bodies_not_found) > 0) tasks.push({
		key: "survey", icon: "orbit", title: `${plural(survey!.bodies_not_found!, "body", "bodies")} left to find here`, detail: `You found ${count(survey!.bodies_found)} of ${count(survey!.body_count)} in this system.`,
		link: <ButtonLink to="/commander" search={section("exploration")}>See the survey</ButtonLink>,
	});
	return tasks;
}
const fullMaterials = (inventory: CommanderReads["inventory"]): Material[] => materials.filter(({ grade, category, symbol }) =>
	grade !== null && Number(inventory.materials[category]?.[symbol] ?? 0) >= gradeCaps[grade]);

/**
 * "Flying Fixture Runner, a Python, in Osk Tarrin." with only the parts that are known. A taxi or somebody else's ship
 * takes the commander away from their own, and then the ship and its station say nothing about where the commander is.
 */
function Whereabouts({ ship: own, system, address }: { ship?: ShipRow; system?: string | null; address?: string | null }) {
	const ship = own && (!system || own.place.star_system === system) ? own : undefined, station = system && ship?.place.station_name;
	const type = ship && shipName(ship.ship_type, ship.ship_type_name);
	if (!ship && !system) return <>Your ship and where it is show up here.</>;
	return <>{ship && <>{system ? "Flying" : "Your ship is"} {ship.name ? <><b>{ship.name}</b>, {/^[aeio]/i.test(type!) ? "an" : "a"} {type}{system && ","}</> : <b>{type}</b>} </>}
		{system && <>{ship ? "in " : "In "}<SystemName name={system} address={address} />{station && <> at <b><StationLink name={station} id={ship.place.market_id} /></b></>}</>}</>;
}

export function Overview() {
	const now = useNow();
	const profile = useRead("profile"), ranks = useRead("ranks"), ships = useRead("ships"), context = useRead("context"), survey = useRead("survey"), unsold = useRead("unsold");
	const missions = useRead("openMissions"), goals = useRead("communityGoals"), targets = useRead("opportunities"), inventory = useRead("inventory"), wealth = useRead("wealth");
	const reads = {
		"your profile": profile, "your ranks": ranks, "your ships": ships, "your location": context, "the system survey": survey, "your unsold data": unsold,
		"your missions": missions, "your community goals": goals, "bodies worth a visit": targets, "your materials": inventory, "your balance": wealth,
	};
	const location = context.data?.confirmed_location;
	const surveyed = survey.data?.current_system;
	const system = location?.system_name ?? surveyed?.name;
	// The survey may still be about the system before, so its address only counts for the same name.
	const address = usable(location?.system_address ?? (surveyed?.name === system ? surveyed?.system_address : null));
	const ship = ships.data?.page.rows.find(({ active }) => active);
	const best = highest(ranks.data?.ranks);
	const art = useSystemArt(address, system);
	const last = newest(Object.values(reads).map(({ data }) => data), now);
	const start = wealth.data?.page.rows.find(({ credits }) => credits !== null);
	const money = start ?? profile.data;
	const doing = missions.data && missionsNow(missions.data.page.rows, now), open = doing?.active.length;
	const unknownMissions = missions.data && !Number(missions.data.missions.open) && !missions.data.missions.last_listed && missions.data.coverage.missions_may_be_outdated;
	const sold = unsold.data?.unsold;
	const nothingHeld = sold && !Number(sold.exploration.systems) && !Number(sold.exobiology.organisms);
	const heldSince = milliseconds(sold?.oldest?.observed_at);
	const tasks = nextTasks({ missions: missions.data, unsold: unsold.data, targets: targets.data, goals: goals.data, survey: survey.data, inventory: inventory.data, address }, now);
	const asked = [missions, unsold, targets, goals, survey, inventory];
	const all = Object.values(reads);
	// Without any answer the message about it is enough, and a journal without entries has nothing to show.
	const down = all.every(({ data, error }) => !data && error), blank = last === undefined && all.every(({ data }) => data);
	return <>
		<Hero seed={system ?? "commander"} art={art} title={profile.data?.name ?? "Commander"}
			eyebrow={best && <span className={styles.best}><Rank career={best.career} rank={best.rank} label={best.name} size="3.25rem" /><span>{best.name}<small>{best.label}</small></span></span>}
			lede={ships.data || context.data ? <Whereabouts ship={ship} system={system} address={address} /> : undefined}
			actions={address && <SystemLinks address={address} primary />}
			strip={!blank && (profile.data || wealth.data || unsold.data || missions.data) && <StatStrip>
				<Stat label="Credits" value={money?.credits == null ? null : <span title={exactCredits(money.credits)!}>{short(money.credits)}</span>} unit="Cr"
					note={money?.credits != null && <>when the game started <Ago time={money.credits_source?.observed_at} unknown="at an unknown time" /></>} />
				<Stat label="Unsold data" value={!sold || last === undefined ? null : nothingHeld ? "None" : sold.estimated_credits === null ? null : <span title={exactCredits(sold.estimated_credits)!}>{short(sold.estimated_credits)}</span>}
					unit={sold?.estimated_credits != null && !nothingHeld ? "Cr" : undefined} note={!nothingHeld && heldSince !== undefined && heldSince < now && `estimated, held for ${span((now - heldSince) / 1000)}`} />
				<Stat label="Active missions" value={open === undefined || unknownMissions ? null : count(open)} note={Boolean(open) && doing!.reward !== null && `${credits(doing!.reward)} to earn`} />
				<Stat label="Last journal entry" value={last === undefined ? null : <Ago time={new Date(last)} />} />
			</StatStrip>} />
		<Trust of={reads} dated />
		{blank && <Empty title="No journal yet" icon="scroll-text">Start the game with the collector running. Your ships, ranks and places show up here on their own.</Empty>}
		{!down && !blank && <div className={styles.split}><div className={styles.stack}>
			<Panel title="Next up">
				{tasks.length ? <ul className={styles.tasks}>{tasks.slice(0, 3).map(task => <li key={task.key}><Icon name={task.icon} size="1.6rem" /><div><strong>{task.title}</strong><span>{task.detail}</span></div>{task.link}</li>)}</ul>
					: asked.every(({ data }) => data) ? <Empty title="Nothing is waiting for you" icon="check">Missions, unsold data and other things to do show up here.</Empty>
						: asked.some(({ data, error }) => !data && !error) ? <Loading /> : <p className={styles.quiet}>Not available right now.</p>}
			</Panel>
			{/* What it reads can wait for the top of the page. */}
			{(context.data || context.error) && <OpportunitiesNearby />}
			<Panel title="Balance" note="What the game said each time it started."><Loaded read={wealth} lines={8}>{data => <Balance wealth={data} />}</Loaded></Panel>
			{ranks.data && closest(ranks.data.ranks).length > 0 && <Panel title="Closest promotions" note={<Dated of={ranks.data.ranks} />} actions={<ButtonLink look="quiet" to="/commander" search={section("ranks")}>All ranks</ButtonLink>}>
			<div className={styles.promotions}>{closest(ranks.data.ranks).slice(0, 3).map(({ career, rank, name, label, progress }) => <div key={career}>
				<Rank career={career} rank={rank} label={name} size="3.75rem" /><Meter label={`${label} · ${name}`} value={progress} text={progress === 100 ? "Ready" : undefined} />
			</div>)}</div>
		</Panel>}
		</div><div className={styles.stack}>
			<Panel title="Your ship" note={ship && <Dated of={ship} />} className={styles.ship}>
				<Loaded read={ships}>{() => ship ? <>
					<ShipArt type={ship.ship_type} />
					<div className={styles.named}><strong>{shipTitle(ship)}</strong>{ship.name && <span>{shipName(ship.ship_type, ship.ship_type_name)}</span>}</div>
					<Facts min="9rem" facts={[["Jump range", maybeChanged(amount(ship.loadout?.max_jump_range_ly, "ly"), ship.loadout)], ["Cargo space", amount(ship.loadout?.cargo_capacity, "t")], ["Hull", percent(ship.loadout?.hull_health)], ["Value", maybeChanged(credits(shipValue(ship)?.value), ship.loadout, shipValue(ship)?.source)]]} />
					<ButtonLink to="/commander" search={section("ships", { ship: ship.ship_id })}>See its modules</ButtonLink>
				</> : <Empty title="No ship yet" icon="rocket">It appears when you board one.</Empty>}</Loaded>
			</Panel>
			<Panel title={survey.data?.current_system?.name ?? "This system"} note={survey.data?.current_system && <>You arrived <Ago time={survey.data.current_system.arrived.observed_at} />.</>}>
				<Loaded read={survey}>{({ current_system }) => <Survey system={current_system} />}</Loaded>
			</Panel>
		</div></div>}
	</>;
}

function Balance({ wealth }: { wealth: CommanderReads["wealth"] }) {
	const series = useMemo(() => {
		const points = (pick: (row: CommanderReads["wealth"]["page"]["rows"][number]) => readonly [unknown, string | null | undefined]) => wealth.page.rows.flatMap(row => {
			const [value, time] = pick(row), at = milliseconds(time);
			return value == null || at === undefined ? [] : [[at, Number(value)] as const];
		}).sort(([a], [b]) => a - b);
		const all: Series[] = [
			{ id: "wealth", label: "Everything you own", color: 1, points: points(row => [row.current_wealth, row.wealth_source?.observed_at]) },
			{ id: "credits", label: "Credits", color: 4, points: points(row => [row.credits, row.credits_source?.observed_at]) },
		];
		return all.filter(({ points }) => points.length > 1);
	}, [wealth]);
	return series.length ? <LineChart label="Your balance" series={series} format={value => `${short(value)} Cr`} height={260} steps />
		: <Empty title="No history yet" icon="coins">It begins with your second game start.</Empty>;
}

export function Survey({ system, link = true }: { system: CommanderReads["survey"]["current_system"]; link?: boolean }) {
	const survey = system?.survey;
	if (!system) return <Empty title="No system yet" icon="orbit">It appears when you arrive somewhere.</Empty>;
	if (!survey) return <Empty title="Not scanned yet" icon="orbit">Use the discovery scanner to see what is here.</Empty>;
	return <div className={styles.survey}>
		<Ring label="Bodies found" value={survey.body_count === null ? null : Number(survey.bodies_found)} max={Number(survey.body_count)} text={`${survey.bodies_found} of ${survey.body_count}`} size="8rem"
			tone={survey.complete ? "ok" : "accent"}><strong>{count(survey.bodies_found)}</strong><small>of {count(survey.body_count) ?? "?"} bodies</small></Ring>
		<Facts min="6.5rem" facts={[["Left to find", survey.complete ? "Nothing" : count(survey.bodies_not_found)],
			["Planets mapped", `${count(survey.planets_mapped)} of ${count(survey.planets)}`], ["Stars", count(survey.stars)], ["Other signals", count(survey.non_body_count)]]} />
		{link && <ButtonLink to="/commander" search={section("exploration")}>Explore this system</ButtonLink>}
	</div>;
}

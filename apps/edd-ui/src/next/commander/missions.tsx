import type { ReactNode } from "react";
import type { CommanderReads, CommunityGoal, EndedMission, Mission, OpenMission } from "../commander-api";
import { readableSymbol } from "../names/readable";
import { Ago, Badge, CopyButton, Empty, Facts, Grid, Hero, Icon, Meter, Panel, Stat, StatStrip, Table, Tabs, useNow, useTab, type Column, type Fact, type IconName, type Tone } from "../ui";
import { milliseconds } from "../ui/time";
import styles from "./commander.module.css";
import { Loaded, Trust } from "./parts";
import { useRead } from "./reads";
import { count, credits, destination, missionKind, plural, short } from "./words";

const views = [{ id: "active", label: "Active" }, { id: "goals", label: "Community goals" }, { id: "history", label: "History" }] as const;
const day = 86_400_000;

export function Missions() {
	const view = useTab(views, "view"), now = useNow();
	const open = useRead("openMissions"), goals = useRead("communityGoals"), ended = useRead("endedMissions", "", view === "history");
	const missions = open.data?.missions;
	const active = open.data?.page.rows.filter(({ expired }) => expired !== true) ?? [];
	const next = Math.min(...active.flatMap(({ expires_at }) => { const at = milliseconds(expires_at); return at !== undefined && at > now ? [at] : []; }));
	const known = missions && (Number(missions.open) > 0 || missions.last_listed);
	const reward = missions?.offered_reward;
	return <>
		<Hero size="small" seed="missions" title="Missions" lede={known ? active.length ? `${plural(active.length, "job")} to do.` : "Nothing on your list." : undefined}
			strip={missions && <StatStrip>
				<Stat label="Active" value={known ? count(active.length) : null} />
				<Stat label="To earn" value={!known || active.length > 0 && reward?.credits == null ? null : active.length ? short(reward!.credits) : 0} unit="Cr"
					note={active.length > 0 && Number(reward?.missions_without_stated_reward) > 0 && `without ${plural(reward!.missions_without_stated_reward, "mission")} of unknown reward`} />
				<Stat label="Next deadline" value={Number.isFinite(next) ? <Ago time={new Date(next)} /> : active.length || !known ? null : "None"} />
			</StatStrip>} tabs={<Tabs tabs={views} label="Missions" name="view" />} />
		{view === "active" ? <>
			<Trust of={{ "your missions": open }} />
			<Loaded read={open} lines={8}>{({ page: { rows } }) => rows.length ? <>
				{active.length ? <Grid min="23rem">{active.map(mission => <MissionCard key={mission.mission_id} mission={mission} now={now} />)}</Grid> : null}
				{rows.length > active.length && <Panel title="Past their deadline" note="They stay on this list until the game takes them off."><ul className={styles.log}>
					{rows.filter(({ expired }) => expired === true).map(mission => <li key={mission.mission_id}><strong>{titleOf(mission)}</strong><span>{mission.faction}</span><Ago time={mission.expires_at} /></li>)}</ul></Panel>}
			</> : <Empty title={known ? "No missions" : "No missions yet"} icon="scroll-text">{known ? "Take one at a mission board, and it shows up here." : "The game lists them when it starts."}</Empty>}</Loaded>
		</> : view === "goals" ? <>
			<Trust of={{ "your community goals": goals }} />
			<Loaded read={goals} lines={8}>{data => <Goals data={data} />}</Loaded>
		</> : <>
			<Trust of={{ "your past missions": ended }} />
			<Loaded read={ended} lines={8}>{({ page: { rows } }) => <Table label="Past missions" columns={endedColumns} rows={rows} rowKey={row => row.mission_id} limit={50}
				empty={<Empty title="No past missions yet" icon="scroll-text">Those that you finish show up here.</Empty>} />}</Loaded>
		</>}
	</>;
}

const titleOf = ({ title, kind }: Mission) => title ?? missionKind(kind) ?? "A mission without a name";
const icons: readonly [RegExp, IconName][] = [[/passenger|sightseeing|tour|longdistance/i, "users"], [/deliver|collect|courier|mining|salvage/i, "package"], [/massacre|assassinate|pirate|conflict|disable|hack/i, "crosshair"], [/scan|survey|recon/i, "telescope"], [/rescue/i, "activity"]];
const iconOf = ({ kind }: Mission): IconName => icons.find(([pattern]) => pattern.test(kind ?? ""))?.[1] ?? "flag";

function MissionCard({ mission, now }: { mission: OpenMission; now: number }) {
	const { cargo, cargo_progress: progress, target, passengers, redirected } = mission;
	const end = milliseconds(mission.expires_at), where = destination(mission.destination), system = mission.destination?.star_systems[0];
	const goods = progress ?? cargo;
	const facts: Fact[] = [["Reward", mission.reward === null && mission.donation !== null ? `You give ${credits(mission.donation)}` : credits(mission.reward)], ["Ends", mission.expires_at === null ? null : <Ago time={mission.expires_at} />]];
	if (target?.kill_count != null) facts.push(["Targets", `${count(target.kill_count)}${target.type ? ` ${readableSymbol(target.type).toLowerCase()}` : ""}`]);
	else if (target?.name) facts.push(["Target", target.name]);
	if (passengers?.count != null) facts.push(["Passengers", `${count(passengers.count)}${passengers.vips ? " VIPs" : ""}`]);
	if (cargo && !progress) facts.push(["Cargo", [count(cargo.count) && `${count(cargo.count)} t`, cargo.commodity_name ?? readableSymbol(cargo.commodity)].filter(Boolean).join(" of ")]);
	return <Panel className={styles.mission}>
		<header><Icon name={iconOf(mission)} size="1.7rem" /><div><h2>{titleOf(mission)}</h2><span>{[mission.title && missionKind(mission.kind), mission.faction].filter(Boolean).join(" · ")}</span></div></header>
		<div className={styles.tags}>
			{end !== undefined && end > now && end < now + day && <Badge tone="warn" icon="clock">Ends soon</Badge>}{mission.wing && <Badge tone="info">Wing</Badge>}{redirected && <Badge tone="accent">New destination</Badge>}{passengers?.wanted && <Badge tone="danger">Wanted passengers</Badge>}
		</div>
		{where && <p className={styles.where}><Icon name="map-pin" /><span>{where}</span>{system && <CopyButton text={system} />}</p>}
		{progress && goods && <Meter label={progress.commodity_name ?? cargo?.commodity_name ?? readableSymbol(progress.commodity ?? "Cargo")} value={Number(progress.items_delivered)} max={Number(progress.items_total)} text={`${count(progress.items_delivered)} of ${count(progress.items_total)} t delivered`} />}
		<Facts min="7rem" facts={facts} />
	</Panel>;
}

const outcomes: Readonly<Record<EndedMission["outcome"], readonly [string, Tone]>> = { completed: ["Done", "ok"], failed: ["Failed", "danger"], abandoned: ["Given up", "quiet"], expired: ["Too late", "warn"], not_listed: ["Ended, unknown how", "quiet"] };
const endedColumns: readonly Column<EndedMission>[] = [
	{ id: "title", label: "Mission", value: titleOf, wrap: true },
	{ id: "outcome", label: "Result", value: row => outcomes[row.outcome][0], cell: row => <Badge tone={outcomes[row.outcome][1]}>{outcomes[row.outcome][0]}</Badge> },
	{ id: "money", label: "Paid", end: true, descending: true, value: row => row.reward_paid === null ? row.fine === null ? null : -Number(row.fine) : Number(row.reward_paid),
		cell: row => row.reward_paid !== null ? credits(row.reward_paid) : row.fine !== null ? `${credits(row.fine)} fine` : row.outcome === "completed" ? null : "–" },
	{ id: "faction", label: "For", value: row => row.faction },
	{ id: "ended", label: "When", value: row => row.ended.observed_at, cell: row => <Ago time={row.ended.observed_at} />, descending: true },
];

const goalWords: Readonly<Record<CommunityGoal["status"], string>> = { joined: "Joined", discarded: "Left", rewarded: "Rewarded", not_listed: "Over" };
function Goals({ data }: { data: CommanderReads["communityGoals"] }) {
	if (!data.joined.length && !data.ended.length) return <Empty title="No community goals yet" icon="users">Sign up for one in the game, and your part in it shows up here.</Empty>;
	return <>
		{data.joined.map(goal => <Panel key={goal.cgid} title={goal.title ?? "A community goal"} note={[goal.market, goal.system].filter(Boolean).join(", ")}
			actions={goal.past_deadline ? <Badge>Over</Badge> : goal.is_complete ? <Badge tone="ok">Complete</Badge> : <Badge tone="accent" icon="clock">Ends <Ago time={goal.expiry} unknown="at an unknown time" /></Badge>}>
			<div className={styles.goal}>
				<Facts min="8rem" facts={[["You brought", count(goal.player_contribution)], ["Your place", place(goal)], ["Reward so far", goal.bonus === null && goal.tier_reached === null && goal.listed ? "None yet" : credits(goal.bonus)],
					["Reached", goal.tier_reached ?? (goal.listed ? "No tier yet" : null)], ["Everyone together", short(goal.current_total)], ["Pilots", count(goal.contributors)]]} />
				{goal.listed && <p className={styles.trust}>Numbers from <Ago time={goal.listed.observed_at} />. Others go on in the meantime.</p>}
			</div>
		</Panel>)}
		{data.ended.length > 0 && <Panel title="Earlier goals"><ul className={styles.log}>{data.ended.map(goal => <li key={goal.cgid}><strong>{goal.title ?? "A community goal"}</strong>
			<span>{goalWords[goal.status]}{goal.reward !== null && `, ${credits(goal.reward)}`}{goal.end_may_be_missed && goal.reward === null && ", a reward may be missing"}</span><Ago time={goal.ended?.observed_at ?? goal.expiry} /></li>)}</ul></Panel>}
	</>;
}
const place = (goal: CommunityGoal): ReactNode => goal.player_in_top_rank ? `Among the best ${count(goal.top_rank_size)}` : goal.percentile_band === null ? null : `Best ${count(goal.percentile_band)}%`;

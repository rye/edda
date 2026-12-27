import { useMemo, useState } from "react";
import type { CommanderReads, Engineer, FactionReputation, LifetimeTotals, Rank as RankRow, Standing } from "../commander-api";
import type { Numeric } from "../feeds";
import {
	Ago, Badge, careers, Empty, Facts, Field, Grid, Hero, Medal, Meter, Panel, Rank, Scale, Table, Tabs, useTab, type Career, type Column, type IconName, type MedalTier, type Tone,
} from "../ui";
import { StanceButtons, WithStance } from "../stances/button";
import { StancePanel } from "../stances/panel";
import styles from "./commander.module.css";
import { Dated, Loaded, Rest, SystemLink, Trust } from "./parts";
import { useList, useRead } from "./reads";
import { careerOf, careerShare, count, doubt, isLastRank, plural, sentence, short, span } from "./words";

export interface CareerRank { career: Career; label: string; rank: number; name: string; progress: number | null }
const known = (ranks: readonly RankRow[] = []) => ranks.flatMap(({ kind, rank, name, progress_percent }): CareerRank[] => {
	const career = careerOf[kind];
	return career && rank !== null ? [{ career, label: careers[career], rank: Number(rank), name: name ?? `Rank ${rank}`, progress: progress_percent === null ? null : Number(progress_percent) }] : [];
});
/** The rank that is furthest along its career, or undefined without one above the lowest. */
export const highest = (ranks?: readonly RankRow[]) => known(ranks).filter(({ rank }) => rank > 0)
	.sort((a, b) => careerShare(b.career, b.rank) - careerShare(a.career, a.rank) || (b.progress ?? 0) - (a.progress ?? 0))[0];
/** Ranks with a next one, the closest first. At 100% only the promotion itself is missing. */
export const closest = (ranks: readonly RankRow[]) => known(ranks).filter(({ career, rank, progress }) => progress !== null && progress > 0 && !isLastRank(career, rank)).sort((a, b) => b.progress! - a.progress!);

const as: Readonly<Record<Career, string>> = { combat: "in combat", trade: "as a trader", explorer: "as an explorer", mercenary: "as a mercenary", exobiologist: "as an exobiologist", cqc: "in CQC", empire: "in the Imperial Navy", federation: "in the Federal Navy" };

const views = [{ id: "ranks", label: "Ranks" }, { id: "reputation", label: "Reputation" }, { id: "engineers", label: "Engineers" }, { id: "milestones", label: "Milestones" }] as const;

export function Ranks() {
	const view = useTab(views, "view");
	const ranks = useRead("ranks");
	const best = highest(ranks.data?.ranks);
	return <>
		<Hero size="small" seed="ranks" title="Ranks & reputation" lede={best ? <>Your highest rank is <b>{best.name}</b>, {as[best.career]}.</> : "What you have earned, and who noticed."}
			tabs={<Tabs tabs={views} label="Ranks & reputation" name="view" />} />
		{view === "ranks" ? <Careers ranks={ranks} /> : view === "reputation" ? <Reputation ranks={ranks} /> : view === "engineers" ? <EngineerList /> : <Milestones />}
	</>;
}

const pilots: readonly string[] = ["Combat", "Trade", "Explore", "Soldier", "Exobiologist", "CQC"];
const navies: readonly string[] = ["Empire", "Federation"];

function Careers({ ranks }: { ranks: ReturnType<typeof useRead<"ranks">> }) {
	const powerplay = useRead("powerplay");
	const row = (kinds: readonly string[], rows: readonly RankRow[]) => <div className={styles.medals}>{kinds.map(kind => {
		const rank = rows.find(row => row.kind === kind), career = careerOf[kind];
		return <div key={kind} className={styles.career}>
			<Rank career={career} rank={rank?.rank == null ? null : Number(rank.rank)} label={rank?.name ?? "Unknown"} size="7rem" />
			<strong>{rank?.rank == null ? "Unknown" : rank.name ?? `Rank ${rank.rank}`}</strong><span>{careers[career]}</span>
			{rank?.rank != null && (isLastRank(career, Number(rank.rank)) ? <small>The highest there is</small> : rank.progress_percent === null ? <small>Progress is known at your next game start</small>
				: <Meter label="Next rank" value={Number(rank.progress_percent)} text={Number(rank.progress_percent) === 100 ? "Ready" : undefined} />)}
		</div>;
	})}</div>;
	const age = (kinds: readonly string[]) => <Dated of={ranks.data?.ranks.filter(({ kind }) => kinds.includes(kind))} />;
	return <>
		<Trust of={{ "your ranks": ranks, "your power": powerplay }} />
		<Panel title="Pilots Federation" note={age(pilots)}><Loaded read={ranks} lines={6}>{data => row(pilots, data.ranks)}</Loaded></Panel>
		<div className={styles.halves}>
			<Panel title="Navies" note={age(navies)}><Loaded read={ranks} lines={5}>{data => row(navies, data.ranks)}</Loaded></Panel>
			<Panel title="Powerplay" note={<Dated of={powerplay.data} />}><Loaded read={powerplay} lines={5}>{data => <Power data={data} />}</Loaded></Panel>
		</div>
	</>;
}

function Power({ data: { status, pledge, gains } }: { data: CommanderReads["powerplay"] }) {
	if (!pledge) return status === "not_pledged" ? <Empty title="You follow no power" icon="flag">Pledge to one, and your rank and merits show up here.</Empty>
		: <Empty title="Nobody knows your power yet" icon="flag">The game says it when it starts.</Empty>;
	return <div className={styles.power}>
		<div className={styles.named}><strong><WithStance kind="power" name={pledge.power} /></strong>{pledge.rank && <span>Rank {count(pledge.rank.value)}</span>}</div>
		<Facts min="7rem" facts={[["Merits", count(pledge.merits?.value)], ["Pledged for", pledge.time_pledged_seconds && span(pledge.time_pledged_seconds.value)]]} />
		{gains.length > 0 && <ul className={styles.log}>{gains.slice(0, 5).map(gain => <li key={gain.source.sequence}>
			<strong>{gain.merits_gained === null ? "Some merits" : `+${count(gain.merits_gained)} merits`}</strong><span>{gain.system?.name && <>in <SystemLink name={gain.system.name} address={gain.system.system_address} /></>}</span><Ago time={gain.source.observed_at} /></li>)}</ul>}
	</div>;
}

const tones: Readonly<Record<Standing, Tone>> = { hostile: "danger", unfriendly: "warn", neutral: "quiet", cordial: "accent", friendly: "ok", allied: "ok" };
const signed = (value: Numeric) => `${Number(value) > 0 ? "+" : ""}${Math.round(Number(value))}`;
const factionColumns: readonly Column<FactionReputation>[] = [
	{ id: "faction", label: "Faction", value: row => row.faction, cell: row => <WithStance kind="faction" name={row.faction} /> },
	{ id: "standing", label: "Standing", cell: row => <Badge tone={tones[row.standing]}>{sentence(row.standing)}</Badge>, value: row => Number(row.reputation), descending: true },
	{ id: "reputation", label: "Reputation", value: row => Number(row.reputation), cell: row => signed(row.reputation), end: true, descending: true },
	{ id: "system", label: "Seen in", value: row => row.star_system },
	{ id: "changed", label: "Last change", value: row => row.changed.observed_at, cell: row => <Ago time={row.changed.observed_at} />, descending: true },
];

function Reputation({ ranks }: { ranks: ReturnType<typeof useRead<"ranks">> }) {
	const list = useList("factions"), { read: factions, rows, total } = list;
	const [find, setFind] = useState("");
	const query = find.trim().toLowerCase();
	const found = rows.filter(row => `${row.faction} ${row.star_system}`.toLowerCase().includes(query));
	return <>
		<Trust of={{ "your reputation": ranks, "the minor factions": factions }} />
		<StancePanel factions={factions.data?.page.rows} />
		<Panel title="Superpowers" note={<Dated of={ranks.data?.statements.reputation} />}><Loaded read={ranks}>{({ reputation }) => reputation.length ? <Grid min="16rem">{reputation.map(({ superpower, reputation, standing }) =>
			<div key={superpower}><Scale label={superpower} value={Number(reputation)} tone={tones[standing] === "quiet" ? "accent" : tones[standing]} text={`${sentence(standing)} · ${signed(reputation)}`} /><StanceButtons kind="superpower" name={superpower} /></div>)}</Grid>
			: <Empty title="No reputation yet" icon="users">The game says it when it starts.</Empty>}</Loaded></Panel>
		<Panel title="Minor factions" note={<>Those in systems you have been to. The others are not known. <Dated of={rows} /></>}>
			<Loaded read={factions} lines={6}>{() => <>
				{rows.length > 8 && <div className={styles.find}><Field label="Find a faction" hint={query ? `${found.length} of ${plural(rows.length, "faction")}${list.complete ? "" : ` that are here, and there are ${count(total)}`}` : plural(total, "faction")}>
					<input type="search" value={find} onChange={event => { setFind(event.target.value); if (event.target.value.trim()) list.readAll(); }} /></Field></div>}
				<Table label="Minor factions" columns={factionColumns} rows={found} rowKey={row => row.faction} limit={25}
					empty={query && !list.complete ? <Empty title="Not found so far" icon="search">Not all of your factions are here yet.</Empty> : <Empty title={query ? "No faction has that in its name" : doubt(factions.data) ? "Your factions are not known" : "No factions yet"} icon="users">{!query && "They appear when you arrive in a system with people."}</Empty>} />
				<Rest list={list} what="faction" first="that changed last" />
			</>}</Loaded>
		</Panel>
	</>;
}

const steps = ["Unlocked", "Acquainted", "Invited", "Known", "Barred"];
const stepOf = ({ progress }: Engineer) => { const at = steps.indexOf(progress ?? ""); return at < 0 ? steps.length : at; };
const stepTones: readonly Tone[] = ["ok", "accent", "info", "quiet", "danger", "quiet"];

function EngineerList() {
	const read = useRead("engineers");
	return <>
		<Trust of={{ "your engineers": read }} />
		<Loaded read={read} lines={8}>{data => data.engineers.length ? <Grid min="15rem">
			{data.engineers.toSorted((a, b) => stepOf(a) - stepOf(b) || Number(b.grade ?? 0) - Number(a.grade ?? 0) || a.name.localeCompare(b.name)).map(engineer => {
				const grade = Number(engineer.grade ?? 0);
				return <Panel key={engineer.name} className={styles.engineer}>
					<header><h2>{engineer.name}</h2><Badge tone={stepTones[stepOf(engineer)]}>{engineer.progress ?? "Unknown"}</Badge></header>
					{grade > 0 && <div className={styles.grades} role="img" aria-label={`Grade ${grade} of 5`}>{[1, 2, 3, 4, 5].map(step => <i key={step} data-on={step <= grade || undefined}>{step}</i>)}</div>}
					{grade > 0 && grade < 5 && engineer.next_grade_percent !== null && <Meter label={`To grade ${grade + 1}`} value={Number(engineer.next_grade_percent)} />}
				</Panel>;
			})}
		</Grid> : <Empty title={doubt(data) ? "Your engineers are not known" : "No engineers yet"} icon="wrench">The game lists them when it starts. One that it never named does not show here.</Empty>}</Loaded>
	</>;
}

interface Milestone { icon: IconName; name: string; what: string; tiers: readonly [number, number, number, number]; of: (totals: LifetimeTotals) => Numeric | null }
/** Our own awards. Each compares one lifetime total with four marks. */
const milestones: readonly { title: string; list: readonly Milestone[] }[] = [
	{ title: "Exploration", list: [
		{ icon: "route", name: "Wayfarer", what: "systems visited", tiers: [100, 1000, 5000, 25_000], of: totals => totals.exploration.systems_visited },
		{ icon: "rocket", name: "Far from home", what: "ly jumped", tiers: [10_000, 75_000, 300_000, 1_500_000], of: totals => totals.exploration.hyperspace_distance_ly },
		{ icon: "globe", name: "Cartographer", what: "planets mapped", tiers: [25, 250, 1500, 7500], of: totals => totals.exploration.planets_scanned_to_level_3 },
		{ icon: "flag", name: "First boots", what: "first footfalls", tiers: [1, 15, 75, 400], of: totals => totals.exploration.first_footfalls },
		{ icon: "dna", name: "Field biologist", what: "samples analyzed", tiers: [10, 100, 600, 3000], of: totals => totals.exobiology.organic_data },
		{ icon: "leaf", name: "New to science", what: "first logged species", tiers: [1, 25, 150, 750], of: totals => totals.exobiology.first_logged },
	] },
	{ title: "Trade and industry", list: [
		{ icon: "package", name: "Heavy lifter", what: "t traded", tiers: [1000, 25_000, 150_000, 1_000_000], of: totals => totals.trade.resources_traded },
		{ icon: "coins", name: "Dealmaker", what: "Cr of market profit", tiers: [1e7, 2.5e8, 1.5e9, 1e10], of: totals => totals.trade.market_profits },
		{ icon: "gem", name: "Rock breaker", what: "t mined", tiers: [100, 1500, 8000, 40_000], of: totals => totals.mining.quantity_mined },
		{ icon: "wrench", name: "Tinkerer", what: "engineering rolls", tiers: [10, 150, 800, 4000], of: totals => totals.engineering.recipes_generated },
		{ icon: "users", name: "Tour guide", what: "passengers delivered", tiers: [25, 250, 1500, 8000], of: totals => totals.passengers.delivered },
		{ icon: "store", name: "Regular guest", what: "markets traded with", tiers: [10, 60, 200, 600], of: totals => totals.trade.markets_traded_with },
	] },
	{ title: "Combat and rescue", list: [
		{ icon: "crosshair", name: "Lawkeeper", what: "bounties claimed", tiers: [25, 250, 1500, 7500], of: totals => totals.combat.bounties_claimed },
		{ icon: "shield", name: "Front line", what: "combat bonds", tiers: [25, 250, 1500, 7500], of: totals => totals.combat.combat_bonds },
		{ icon: "trophy", name: "Zone winner", what: "conflict zones won", tiers: [5, 40, 200, 900], of: totals => totals.combat.conflict_zone_wins },
		{ icon: "activity", name: "Lifeline", what: "rescues", tiers: [5, 50, 300, 1500], of: totals => totals.rescue.count },
	] },
];
function award({ tiers }: Milestone, value: number) {
	const tier = tiers.filter(mark => value >= mark).length as MedalTier;
	const next: number | undefined = (tiers as readonly number[])[tier];
	return { tier, next, progress: next === undefined ? 1 : value / next };
}

function Milestones() {
	const read = useRead("profile");
	const totals = read.data?.totals;
	const earned = useMemo(() => totals && milestones.map(({ title, list }) => ({ title, list: list.map(one => {
		const value = one.of(totals);
		return { one, value: value === null ? null : Number(value) };
	}) })), [totals]);
	return <>
		<Trust of={{ "your lifetime totals": read }} from={read.data?.totals_source} />
		<Loaded read={read} lines={8}>{() => earned ? earned.map(({ title, list }) => <Panel key={title} title={title}>
			<div className={styles.medals}>{list.map(({ one, value }) => {
				const { tier, next, progress } = award(one, value ?? 0);
				return <Medal key={one.name} icon={one.icon} name={one.name} tier={value === null ? null : tier} progress={value === null ? null : progress}
					count={value === null ? `Unknown ${one.what}` : next === undefined ? `${short(value)} ${one.what}` : `${short(value)} of ${short(next)} ${one.what}`} />;
			})}</div>
		</Panel>) : <Empty title="No milestones yet" icon="trophy">The game states your lifetime totals when it starts.</Empty>}</Loaded>
	</>;
}

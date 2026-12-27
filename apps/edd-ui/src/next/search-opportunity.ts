// What the search for politics says about a system, and how to say it in words.
import { powerName } from "./places/names";
import { ly } from "./search-colony";
import { words } from "./words";

/** Each has to be a name of OpportunityKind in edd-galaxy-search/src/opportunity.rs; a test compares them. */
export const kinds = {
	hold_system: "Hold a system", raise_system: "Raise a system a level", acquire_system: "Acquire a system", undermine_system: "Undermine a system",
	conflict: "Wars and elections", control: "Control at stake", retreat: "Retreats", expansion: "Expansions",
} as const;
export type Kind = keyof typeof kinds;

export interface Party { type: "power" | "faction" | "superpower"; name: string | null }
interface Level {
	power: string | null; state: string; next_state: string; progress_percent: number;
	/** What is missing until the next level, or until it drops. */
	control_points: number;
	is_below: boolean; reinforcement: number | null; undermining: number | null;
}
interface Contender { power: string | null; progress_percent: number; control_points: number }
interface Acquisition {
	power: string | null; progress_percent: number; control_points: number; is_contested: boolean; contenders: readonly Contender[];
	supported_from: { address: string; name?: string | null; state: string; distance_ly: number } | null;
}
interface Fighter { faction: string | null; days_won: number | null; stake: string | null }
interface Conflict { conflict: string | null; status: string; work_for: Fighter | null; against: Fighter | null; is_about_control: boolean }
interface Standing { faction: string | null; influence_percent: number; change_in_a_week: number | null }
interface Control { controller: Standing; challenger: Standing; work_for: string | null; against: string | null }
interface Influence { faction: string | null; influence_percent: number | null; change_in_a_week: number | null; state: "active" | "pending" | null }

/** One thing to do in one system, as `/v1/dashboard/search/galaxy/opportunities` gives it. */
export type Opportunity = {
	/** Its place in the answer. A system can have several. */
	id: number;
	address: string;
	/** Missing with `details_missing`, like all other names. */
	name?: string | null;
	position_ly: readonly [x: number, y: number, z: number];
	distance_ly: number;
	population?: number | null;
	controlling_faction?: string | null;
	power?: string | null;
	power_state?: string | null;
	score: number;
	helps: readonly Party[];
	hinders: readonly Party[];
	certainty: "reported" | "likely" | "possible";
	actions: readonly string[];
	reported_at: string;
	/** From before the last weekly change of Powerplay, or more than a day ago for factions. */
	outdated: boolean;
	/** The search ran out of time before it read the names. */
	details_missing?: boolean;
} & (
	| { kind: "hold_system" | "raise_system" | "undermine_system"; why: Level }
	| { kind: "acquire_system"; why: Acquisition }
	| { kind: "conflict"; why: Conflict }
	| { kind: "control"; why: Control }
	| { kind: "retreat" | "expansion"; why: Influence }
);

const powerKinds: readonly Kind[] = ["hold_system", "raise_system", "acquire_system", "undermine_system"];
export const isAboutPower = ({ kind }: Pick<Opportunity, "kind">) => powerKinds.includes(kind);

const power = (name?: string | null) => name ? powerName(name) : "the power";
const faction = (name?: string | null) => name ?? "the faction";
export const partyName = ({ type, name }: Party) => !name ? "Unknown" : type === "faction" ? name : powerName(name);
const points = (amount: number) => `${amount.toLocaleString("en-US")} control ${amount === 1 ? "point" : "points"}`;
const percent = (share: number) => `${share.toLocaleString("en-US", { maximumFractionDigits: 1 })}%`;
const capital = (text: string) => text.charAt(0).toUpperCase() + text.slice(1);

/** What kind of thing it is, in a word or two. */
export function heading(found: Opportunity) {
	switch (found.kind) {
		case "conflict": return found.why.conflict ? words(found.why.conflict) : "Conflict";
		case "retreat": return "Retreat";
		case "expansion": return "Expansion";
		default: return kinds[found.kind];
	}
}

/** What to do there. */
export function task(found: Opportunity, /** To name the system, where the sentence is not under its name. */ place?: string) {
	const there = place ? ` in ${place}` : "", it = place ?? "it";
	switch (found.kind) {
		case "hold_system":
		case "raise_system": return `Reinforce ${it} for ${power(found.why.power)}.`;
		case "undermine_system": return `Undermine ${power(found.why.power)}${there || " here"}.`;
		case "acquire_system": return `Help ${power(found.why.power)} win ${it}.`;
		case "conflict": {
			const { conflict, work_for: ours, against: theirs } = found.why;
			const verb = conflict === "election" ? "Campaign" : "Fight";
			return `${verb}${ours ? ` for ${faction(ours.faction)}` : ""}${theirs ? ` against ${faction(theirs.faction)}` : ""}${there}.`;
		}
		case "control": return `Work for ${faction(found.why.work_for)} against ${faction(found.why.against)}${there}.`;
		case "retreat": return found.helps.length ? `Raise the influence of ${faction(found.why.faction)}${there} so that it can stay.` : `Work for the others${there} so that ${faction(found.why.faction)} has to leave.`;
		case "expansion": return found.helps.length ? `Raise the influence of ${faction(found.why.faction)}${there} so that it expands.` : `Work for the others${there} so that ${faction(found.why.faction)} can’t expand.`;
	}
}

const level = (state: string) => state === "unoccupied" ? "no longer belongs to the power" : `drops to ${words(state)}`;
const days = (won: number | null) => won === null ? "an unknown number of days" : won === 1 ? "1 day" : `${won} days`;
const trend = (change: number | null) => change === null ? "" : Math.abs(change) < .05 ? ", the same as a week ago" : `, ${Math.abs(change).toLocaleString("en-US", { maximumFractionDigits: 1 })} points ${change > 0 ? "more" : "less"} than a week ago`;

/** Why now, in sentences with the numbers that somebody reported. */
export function reasons(found: Opportunity): string[] {
	switch (found.kind) {
		case "hold_system":
		case "undermine_system": {
			const { state, next_state: next, control_points: left, is_below: isBelow, reinforcement, undermining } = found.why;
			return [
				isBelow ? `It is ${points(left)} below ${words(state)}. If that stays so until the week ends, it ${level(next)}.` : `It has ${points(left)} left before it ${level(next)}.${found.kind === "hold_system" ? " At the pace of this week it comes to that, or close to it, before the week ends." : ""}`,
				...undermining !== null && reinforcement !== null ? [`This week it was undermined by ${undermining.toLocaleString("en-US")} and reinforced by ${reinforcement.toLocaleString("en-US")}.`] : [],
			];
		}
		case "raise_system": return [
			`${capital(points(found.why.control_points))} more and it is ${words(found.why.next_state)}.`,
			...found.why.reinforcement ? [`This week it was reinforced by ${found.why.reinforcement.toLocaleString("en-US")}.`] : [],
		];
		case "acquire_system": {
			const { power: own, progress_percent: progress, control_points: left, contenders, supported_from: from, is_contested: isContested } = found.why;
			const rival = contenders.find(contender => contender.power !== own && contender.progress_percent > 0);
			return [
				progress > 0 ? `${power(own)} is ${percent(progress)} of the way.` : `${power(own)} has not started yet.`,
				rival ? `${power(rival.power)} ${rival.progress_percent > progress ? "leads with" : "has"} ${percent(rival.progress_percent)}.` : "Nobody else has started.",
				left > 0 ? `${capital(points(left))} more would win it.` : "It has enough to win it if nobody overtakes.",
				...isContested ? ["Two powers fight over it, so there are Powerplay conflict zones."] : [],
				from ? `In reach of ${from.name ?? "a system"}, ${words(from.state)}, ${ly(from.distance_ly)} away.` : "Nobody reported a system from which the power reaches it.",
			];
		}
		case "conflict": {
			const { status, work_for: ours, against: theirs, is_about_control: isAboutControl } = found.why;
			const won = [ours, theirs].filter(side => side !== null).filter(side => side.days_won !== null);
			const stakes = [ours, theirs].flatMap(side => side?.stake ? [side.stake] : []);
			return [
				status === "pending" ? "It is about to start." : won.length ? `${won.map(side => `${faction(side.faction)} has won ${days(side.days_won)}`).join(", ")}. The first to win 4 wins it.` : "It has started. The first to win 4 days wins.",
				...isAboutControl ? ["The faction that controls the system is in it."] : [],
				...stakes.length ? [`At stake: ${stakes.join(" and ")}.`] : [],
			];
		}
		case "control": {
			const { controller, challenger } = found.why;
			return [
				`${faction(controller.faction)} controls it with ${percent(controller.influence_percent)}${trend(controller.change_in_a_week)}.`,
				`${faction(challenger.faction)} has ${percent(challenger.influence_percent)}${trend(challenger.change_in_a_week)}.`,
				"Once both have the same, they fight or vote about the system.",
			];
		}
		case "retreat": {
			const { influence_percent: own, state, change_in_a_week: change } = found.why;
			return [
				...own === null ? [] : [`It has ${percent(own)}${trend(change)}.`],
				`Its retreat ${state === "active" ? "has started" : "is about to start"}. It leaves if it has less than 2.5% on the last day.`,
			];
		}
		case "expansion": {
			const { influence_percent: own, change_in_a_week: change } = found.why;
			return [...own === null ? [] : [`It has ${percent(own)}${trend(change)}.`], "From 75% on it expands to another system."];
		}
	}
}

/** What counts in general. Each has to be a code in edd-galaxy-search/src/opportunity/rules.rs; a test compares them. */
export const actionWords: Readonly<Record<string, string>> = {
	exploration_data: "Sell exploration data", bounties: "Collect bounties", power_commodities: "Deliver Powerplay commodities from a power contact", rare_goods: "Sell rare goods from far away",
	support_missions: "Do donation and aid missions", cheap_goods: "Sell many goods worth less than 500 Cr each", holoscreens: "Hack the holoscreens of stations", power_ships: "Destroy ships of the power",
	trade_from_support: "Sell goods with a large profit that you bought in a system from which the power reaches it", power_conflict_zones: "Win Powerplay conflict zones",
	conflict_zones: "Win conflict zones, which decide each day", combat_missions: "Do missions to destroy enemy ships", combat_bonds: "Hand in combat bonds, which break a tie",
	election_missions: "Do election missions without combat, which decide each day", trade: "Trade at a profit", missions: "Do missions",
};
/** Whom the actions count for, or against. */
export function side(found: Opportunity) {
	switch (found.kind) {
		case "undermine_system": return `against ${power(found.why.power)}`;
		case "hold_system":
		case "raise_system":
		case "acquire_system": return `for ${power(found.why.power)}`;
		case "conflict": return found.why.work_for ? `for ${faction(found.why.work_for.faction)}` : "for the other side";
		case "control": return `for ${faction(found.why.work_for)}`;
		default: return found.helps.length ? `for ${faction(found.why.faction)}` : "for the other factions";
	}
}
/** The other side in a conflict or a contest for control, if it is not one that the player opposes. */
export function rival(found: Opportunity) {
	const name = found.kind === "conflict" ? found.why.against?.faction : found.kind === "control" ? found.why.against : null;
	return name && !found.hinders.some(party => party.type === "faction" && party.name === name) ? name : undefined;
}
/** With whom it counts, because a faction only gains from what is done for it or at its own ports. */
const atFactions: Readonly<Record<string, readonly [one: string, others: string]>> = {
	exploration_data: ["at its ports", "at their ports"], bounties: ["and hand them in at its ports", "and hand them in at their ports"],
	trade: ["at its ports", "at their ports"], missions: ["for it", "for them"],
};
export function actionText(found: Opportunity, code: string) {
	if (isAboutPower(found) && code === "exploration_data") return "Sell exploration data from more than 20 ly away";
	if (found.kind === "acquire_system" && code === "power_commodities") return "Deliver Powerplay commodities from a system from which the power reaches it";
	const text = Object.hasOwn(actionWords, code) ? actionWords[code] : words(code);
	if (isAboutPower(found) || !Object.hasOwn(atFactions, code)) return text;
	const isForOthers = (found.kind === "retreat" || found.kind === "expansion") && !found.helps.length;
	return `${text} ${atFactions[code][isForOthers ? 1 : 0]}`;
}

/** When the actions count for nothing, though the search can't know whether it is so. */
export const caution = ({ kind, why }: Opportunity) => kind === "undermine_system" && why.state === "stronghold" ? "Cheap goods and donations don’t count while a Stronghold Carrier of the power is there." : undefined;

export const certainties = {
	reported: { label: "Reported by the game", tone: "ok" }, likely: { label: "Likely", tone: "info" }, possible: { label: "Possible", tone: "quiet" },
} as const;

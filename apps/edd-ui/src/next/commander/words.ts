/** Numbers and facts in the words that the Commander pages use. */
import type { CommanderReads, MissionDestination, OpenMission, ShipPlace, ShipRow } from "../commander-api";
import type { Numeric } from "../feeds";
import { shipName } from "../names/ships";
import { readableSymbol } from "../names/readable";
import type { Career } from "../ui";
import { milliseconds } from "../ui/time";

const whole = new Intl.NumberFormat("en", { maximumFractionDigits: 0 });
const compact = new Intl.NumberFormat("en", { notation: "compact", maximumFractionDigits: 1 });
const precise = new Intl.NumberFormat("en", { maximumFractionDigits: 1 });
type Known = Numeric | null | undefined;

/** "1,234", or null if it is unknown, which the components then say. */
export const count = (value: Known) => value == null ? null : whole.format(Number(value));
/** "1.2M", for numbers that nobody needs to the last digit. */
export const short = (value: Known) => value == null ? null : compact.format(Number(value));
export const credits = (value: Known) => value == null ? null : `${short(value)} Cr`;
export const exactCredits = (value: Known) => value == null ? null : `${count(value)} Cr`;
export const decimal = (value: Known) => value == null ? null : precise.format(Number(value));
export const amount = (value: Known, unit: string) => value == null ? null : `${decimal(value)} ${unit}`;
export const percent = (part: Known) => part == null ? null : `${whole.format(Number(part) * 100)}%`;
/** "1 ship" or "3 ships". */
export const plural = (value: Numeric, one: string, many = `${one}s`) => `${count(value)} ${Number(value) === 1 ? one : many}`;
/** The first letter is a capital, and the rest stays. */
export const sentence = (text: string) => text.charAt(0).toUpperCase() + text.slice(1);

/** "6 days" or "20 minutes", in the largest unit that fits. */
export function span(seconds: Known) {
	if (seconds == null) return null;
	const value = Math.max(0, Number(seconds));
	for (const [unit, length] of [["day", 86400], ["hour", 3600], ["minute", 60]] as const) if (value >= length) return plural(Math.floor(value / length), unit);
	return "less than a minute";
}

export const shipTitle = (ship: Pick<ShipRow, "name" | "ship_type" | "ship_type_name">) => ship.name || shipName(ship.ship_type, ship.ship_type_name);
export const place = (where: Pick<ShipPlace, "star_system" | "station_name"> | null | undefined) =>
	where && [where.station_name, where.star_system].filter(Boolean).join(", ") || null;
export const destination = (where: MissionDestination | null) =>
	where && [where.settlement_name ?? where.station_name, where.star_systems.join(" or ")].filter(Boolean).join(", ") || null;
/** The server compared a deadline with its clock when it answered, and an answer can be on screen for long. */
export const isOver = (deadline: string | null, stated: boolean | null, now: number) => stated === true || milliseconds(deadline)! <= now;
/** The missions that can still be done, those that are late, and what the first pay as far as they say it. */
export function missionsNow(rows: readonly OpenMission[], now: number) {
	const late = rows.filter(({ expires_at, expired }) => isOver(expires_at, expired, now)), active = rows.filter(row => !late.includes(row));
	const stated = active.flatMap(({ reward }) => reward === null ? [] : [Number(reward)]);
	return { active, late, reward: stated.length || !active.length ? stated.reduce((sum, reward) => sum + reward, 0) : null, unstated: active.length - stated.length };
}

/** `Mission_Massacre_Conflict` is "Massacre conflict". */
export const missionKind = (kind: string | null) => kind && sentence(readableSymbol(kind.replace(/^Mission_/i, "").replace(/_name$/i, "")).toLowerCase());

/** The game's names for its careers. */
export const careerOf: Readonly<Record<string, Career>> = {
	Combat: "combat", Trade: "trade", Explore: "explorer", Soldier: "mercenary", Exobiologist: "exobiologist", CQC: "cqc", Empire: "empire", Federation: "federation",
};
const isNavy = (career: Career) => career === "empire" || career === "federation";
/** The way to the last rank, for comparing careers. Navy ranks go to 14, the others to 8 and then on to Elite V. */
export const careerShare = (career: Career, rank: number) => rank / (isNavy(career) ? 14 : 8);
/** King, Admiral or Elite V, which nothing follows. */
export const isLastRank = (career: Career, rank: number) => rank >= (isNavy(career) ? 14 : 13);

/**
 * The newest time in the game at which something in these answers was written, in milliseconds.
 * One after now comes from a wrong clock, and does not count.
 */
export function newest(answers: readonly unknown[], now: number) {
	let latest: number | undefined;
	const look = (value: unknown) => {
		if (Array.isArray(value)) return value.forEach(look);
		if (value === null || typeof value !== "object") return;
		for (const [key, child] of Object.entries(value)) {
			if (key !== "observed_at" && key !== "written_at") { look(child); continue; }
			const at = typeof child === "string" ? milliseconds(child) : undefined;
			if (at !== undefined && at <= now + 60_000 && !(latest! >= at)) latest = at;
		}
	};
	answers.forEach(look);
	return latest;
}

/**
 * Why a fact in an answer may no longer hold: entries of the journal are `missing`, or a later one `changed` something
 * without saying what is there now. The two lists about ships share their flags, and each only counts for its own.
 */
export function doubt(answer: Partial<CommanderReads[keyof CommanderReads]> | undefined): "missing" | "changed" | undefined {
	if (!answer) return undefined;
	const { transport_gap, coverage = {}, page } = answer as { transport_gap?: boolean; coverage?: Record<string, unknown>; page?: { view: string } };
	const other = page?.view === "stored_modules" ? "ships_may_be_outdated" : "stored_modules_may_be_outdated";
	const flags = Object.entries(coverage).flatMap(([key, value]) => value === true && key !== other ? [key] : []);
	if (transport_gap || flags.some(key => key === "transport_gap" || key === "truncated" || key.endsWith("may_be_missing"))) return "missing";
	return flags.some(key => key.endsWith("may_be_outdated") || key.endsWith("may_be_overstated")) ? "changed" : undefined;
}

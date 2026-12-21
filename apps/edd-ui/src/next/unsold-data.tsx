import type { Numeric } from "./feeds";
import { Metrics } from "./shared";

/** The totals of `GET /v1/commander/unsold-data`, without rows. See docs/UNSOLD-DATA.md. */
export const unsoldDataPath = "/v1/dashboard/commander/unsold-data";

type Evidence = { sequence?: string; observed_at?: string | null };
type Credits = Numeric | null | undefined;
type Counts = Record<string, Numeric>;
type Exploration = {
	systems?: Numeric; bodies?: Numeric; mapped_bodies?: Numeric;
	estimated_credits?: Credits; body_credits?: Credits; discovery_scan_credits?: Credits;
	minimum_credit_bodies?: Numeric; unvalued_bodies?: Counts; bonus_flags_unknown?: Numeric;
	uncertain_credits?: Credits; possibly_sold_systems?: Numeric; possibly_lost_systems?: Numeric;
	oldest?: Evidence | null;
};
type Exobiology = {
	organisms?: Numeric; estimated_credits?: Credits; possible_first_logged_bonus?: Credits;
	unvalued_organisms?: Counts; logged_flag_unknown?: Numeric; oldest?: Evidence | null;
};
export type UnsoldDataView = {
	schema_version?: Numeric;
	unsold?: {
		estimated_credits?: Credits;
		oldest?: Evidence | null;
		last_death?: { evidence?: Evidence; vehicle?: string; rule?: string } | null;
		exploration?: Exploration;
		exobiology?: Exobiology;
		discovery_scan_only_systems?: Numeric;
	};
	coverage?: {
		processed_through?: string; received_through?: string; transport_gap?: boolean;
		truncated?: boolean; holdings_may_be_overstated?: boolean; omitted?: Counts;
	};
	caveat?: string;
};

/** Fields the API sends as decimal strings. */
export const unsoldStringKeys = new Set(["sequence", "processed_through", "received_through"]);

const integer = (value: Numeric) => {
	try { return BigInt(value); } catch { return undefined; }
};
const sum = (values?: Counts) => Object.values(values ?? {}).reduce<bigint>((total, value) => total + (integer(value) ?? 0n), 0n);
const positive = (value?: Numeric | bigint) => value != null && (typeof value === "bigint" ? value : integer(value) ?? 0n) > 0n;

/** Credits with grouping. A missing estimate is "Not estimated", never zero. */
export function credits(value: Credits) {
	if (value == null) return "Not estimated";
	const exact = integer(value);
	return exact == null ? String(value) : `${exact.toLocaleString("en-US")} Cr`;
}

/** How long ago a game time was, against `now` in milliseconds. */
export function heldFor(observedAt: string | null | undefined, now: number) {
	if (observedAt == null) return "Unknown (no valid source time)";
	const then = Date.parse(observedAt);
	if (!Number.isFinite(then)) return "Unknown (invalid source time)";
	const seconds = Math.floor((now - then) / 1000);
	if (seconds < 0) return "Unknown (future source time)";
	const days = Math.floor(seconds / 86400);
	const hours = Math.floor(seconds % 86400 / 3600);
	if (days > 0) return `${days} d ${hours} h`;
	const minutes = Math.floor(seconds % 3600 / 60);
	return hours > 0 ? `${hours} h ${minutes} min` : `${minutes} min`;
}

/** Whether the index has applied every received record, from decimal sequence strings. */
function caughtUp(coverage: UnsoldDataView["coverage"]) {
	const processed = coverage?.processed_through == null ? undefined : integer(coverage.processed_through);
	const received = coverage?.received_through == null ? undefined : integer(coverage.received_through);
	return processed == null || received == null ? undefined : processed >= received;
}

const deathRules: Record<string, string> = {
	everything_lost: "Everything lost with the ship",
	exploration_possibly_lost: "Samples lost; exploration data possibly lost",
};
const vehicles: Record<string, string> = { ship: "Ship", srv: "SRV", on_foot: "On foot", unknown: "Unclear" };
const named = (value: string | undefined, names: Record<string, string>) =>
	value == null ? "Unknown" : Object.hasOwn(names, value) ? names[value] : value.replaceAll("_", " ");
const count = (value?: Numeric) => value == null ? "Unknown" : String(value);

/**
 * The commander's unsold exploration and exobiology data: the estimate, how long the
 * oldest record has been held, and what makes the figures uncertain.
 */
export function UnsoldData({ view, now = Date.now() }: { view: UnsoldDataView; now?: number }) {
	const unsold = view.unsold;
	const exploration = unsold?.exploration;
	const exobiology = unsold?.exobiology;
	const coverage = view.coverage;
	const systems = exploration?.systems;
	const organisms = exobiology?.organisms;
	const unvalued = sum(exploration?.unvalued_bodies) + sum(exobiology?.unvalued_organisms);
	const known = systems != null && organisms != null;
	const empty = known && !positive(systems) && !positive(organisms);
	const omitted = sum(coverage?.omitted);
	const death = unsold?.last_death;
	const current = caughtUp(coverage);
	const marked = positive(exploration?.possibly_sold_systems) || positive(exploration?.possibly_lost_systems);
	const heldCredits = (held: Numeric | undefined, value: Credits) => held != null && !positive(held) ? "None held" : credits(value);
	const warnings = [
		coverage?.holdings_may_be_overstated && "Holdings may be overstated: a sale or death may be missing.",
		coverage?.transport_gap && "A transport gap was detected; records may be missing.",
		coverage?.truncated && `Incomplete: ${omitted} items were omitted by a bound or could not be read.`,
		positive(unvalued) && `${unvalued} held items have no value and are counted without one, not as zero.`,
	].filter(Boolean) as string[];

	return <>
		{empty
			? <p className="note">{current === true
				? "No unsold data in the captured journal. Data collected while no journal was captured is unknown."
				: "No unsold data processed so far. Received records are not all processed yet."}</p>
			: <Metrics values={[
				["Estimated total", credits(unsold?.estimated_credits)],
				["Oldest unsold record", unsold?.oldest?.observed_at ?? "Unknown"],
				["Held for", unsold?.oldest ? heldFor(unsold.oldest.observed_at, now) : "Unknown"],
				["Uncertain part (possibly sold or lost)", marked ? credits(exploration?.uncertain_credits) : "None reported"],
				["Possible first-logged bonus (not guaranteed)", exobiology?.possible_first_logged_bonus == null ? "None reported" : credits(exobiology.possible_first_logged_bonus)],
			]} />}
		{warnings.map(warning => <p className="note" role="note" key={warning}>{warning}</p>)}
		<details>
			<summary>Exploration · {count(systems)} systems · {heldCredits(systems, exploration?.estimated_credits)}</summary>
			<Metrics values={[
				["Bodies", count(exploration?.bodies)], ["Mapped bodies", count(exploration?.mapped_bodies)],
				["Body credits", credits(exploration?.body_credits)],
				["Discovery scan credits", credits(exploration?.discovery_scan_credits)],
				["Bodies at minimum credit", count(exploration?.minimum_credit_bodies)],
				["Bodies without a value", String(sum(exploration?.unvalued_bodies))],
				["Possibly sold systems", count(exploration?.possibly_sold_systems)],
				["Possibly lost systems", count(exploration?.possibly_lost_systems)],
				["Discovery scan only systems", count(unsold?.discovery_scan_only_systems)],
				["Oldest record", exploration?.oldest?.observed_at ?? "Unknown"],
			]} />
		</details>
		<details>
			<summary>Exobiology · {count(organisms)} samples · {heldCredits(organisms, exobiology?.estimated_credits)}</summary>
			<Metrics values={[
				["Samples without a value", String(sum(exobiology?.unvalued_organisms))],
				["Logged flag unknown", count(exobiology?.logged_flag_unknown)],
				["Oldest record", exobiology?.oldest?.observed_at ?? "Unknown"],
			]} />
		</details>
		<Metrics values={[
			["Index", current == null ? "Unknown" : current ? "Caught up with received records" : "Behind received records"],
			["Last death", death == null ? "None recorded" : `${death.evidence?.observed_at ?? "Unknown time"} · ${named(death.vehicle, vehicles)} · ${named(death.rule, deathRules)}`],
		]} />
		{view.caveat && <p className="note">{view.caveat}</p>}
	</>;
}

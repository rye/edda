import { messages, whole } from "./eddn-health";
import { bytes } from "./feeds";

// README.md, "EDDN message outcomes", documents the groups and states. Keep them in step.

/** The only layout of `outcomes` this page reads. */
export const OUTCOMES_VERSION = "1";
/** A worker publishes at most this many kinds, so a list this long may be incomplete. */
export const KIND_LIMIT = 64;
/** The worker's bucket for kinds beyond the number it can tell apart. */
export const OTHER = "(other)";

export type GroupId = "handled" | "not-live" | "unsupported" | "waiting" | "rejected" | "unknown";

/** The known classes, each with its group and what it means. */
export const classes: ReadonlyMap<string, { group: GroupId; label: string }> = new Map([
	["applied", { group: "handled", label: "Stored" }],
	["duplicate", { group: "handled", label: "Already stored" }],
	["ignored", { group: "handled", label: "Nothing to store" }],
	["identity_conflict", { group: "handled", label: "Skipped because system details conflict" }],
	["test_message", { group: "not-live", label: "Test message" }],
	["ignored_outside_scope", { group: "not-live", label: "Outside the worker's area" }],
	["unsupported_schema", { group: "unsupported", label: "Unsupported schema" }],
	["unsupported_event", { group: "unsupported", label: "Unsupported event" }],
	["deferred_unlocated_or_ambiguous", { group: "waiting", label: "System not known, or not certain" }],
	["rejected", { group: "rejected", label: "Rejected" }],
]);

/** Classes added to version 1 later. A worker that does not publish one has none. */
const addedClasses: ReadonlySet<string> = new Set(["identity_conflict"]);

const groupLabels: [Exclude<GroupId, "unknown">, string, string][] = [
	["handled", "Handled", "Stored or skipped, including conflicting system details."],
	["not-live", "Not for live data", "Test messages, or outside the worker's area."],
	["unsupported", "Unsupported", "Of a kind Eddington could not use on arrival. This is normal."],
	["waiting", "Waiting for a known system", "Their system was not certain on arrival, or their first outcome was not recorded."],
	["rejected", "Rejected", "Failed with an error, or with an outcome the worker did not know."],
];

const rejectionLabels: ReadonlyMap<string, string> = new Map([
	["position_address_mismatch", "the coordinates fall outside the region encoded by the system address"],
	["name_address_mismatch", "the name belongs to a different system"],
	["missing_position", "the system coordinates are missing"],
	["missing_address", "the system address is missing"],
	["invalid_address", "the system address is invalid"],
	["missing_system_name", "the system name is missing"],
	["missing_time", "the observation time is missing"],
	["missing_body_id", "the body ID is missing"],
	["missing_market_id", "the station market ID is missing"],
	["missing_carrier_market_id", "the carrier market ID is missing"],
	["missing_species", "the organism species is missing"],
	["missing_price", "the material price is missing"],
	["missing_quantity", "the material quantity is missing"],
	["negative_offer", "the offer has a negative price or quantity"],
	["duplicate_material", "the same material appears twice"],
	["missing_material_name", "the material name is missing"],
	["long_material_name", "the material name is too long"],
	["invalid_time", "the observation time is invalid or implausible"],
	["missing_codex_id", "the Codex entry ID is missing"],
	["conflicting_system_names", "the Codex report gives conflicting system names"],
]);

const reasonLabels: ReadonlyMap<string, string> = new Map([
	["older_observation", "older than what is stored"],
	["unchanged", "nothing changed"],
	["future_observation", "dated in the future"],
	["station_not_loaded", "sent before the game had loaded the station"],
	["outcome_unknown", "the first outcome was not recorded; a replay settles it"],
	["acknowledged_before_tracking", "inferred later from the spool"],
]);

export interface Group { id: GroupId; label: string; note: string; count: bigint }
export interface Kind {
	schema?: string;
	event?: string;
	classification: string;
	reason?: string;
	messages: bigint;
	held: bigint;
	lastAt?: string;
}
export interface Rejection {
	sequence: bigint;
	schema?: string;
	event?: string;
	recordedAt?: string;
	explanation?: string;
}
export interface Outcomes {
	rejections?: { held: bigint; sample: Rejection[] };
	trackedFrom?: bigint;
	untracked: bigint;
	held: bigint;
	heldBytes: bigint;
	/** Every published class, also those this page does not know. */
	counts: ReadonlyMap<string, bigint>;
	total: bigint;
	/** The five known groups, then one for each unknown class with messages. */
	groups: Group[];
	/** In the worker's order, the most held first. Never the source of a total. */
	kinds: Kind[];
	truncated: boolean;
}
export type Reading = { outcomes: Outcomes; unavailable?: undefined } | { outcomes?: undefined; unavailable: string };

const malformed: Reading = { unavailable: "The worker's outcome totals are not in a form this page can read." };
const isObject = (value: unknown): value is Record<string, unknown> =>
	typeof value === "object" && value !== null && !Array.isArray(value);
const text = (value: unknown) => typeof value === "string" && value !== "" ? value : undefined;
const sum = (counts: Iterable<bigint>) => [...counts].reduce((total, count) => total + count, 0n);

export const isHandled = (classification: string) => ["handled", "not-live"].includes(classes.get(classification)?.group ?? "");

function readKind(value: unknown): Kind | undefined {
	if (!isObject(value)) return;
	const [classification, count, held] = [text(value.classification), whole(value.messages), whole(value.held)];
	if (!classification || count === undefined || held === undefined) return;
	return { schema: text(value.schema), event: text(value.event), classification, reason: text(value.reason), messages: count, held, lastAt: text(value.last_at) };
}

// Keep usable totals if an older or incompatible worker omits these details.
function readRejections(value: unknown): Outcomes["rejections"] {
	if (!isObject(value) || !Array.isArray(value.sample) || value.sample.length > 12) return;
	const held = whole(value.held);
	if (held === undefined || held < BigInt(value.sample.length)) return;
	const sample: Rejection[] = [];
	for (const row of value.sample) {
		if (!isObject(row)) return;
		const sequence = whole(row.sequence);
		if (!sequence) return;
		sample.push({
			sequence, schema: text(row.schema), event: text(row.event), recordedAt: text(row.recorded_at),
			explanation: rejectionLabels.get(text(row.reason) ?? ""),
		});
	}
	return { held, sample };
}

/** Reads a worker's `outcomes` column, or says why there are no totals. Never throws. */
export function readOutcomes(value: unknown): Reading {
	if (value === undefined) return { unavailable: "The database has no column for outcome totals. Run eddington galaxy migrate." };
	if (value === null) {
		return { unavailable: "The worker publishes no outcome totals. Either it predates them and needs an update, or it could not read them and its log says why." };
	}
	if (!isObject(value)) return malformed;
	const { version } = value;
	if (typeof version !== "string" && typeof version !== "number") return malformed;
	if (String(version) !== OUTCOMES_VERSION) {
		return { unavailable: `The worker publishes outcome totals in version ${String(version).slice(0, 20)}, which this page does not know. Update the dashboard.` };
	}
	const [untracked, held, heldBytes] = [whole(value.untracked), whole(value.held), whole(value.held_bytes)];
	if (untracked === undefined || held === undefined || heldBytes === undefined
		|| !isObject(value.counts) || !Array.isArray(value.kinds)) return malformed;
	const counts = new Map<string, bigint>();
	for (const [name, published] of Object.entries(value.counts)) {
		const count = whole(published);
		if (count === undefined) return malformed;
		counts.set(name, count);
	}
	// A missing class would otherwise read as zero.
	if ([...classes.keys()].some(name => !counts.has(name) && !addedClasses.has(name))) return malformed;
	const kinds = value.kinds.map(readKind);
	if (!kinds.every(kind => kind !== undefined)) return malformed;
	const groups: Group[] = groupLabels.map(([id, label, note]) =>
		({ id, label, note, count: sum([...counts].filter(([name]) => classes.get(name)?.group === id).map(([, count]) => count)) }));
	for (const [name, count] of counts) {
		if (!classes.has(name) && count > 0n) groups.push({ id: "unknown", label: name, note: "An outcome this page does not know.", count });
	}
	return { outcomes: {
		trackedFrom: whole(value.tracked_from), untracked, held, heldBytes, counts, total: sum(counts.values()), groups, kinds,
		truncated: kinds.length >= KIND_LIMIT, rejections: readRejections(value.rejections),
	} };
}

/** Why a kind has its outcome, in words. Never echo an unknown rejection diagnostic. */
export function why({ classification, reason }: Pick<Kind, "classification" | "reason">) {
	const label = classes.get(classification)?.label ?? classification;
	if (classification === "rejected") {
		const explanation = rejectionLabels.get(reason ?? "");
		return explanation ? `${label}: ${explanation}` : label;
	}
	return reason ? `${label}: ${reasonLabels.get(reason) ?? reason}` : label;
}

/** Rounds down to a tenth of a percent, so neither a small group nor a small rest disappears. */
export function share(count: bigint, total: bigint) {
	if (total === 0n || count === 0n) return "0%";
	const tenths = count * 1000n / total;
	return tenths === 0n ? "under 0.1%" : `${Number(tenths) / 10}%`;
}

/**
 * Rejected messages that are still kept, and whether the list of kinds may omit
 * some. The total says neither: it keeps discarded messages, and it lacks a
 * handled message that a repeated projection rejected.
 */
function keptRejections({ counts, kinds, held, truncated, rejections }: Outcomes) {
	if (rejections) return { listed: rejections.held, more: false };
	const listed = sum(kinds.filter(kind => kind.classification === "rejected").map(kind => kind.held));
	const omitted = truncated && sum(kinds.map(kind => kind.held)) !== held;
	return { listed, more: omitted && (counts.get("rejected") ?? 0n) > listed };
}

/**
 * Whether anything is wrong, what is unhandled, and what is kept. `attention` is
 * set only for rejected messages that are, or may be, still kept. `stale` says
 * that the totals describe the past.
 */
export function summarize(outcomes: Outcomes, stale = false) {
	const { groups, total, held, heldBytes } = outcomes;
	const count = (id: GroupId) => sum(groups.filter(group => group.id === id).map(group => group.count));
	const [unsupported, waiting, rejected, unknown] = [count("unsupported"), count("waiting"), count("rejected"), count("unknown")];
	const unhandled = unsupported + waiting + rejected;
	const { listed, more } = keptRejections(outcomes);
	const fine = stale ? "Nothing was wrong then" : "Nothing is wrong here";
	const rest = [
		unsupported > 0n && `${messages(unsupported)} ${unsupported === 1n ? "was" : "were"} of a kind Eddington could not use on arrival.`,
		waiting > 0n && `${messages(waiting)} could not be tied to a known system, or ${waiting === 1n ? "has" : "have"} no certain outcome.`,
		unknown > 0n && `${messages(unknown)} ${unknown === 1n ? "has" : "have"} an outcome this page does not know.`,
	].filter(sentence => sentence !== false);
	const headline = listed > 0n ? `${more ? "At least " : ""}${messages(listed)} ${listed === 1n ? "was rejected and needs" : "were rejected and need"} a look.`
		: more ? "Rejected messages may need a look. The worker's list of kinds is too short to tell."
		: total === 0n && held === 0n ? "No outcome has been recorded yet."
		: unknown > 0n ? `No ${rejected > 0n ? "rejected message needs a look" : "message was rejected"}.`
		: rejected > 0n ? `${fine}: no rejected message is still kept.`
		: rest.length || held > 0n ? `${fine}: no message was rejected.`
		: `${fine}: every message with a recorded outcome was handled or is not for live data.`;
	const kept = held > 0n
		? `${messages(held)} (${bytes(heldBytes.toString())}) ${held === 1n ? "is" : "are"} kept, not lost. ${held === 1n ? "It stays" : "They stay"} until a replay, for example after Eddington gains support for ${
			held === 1n ? "its" : "their"} kind.${
			held < unhandled ? " Other unhandled messages are no longer kept, for example because an operator discarded them." : ""}`
		: unhandled > 0n ? "No unhandled message is still kept, so none can be replayed." : undefined;
	return { headline, rest: rest.join(" "), kept, attention: listed > 0n || more, unhandled: unhandled + unknown };
}

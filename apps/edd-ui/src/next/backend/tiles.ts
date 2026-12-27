/** The galaxy map's tiles in words: what is live, what runs, and what the check before publishing found. */
import { bytes, number, type Feed } from "../feeds";
import { duration } from "../timeline-data";
import type { Alert } from "./maintenance";

/** How a build finds the systems without a scan. */
export type Check = "bodies" | "totals";
export interface MapNumbers { systems: number; tiles: number; payload_bytes: number; left_out: number; /** Null before format 3. */ unscanned: number | null }
export interface TileMap {
	generation: string; format: number; started_at: string; completed_at: string | null; unscanned_check: Check | null; numbers: MapNumbers;
	/** `kept` is the one to go back to. The rest only take space. */
	state: "live" | "kept" | "old" | "withdrawn";
}
export type Step = "scan" | "dedupe" | "summarize" | "partitions" | "top" | "publish" | "prune";
export interface TileBuild {
	generation: string;
	/** Why this service cannot go on with it. */
	trouble: string | null;
	format?: number; unscanned_check?: Check | null; step?: Step;
	/** Of this step, from 0 to 1. Null if it cannot be counted. */
	part?: number | null;
	/** Of this step. Null until the pace is known. */
	seconds_left?: number | null;
	rows?: number; is_staged?: boolean; numbers?: MapNumbers; problems?: string[];
}
export interface TileStatus {
	activity: "idle" | "measuring" | "building" | "publishing" | "discarding" | "removing";
	waiting: string | null; is_stopping: boolean; other_build: boolean; has_volume: boolean;
	room: { needed_bytes: number; free_bytes: number } | null; next_automatic_at: string | null;
	/** What a build could take now. Null if the server does not say. */
	available_memory_bytes: number | null;
	/** The generation that going back would show. Null if that is impossible now. */
	back_to: string | null; build: TileBuild | null;
	/** Old maps that nobody needs. Pages from before an update may still ask for the last one of a format. */
	removable: { generation: string; last_of_format: boolean }[];
}
export interface TileJob {
	command: "measure" | "build" | "stop" | "discard" | "publish" | "roll_back" | "remove" | null;
	commanded_at: string | null; every_days: number | null; refusal: string | null; is_wanted: boolean; is_automatic: boolean; failure: string | null;
	estimate: { at: string; check: Check; systems: number; read_seconds: number; scratch_bytes: number; database_bytes: number; memory_bytes: number } | null;
	/** Null until a service that knows about tiles has run. */
	status: TileStatus | null;
	worker_ready: boolean;
	/** The service has not dealt with the last command. */
	is_waiting: boolean;
}
export interface TilesFeed extends Feed { job?: TileJob; maps?: TileMap[] }

/** What the panel about the new map shows. */
export type Phase = "none" | "waiting" | "running" | "stopped" | "stuck" | "ready" | "leftover";
export function phaseOf({ status, is_wanted, is_waiting, failure }: TileJob): Phase {
	const { activity, build } = status ?? {};
	if (activity && activity !== "idle") return "running";
	if (is_waiting || is_wanted) return "waiting";
	if (build?.step === "prune") return failure ? "leftover" : "waiting";
	if (!build) return "none";
	return build.trouble ? "stuck" : build.is_staged ? "ready" : "stopped";
}

const waits: Record<string, string> = {
	maintenance: "It waits for an import, a download or an archive recovery to end. Those go first.",
	hold: "Imports are on hold on the server, and this waits for the end of the hold too.",
	import: "It waits for an import or a download that was started on the command line.",
	other_build: "It waits for another build that was started on the command line.",
	retry: "The last try failed. The next one starts within a minute.",
};
export const waitText = ({ status, is_waiting }: TileJob) => (status?.waiting && waits[status.waiting])
	?? (is_waiting ? "The maintenance service takes it within a few seconds." : "It starts within a few seconds.");

const steps: Record<Step, string> = {
	scan: "Reading all systems", dedupe: "Sorting them by place", summarize: "Counting them", partitions: "Drawing the detailed tiles",
	top: "Drawing the overview", publish: "Checking every tile", prune: "Removing older maps",
};
const order: Step[] = ["scan", "dedupe", "summarize", "partitions", "top"];
export const stepText = (step: Step) => order.includes(step) ? `Step ${order.indexOf(step) + 1} of ${order.length}: ${steps[step].toLowerCase()}` : steps[step];
/** Rounded down, so that 100% means done. */
export const share = (part: number) => `${Math.floor(part * 100 + 1e-9)}%`;
export const about = (seconds: number) => seconds < 60 ? "less than a minute" : `about ${duration(seconds * 1000)}`;

/** What the live map lacks, because its format has no place for it. */
export function lacking(format: number) {
	const parts = [...format < 2 ? ["the 3D volume"] : [], ...format < 3 ? ["the layer of unscanned systems"] : []];
	return parts.length ? `This map is in an older format. It lacks ${parts.join(" and ")}. A new build has ${parts.length > 1 ? "both" : "it"}.` : undefined;
}

export const checks: Record<Check, { label: string; text: string }> = {
	bodies: { label: "Thorough", text: "A system counts as unscanned only if nobody lives there and no star or planet in it is on file. This looks each one up, which can take hours." },
	totals: { label: "Quick", text: "A system counts as unscanned if nobody lives there and nobody reported how many bodies it has. Some that were scanned long ago count too." },
};

const portion = (part: number, all: number) => all > 0 ? `${number(part / all * 100, part / all < .01 ? 2 : 1)}%` : undefined;
/** A count with its share of the map, or undefined if the format doesn't say. */
export const unscannedText = ({ unscanned, systems }: MapNumbers) => unscanned == null ? undefined : `${number(unscanned)}${systems > 0 ? ` (${portion(unscanned, systems)})` : ""}`;

export interface Difference { id: string; label: string; fresh?: string; live?: string; change?: string }
export function differences(fresh: MapNumbers, live?: MapNumbers): Difference[] {
	const change = (now: number, before?: number) => {
		if (before === undefined) return;
		if (now === before) return "Same";
		const sign = now > before ? "+" : "−";
		return before > 0 ? `${sign}${number(Math.abs(now - before) / before * 100, 1)}%` : `${sign}${number(Math.abs(now - before))}`;
	};
	const row = (id: string, label: string, of: (numbers: MapNumbers) => number, show: (value: number) => string = number): Difference =>
		({ id, label, fresh: show(of(fresh)), live: live && show(of(live)), change: change(of(fresh), live && of(live)) });
	return [
		row("systems", "Systems", ({ systems }) => systems),
		row("tiles", "Tiles", ({ tiles }) => tiles),
		row("size", "Size", ({ payload_bytes }) => payload_bytes, bytes),
		row("left-out", "Left out, without a usable position", ({ left_out }) => left_out),
		{ id: "unscanned", label: "Systems without a scan", fresh: unscannedText(fresh), live: live && (unscannedText(live) ?? "Not in this format"),
			change: change(fresh.unscanned ?? 0, live?.unscanned ?? undefined) },
	];
}

/** What the check found. A `warning` speaks against publishing, and the rest is only worth knowing. */
export function findings(problems: readonly string[], fresh: MapNumbers, live?: MapNumbers): { text: string; warning: boolean }[] {
	const systems = number(fresh.systems);
	const known: Record<string, [string, boolean]> = {
		empty: ["The new map has no systems at all.", true],
		nothing_to_compare: ["There is no live map to compare this one with.", false],
		new_format: ["The live map is in an older format, so look at the numbers yourself before you publish this one.", false],
		fewer_systems: [`The new map has clearly fewer systems than the live one: ${systems} instead of ${number(live?.systems)}.`, true],
		fewer_tiles: [`The new map has clearly fewer tiles than the live one: ${number(fresh.tiles)} instead of ${number(live?.tiles)}.`, true],
		more_left_out: [`Many more systems than before are left out: ${number(fresh.left_out)} instead of ${number(live?.left_out)}.`, true],
		none_unscanned: ["Not one system counts as unscanned (0%). The search for scans probably went wrong.", true],
		all_unscanned: ["Every system counts as unscanned (100%). The search for scans probably went wrong.", true],
	};
	return problems.map(problem => {
		const [text, warning] = known[problem] ?? ["The check found something that this page does not know. The log of the maintenance service has more.", true];
		return { text, warning };
	});
}

const log = "The log of the maintenance service has the details.";
const reasons: Record<string, string> = {
	changed: "The maps have changed since this page showed them, so nothing was done. Look again, then decide.",
	no_volume: "The maintenance service does not know the disk of the database, so it cannot check the free space. It has to be started with that setting first.",
	no_space: "There is not enough free disk space. Make room, then try again.",
	other_build: "Another build runs on the command line. Try again when it has ended.",
	elsewhere: "The unfinished build was made somewhere else, and this service does not have its files. Continue it there, or discard it.",
	unusable: "The files of the unfinished build are damaged or from another version. It can only be discarded.",
	older_format: "The unfinished build is in an older format than it should be. Discard it, or finish it on the command line.",
	staged: "The new map is ready. Publish it or discard it first.",
	nothing_to_go_back_to: "There is no earlier map that fits the live one, so going back is impossible.",
	unfinished: "Going back is possible when the unfinished build is published or discarded.",
	interrupted: `The service stopped three times in the middle of this, so it was given up. The server may have too little memory. ${log}`,
	measure_failed: `The size could not be estimated. ${log}`,
	build_failed: `The build failed three times and was given up. What is done is kept. ${log}`,
	publish_failed: `The new map could not be published, and the live one stays. ${log}`,
	prune_failed: "The new map is live, but the cleanup after it failed. Older maps still take space, and no new build can start. The service tries again in a few hours.",
	discard_failed: `The build could not be discarded completely. Try again. ${log}`,
	remove_failed: `The old map could not be removed completely. Try again. ${log}`,
	roll_back_failed: `Going back failed, and the live map stays. ${log}`,
};
export const reasonText = (reason: string) => reasons[reason] ?? `This did not work. ${log}`;

/** What happened without anybody at this page, and needs a look. */
export function tileAlerts(job?: TileJob): Alert[] {
	if (!job) return [];
	const alert = (title: string, detail: string): Alert[] => [{ id: "tiles", level: "warning", title, details: [detail], links: ["tiles"] }];
	const phase = phaseOf(job);
	if (phase === "leftover") return alert("Old galaxy maps could not be removed", reasonText("prune_failed"));
	if (!job.is_automatic || phase === "running" || phase === "waiting") return [];
	if (phase === "ready") return alert("A new galaxy map waits for you", "It was built automatically, but did not publish itself. Check it, then publish or discard it. No other automatic build starts before that.");
	return job.failure ? alert("The automatic build of the galaxy map failed", reasonText(job.failure)) : [];
}

// What the commander's own reports say about a construction site, without saying more than they do.
import { milliseconds } from "../ui/time";
import type { Depot, Requirement, Site, Station } from "./api";
import { isBuilding } from "./names";

export type Stage = "complete" | "failed" | "delivered" | "building" | "unknown";
export interface Build {
	stage: Stage;
	/** From 0 to 1. Undefined if no report said it. */
	progress?: number;
	/** The progress in words. It never says 100% before the game does. */
	text: string;
	/** When the report was made. */
	at?: number;
	/** In tons. Undefined if no report listed what the site needs. */
	remaining?: number;
	/** The commander delivered something after the last report, so more has arrived than it says. */
	outdated: boolean;
	/** A later report could not be read. */
	unread: boolean;
}

const finished: Record<"complete" | "failed", string> = { complete: "Complete", failed: "Failed" };

/** Progress in whole percent, rounded down: a site at 99.6% is not finished, and one at 0.3% has been started. */
export function percentText(progress: number) {
	const percent = Math.floor(progress * 100 + 1e-9);
	return percent < 1 && progress > 0 ? "Under 1%" : `${Math.min(99, percent)}%`;
}

type Report = Pick<Site, "construction_progress" | "construction_complete" | "construction_failed" | "total_remaining">;
export function buildOf(report: Report | null | undefined, site?: Site | null, observed = site?.latest_observation?.observed_at): Build {
	const at = milliseconds(observed);
	const told = report?.construction_progress;
	const progress = typeof told === "number" && Number.isFinite(told) ? Math.min(1, Math.max(0, told)) : undefined;
	const remaining = report?.total_remaining ?? undefined;
	const rest = { at, remaining, outdated: site?.awaiting_report_after_contribution === true, unread: site?.newer_invalid_report != null };
	// The game says so itself, whatever the numbers beside it are.
	if (report?.construction_complete) return { stage: "complete", progress: 1, text: finished.complete, ...rest, remaining: 0, outdated: false };
	if (report?.construction_failed) return { stage: "failed", progress, text: finished.failed, ...rest };
	if (remaining === 0) return { stage: "delivered", progress, text: progress === undefined ? "Everything delivered" : percentText(progress), ...rest };
	if (progress === undefined) return { stage: "unknown", text: "Unknown", ...rest };
	return { stage: "building", progress, text: percentText(progress), ...rest };
}

/** The state of the depot that the page is about. Undefined if the commander never saw one. */
export function depotBuild(depot: Depot | null | undefined) {
	if (!depot?.snapshot) return;
	const { snapshot, site } = depot;
	// Without a list of requirements nobody knows whether anything is left.
	return buildOf(snapshot.resources?.length ? snapshot : { ...snapshot, total_remaining: null }, site, snapshot.evidence?.observed_at);
}

/**
 * Whether a station is a construction site, by the public report and what the commander saw.
 * A finished site can come back as another station with the same number. Then somebody docked there after
 * the commander, and found services without construction. Anything less proves nothing: `updated_at` is
 * no such time, because it is also that of reports from a distance, which know no services.
 */
export function isSite(station: Pick<Station, "type" | "services" | "docked_at">, build?: Build) {
	if (isBuilding(station)) return true;
	if (!build) return false;
	if (station.type == null) return true;
	if (build.stage === "complete") return false;
	const docked = milliseconds(station.docked_at);
	return !(station.services && docked !== undefined && build.at !== undefined && docked > build.at);
}

export interface Totals { required: number; provided: number; remaining: number; done: number; kinds: number }
/** Counts at most what is required, so that too much of one thing does not hide what another lacks. */
export function totals(resources: readonly Requirement[]): Totals {
	return resources.reduce((sum, { required, provided, remaining }) => ({
		required: sum.required + required, provided: sum.provided + Math.min(required, provided), remaining: sum.remaining + remaining, done: sum.done + Number(remaining === 0), kinds: sum.kinds + 1,
	}), { required: 0, provided: 0, remaining: 0, done: 0, kinds: 0 });
}

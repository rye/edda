// The commander's last confirmed position, as the private context feed reports
// it, and what the explorer says about it. It is never a live position.
import { FeedHttpError, ReaderRefused } from "../feeds";
import { ageText } from "../ui/time";
import type { Vec3 } from "./camera";
import { maxCoordinate, validAddress } from "./url-state";

export interface CommanderLocation {
	name?: string;
	address?: string;
	position: Vec3;
	/** Source time of the event that confirmed the position. */
	observedAt?: string;
	/** Set when journal data is missing, so a later move may be unknown. */
	gap?: true;
}
export type CommanderContext = {
	confirmed_location?: {
		system_name?: string; system_address?: string; star_pos_ly?: unknown[]; observation?: { observed_at?: unknown } | null;
	} | null;
	location_confidence?: string;
	transport_gap?: boolean;
} | null;

/** The commander's confirmed location from the private context feed, or undefined without one. */
export function commanderLocation(context: CommanderContext | undefined): CommanderLocation | undefined {
	const location = context?.confirmed_location;
	const coordinates = location?.star_pos_ly;
	if (!location || !Array.isArray(coordinates) || coordinates.length !== 3) return;
	const [x, y, z] = coordinates.map(value => typeof value === "number" || typeof value === "string" ? Number(value) : NaN);
	if (![x, y, z].every(value => Number.isFinite(value) && Math.abs(value) <= maxCoordinate)) return;
	const address = typeof location.system_address === "string" && validAddress(location.system_address) ? location.system_address : undefined;
	const observedAt = location.observation?.observed_at;
	return {
		name: typeof location.system_name === "string" ? location.system_name : undefined, address, position: { x, y, z },
		observedAt: typeof observedAt === "string" ? observedAt : undefined,
		gap: context?.transport_gap === true || context?.location_confidence === "incomplete_prefix" ? true : undefined,
	};
}

export const commanderPollMs = 60_000;
export const commanderRetryMs = 15_000;

/** Failures are retried sooner than the next poll, but a refused reader is not asked again on its own. */
export const commanderRefetchMs = (error: unknown) =>
	error instanceof ReaderRefused ? false : error ? commanderRetryMs : commanderPollMs;

/** Says how old the position is. */
export function seenText({ observedAt }: CommanderLocation, now = Date.now()) {
	const age = ageText(observedAt, now);
	return age ? `seen ${age}` : "age unknown";
}

/** Names the position and how old it is. */
export const commanderPlace = (location: CommanderLocation, now = Date.now()) => `${location.name ?? "an unnamed system"} (${seenText(location, now)})`;

export const gapText = " Some journal data is missing, so you may have moved since.";

/** Says where a flight went and how far the position can be trusted. */
export function flightText(location: CommanderLocation, failed: boolean) {
	const place = commanderPlace(location);
	return (failed ? `Could not refresh your position. Showing the last one received, ${place}.` : `Your last confirmed position, ${place}.`) +
		(location.gap ? gapText : "");
}

/** Says why there is nowhere to fly to. */
export function unavailableText(error: unknown) {
	if (error instanceof ReaderRefused) return "Commander location refused. Check this dashboard's access.";
	// Without a commander feed there is nothing to wait for.
	return error && !(error instanceof FeedHttpError && error.status === 404)
		? "Commander location unavailable. Retrying shortly." : "Commander location unavailable.";
}

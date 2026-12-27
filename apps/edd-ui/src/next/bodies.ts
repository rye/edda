// Bodies as the search of the typed galaxy tables gives them
// (docs/GALAXY-SEARCH.md). The Search page and the explorer's nearest targets
// look for the same three kinds.

import type { Ring } from "./places/api";
import { hotspots } from "./places/body-tree";

export const bodiesPath = "/v1/dashboard/search/galaxy/bodies";
export type BodyKind = "first_footfall" | "biology" | "value";

/** What makes a body one of a kind, as filters of the API. */
export const kindFilters = {
	first_footfall: { no_footfall: true },
	biology: { signals: [{ name: "biological" }] },
	// Only bodies worth a detour have a value.
	value: { min_value_cr: 0 },
} as const satisfies Record<BodyKind, object>;

interface Signal { name: string; count: number | null; ring: number | null }

export interface FoundBody {
	system: { address: string; name: string | null; position_ly: readonly number[] };
	distance_ly: number;
	body_id: number;
	name: string | null;
	class: string | null;
	landable: boolean | null;
	arrival_ls: number | null;
	gravity_g: number | null;
	temperature_k: number | null;
	radius_km: number | null;
	rings: Ring[] | null;
	atmosphere: string | null;
	/** At the ground, in those of Earth. */
	pressure_atm: number | null;
	volcanism: string | null;
	terraforming: string | null;
	value_cr: number | null;
	signals: Signal[] | null;
	claims: { observed_at: string } | null;
	scanned_at: string | null;
	signals_at: string | null;
	genera_at: string | null;
}

/** How many biological signals a body has, and the genera that a surface scan reported. A genus has no count. */
export function biology(signals: FoundBody["signals"] | undefined) {
	const surface = (Array.isArray(signals) ? signals as readonly Signal[] : []).filter(signal => signal.ring == null);
	return {
		count: surface.find(signal => signal.name === "biological")?.count ?? undefined,
		genera: surface.filter(signal => signal.count == null).map(signal => signal.name),
	};
}

/** When somebody reported what makes the body one of this kind. */
export function reportedAt(kind: BodyKind, body: Partial<FoundBody>) {
	if (kind === "first_footfall") return body.claims?.observed_at;
	if (kind === "value") return body.scanned_at;
	return [body.signals_at, body.genera_at].filter(time => time != null).sort().at(-1);
}

/** When somebody reported the hotspots of a mineral. Of several rings it is the oldest report, so that none looks newer than it is. */
export const hotspotsReportedAt = (mineral: string, body: Pick<FoundBody, "name" | "rings" | "signals">) => {
	const times = hotspots(body, mineral).map(({ at }) => at);
	return times.includes(undefined) ? undefined : times.sort()[0];
};

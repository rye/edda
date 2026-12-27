/** What the pages about colonies read, and what they have in common. */
import { useRouter } from "@tanstack/react-router";
import { useMemo } from "react";
import { depotBuild } from "../../places/construction-data";
import { usePlaceQuery, validId, type Depot, type Requirement, type SystemRecord } from "../../places/api";
import { runSearch } from "../../search-api";
import type { Need } from "../../colony/materials";
import type { SiteReport } from "../../colony/overview";
import { useRead } from "../reads";
import { shipTitle } from "../words";

export type ColonySystem = SystemRecord & { reserve?: string | null };

/** A system with its bodies and stations. Null if nobody reported it. */
export const useColonySystem = (address?: string) => usePlaceQuery(["colony-system", address], address === undefined ? undefined : async (signal, credentials) => {
	const { systems: [system] } = await runSearch({ path: "/v1/dashboard/search/galaxy/read-systems", body: { systems: [address], bodies: true, stations: true, limit: 1000 } }, signal, credentials) as { systems: (ColonySystem | null)[] };
	// A few systems have no known name, and a plan needs one.
	return system ? { ...system, name: system.name || `System ${address}` } : null;
});

export interface Seller { id: string; name: string | null; system: { address: string; name: string | null } | null; distance_ly: number; supply?: number; buy_price?: number; market_at: string | null; largest_pad: string | null }
/** How far around a system to look for sellers. */
export const sellerRadius = 200;

let last: Promise<unknown> = Promise.resolve();
/** One search after the other, because the server has few places for them. */
function oneByOne<T>(signal: AbortSignal, read: () => Promise<T>): Promise<T> {
	const turn = last.then(() => { signal.throwIfAborted(); return read(); });
	last = turn.catch(() => {});
	return turn;
}
/** The nearest market with at least `stock` tonnes of something, by its name in the game's files. Null if there is none in reach. Carriers move, so they don't count. */
export const useSeller = (address: string, commodity: string, stock: number) => usePlaceQuery(["seller", address, commodity, stock], (signal, credentials) => oneByOne(signal, async () => {
	const { rows } = await runSearch({ path: "/v1/dashboard/search/galaxy/markets", body: {
		near_system: address, radius_ly: sellerRadius, limit: 1, filter: { commodity, side: "buy", min_quantity: stock, order: "distance", station: { include_carriers: false } },
	} }, signal, credentials) as { rows: Seller[] };
	return rows[0] ?? null;
}));

/** The ship that the commander flies, with the room it has for cargo. */
export function useShip(): { name: string; room: number } | undefined {
	const { data } = useRead("ships");
	return useMemo(() => {
		const ship = data?.page.rows.find(({ active }) => active), room = Number(ship?.loadout?.cargo_capacity ?? 0);
		return ship && room > 0 ? { name: shipTitle(ship), room } : undefined;
	}, [data]);
}

export const needsOf = (resources: readonly Requirement[]): Need[] => resources.filter(({ remaining }) => remaining > 0).map(({ name, display_name, remaining }) => ({ id: name, name: display_name, tonnes: remaining })).sort((a, b) => b.tonnes - a.tonnes);
/** What a depot says for the step that it belongs to. Undefined if it says nothing. */
export function siteReport(depot: Depot | null | undefined): SiteReport | undefined {
	const build = depotBuild(depot);
	if (!build) return;
	if (build.stage === "failed") return { state: "planned" };
	const resources = depot?.snapshot?.resources;
	return build.stage === "complete" ? { state: "built" } : { state: "building", ...(resources?.length && { needs: needsOf(resources) }) };
}

/** What the address says about this section. */
export interface Place { plan?: string; system?: string; view?: string; add?: string }
export const toColonies = (place: Place = {}) => ({ to: "/commander", search: { tab: "colonies", ...place } as never }) as const;
export function useGo() {
	const router = useRouter();
	return (place: Place, replace = false) => router.navigate({ ...toColonies(place), replace });
}
export const addressOf = (value: unknown) => typeof value === "string" || typeof value === "number" || typeof value === "bigint" ? validId(String(value)) : undefined;

/** Usual amounts are only known to a few percent, so more digits would promise too much. */
export const about = (amount: number) => `${Number(amount.toPrecision(3)).toLocaleString("en")} t`;
export const tons = (amount: number) => `${amount.toLocaleString("en")} t`;

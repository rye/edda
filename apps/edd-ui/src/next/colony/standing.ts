/** Which building a station that somebody reported is, as far as its type and economy tell. */
import type { Station } from "../places/api";
import { isBuilding, isCarrier } from "../places/names";

const byType: Record<string, string> = { coriolis: "coriolis", orbis: "orbis", ocellus: "ocellus", dodec: "dodec", asteroid_base: "asteroid_base", planetary_port: "planetary_port" };
const byEconomy: Record<string, Record<string, string>> = {
	outpost: { industrial: "industrial_outpost", high_tech: "scientific_outpost", military: "military_outpost", contraband: "pirate_outpost" },
	planetary_outpost: { industrial: "industrial_surface_outpost", high_tech: "scientific_surface_outpost" },
	settlement: { agriculture: "farm_medium", extraction: "mine_medium", industrial: "factory_medium", military: "base_medium", high_tech: "bio_medium", tourism: "resort_medium" },
};
const otherwise: Record<string, string> = { outpost: "civilian_outpost", planetary_outpost: "civilian_surface_outpost", settlement: "farm_small" };

/** The likely building, and whether that is sure. Undefined for what nobody builds in a colony, such as a carrier. */
export function buildingFor({ type, economy, services }: Pick<Station, "type" | "economy" | "services">): { id: string; sure: boolean } | undefined {
	if (!type || isCarrier(type) || type === "mega_ship" || isBuilding({ type, services })) return;
	const kind = type === "surface_settlement" || type === "dockable_planet_station" ? "settlement" : type;
	if (byType[kind]) return { id: byType[kind], sure: true };
	const id = byEconomy[kind]?.[economy ?? ""] ?? otherwise[kind];
	return id ? { id, sure: false } : undefined;
}

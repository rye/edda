/** What modules and their modifications are called where the API gives only the journal's symbol. */
import type { CatalogModule } from "../commander-api";
import { plainSymbol, readableSymbol } from "./readable";

const mounts: Readonly<Record<string, string>> = { fixed: "Fixed", gimballed: "Gimballed", turreted: "Turreted" };

/** The name of a module. `stated` is the one in the journal, in the game's language, for a module that the catalog lacks. */
export const moduleName = (module: CatalogModule | null, symbol: string, stated?: string | null) =>
	module?.name ?? (stated || readableSymbol(plainSymbol(symbol).replace(/^(?:int|hpt)_/, "").replace(/_size\d.*$/, "")));

/** The class as players write it, such as "6A". A utility mount has only its rating. */
export const moduleClass = (module: CatalogModule | null) => `${Number(module?.class) || ""}${module?.rating ?? ""}`;

export const mountName = (module: CatalogModule | null) => module?.mount ? mounts[module.mount] : null;

/** What engineers call a modification, by the end of the blueprint's symbol. */
const blueprints: Readonly<Record<string, string>> = {
	longrange: "Long range", fastboot: "Faster boot", shielded: "Shielded", dirty: "Dirty drive tuning", tuned: "Clean drive tuning",
	reinforced: "Reinforced", boosted: "Overcharged", armoured: "Armored", stealth: "Low emissions", highfrequency: "Charge enhanced",
	highcapacity: "High capacity", priorityengines: "Engine focused", prioritysystems: "System focused", priorityweapons: "Weapon focused",
	doubleshot: "Double shot", efficient: "Efficient", focused: "Focused", lightweight: "Lightweight", overcharged: "Overcharged",
	rapidfire: "Rapid fire", shortrange: "Short range", sturdy: "Sturdy", kinetic: "Kinetic resistant", thermic: "Thermal resistant",
	explosive: "Blast resistant", optimised: "Enhanced, low power", heavyduty: "Heavy duty", resistive: "Resistance augmented",
	advanced: "Lightweight", expanded: "Expanded", wideangle: "Wide angle", fastscan: "Fast scan", rapid: "Rapid charge", specialised: "Specialized",
};
/** `FSD_LongRange` becomes "Increased range", and one that the catalog lacks readable words. */
export function blueprintName(symbol: string) {
	const plain = plainSymbol(symbol);
	if (plain === "fsd_longrange") return "Increased range";
	const end = plain.split("_").at(-1)!;
	return blueprints[end] ?? readableSymbol(symbol.slice(symbol.indexOf("_") + 1));
}

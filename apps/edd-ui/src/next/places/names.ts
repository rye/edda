// The API's names in the words that people use.
import type { IconName, Tone } from "../ui";
import { words } from "../words";
import type { Body, Station } from "./api";
import { canMove, isLostShip, isOnGround, whereIs, type Placed } from "./whereabouts";

const stationTypes: Record<string, string> = {
	coriolis: "Coriolis starport", orbis: "Orbis starport", ocellus: "Ocellus starport", dodec: "Dodec starport", asteroid_base: "Asteroid base", mega_ship: "Megaship",
	planetary_port: "Surface port", planetary_outpost: "Surface outpost", dockable_planet_station: "Surface port", surface_settlement: "Settlement",
	fleet_carrier: "Fleet carrier", squadron_carrier: "Squadron carrier", space_construction_depot: "Orbital construction site", planetary_construction_depot: "Surface construction site", construction_depot: "Construction site",
};
/** What a port is, in words. */
export const portKind = (station: Placed) => isLostShip(station) ? "Ship" : station.type ? stationTypes[station.type] ?? words(station.type) : isOnGround(station) ? "Port or settlement" : "Kind unknown";
/** The type to draw it as. */
export const portLook = (station: Placed) => isLostShip(station) ? "mega_ship" : station.type ?? (isOnGround(station) ? "planetary_port" : undefined);
/** What to call it in a sentence. */
export const portNoun = (station: Placed) => canMove(station) ? /carrier$/.test(station.type ?? "") ? "carrier" : "ship" : whereIs(station) === "space" ? "station" : /settlement$/.test(station.type ?? "") ? "settlement" : "port";
export const isDepot = (type?: string | null) => type != null && /^(?:space_|planetary_)?construction_depot$/.test(type);
/** Whether the public report is about a construction site. A colonization ship has the type of a surface port, and only its services say what it is. */
export const isBuilding = ({ type, services }: Pick<Station, "type" | "services">) => isDepot(type) || services?.includes("construction") === true;
/** Calls a station a construction site if it is one but has the type of something else, which then says nothing about where it is. */
export const siteLook = <Kind extends Placed>(station: Kind, site: boolean): Kind =>
	site && !isDepot(station.type) ? { ...station, type: isLostShip(station) ? "space_construction_depot" : "construction_depot" } : station;
export const isCarrier = (type?: string | null) => type === "fleet_carrier" || type === "squadron_carrier";

/** The game puts these in front of the name of a site. The page says it with the type. */
export const stationName = (station: { name?: string | null }) => station.name?.replace(/^(?:planetary|orbital) construction site:\s*/i, "") || "Unnamed port";

/** What a site is by the name that the game gives it, for one that only the commander's journal knows. */
export const siteType = (name?: string | null) => /^orbital construction site:/i.test(name ?? "") ? "space_construction_depot" : /^planetary construction site:/i.test(name ?? "") ? "planetary_construction_depot" : "construction_depot";

export const portGroups = [
	{ id: "building", label: "Construction sites" }, { id: "stations", label: "Stations" }, { id: "surface", label: "Surface ports" }, { id: "settlements", label: "Settlements" },
	{ id: "ground", label: "Ports or settlements" }, { id: "ships", label: "Carriers and megaships" }, { id: "other", label: "Others" },
] as const;
export function groupOf(station: Placed): typeof portGroups[number]["id"] {
	const { type } = station, where = whereIs(station);
	if (isDepot(type)) return "building";
	if (canMove(station)) return "ships";
	if (where === "ground") return !type ? "ground" : /settlement$/.test(type) ? "settlements" : "surface";
	return where === "space" ? "stations" : "other";
}

export const stationStates: Record<string, [label: string, tone: Tone]> = {
	construction: ["Under construction", "info"], damaged: ["Damaged", "danger"], damaged_human: ["Damaged", "danger"], under_attack: ["Under attack", "danger"],
	under_repairs: ["Under repair", "warn"], abandoned: ["Abandoned", "quiet"],
};
export const access: Record<string, string> = { none: "Nobody", all: "Everybody", friends: "Friends of the owner", squadron: "The owner's squadron", squadron_friends: "The owner's squadron and friends" };

/** Services that pilots choose a station for, in the order of the grid. Those with `key` are on the small cards too. */
export const services: { id: string; label: string; icon: IconName; key?: boolean }[] = [
	{ id: "market", label: "Market", icon: "store", key: true }, { id: "outfitting", label: "Outfitting", icon: "wrench", key: true }, { id: "shipyard", label: "Shipyard", icon: "rocket", key: true },
	{ id: "refuel", label: "Refuel", icon: "fuel", key: true }, { id: "repair", label: "Repair", icon: "hammer", key: true }, { id: "restock", label: "Restock", icon: "bomb", key: true },
	{ id: "cartographics", label: "Universal Cartographics", icon: "telescope", key: true }, { id: "vista_genomics", label: "Vista Genomics", icon: "dna", key: true },
	{ id: "missions", label: "Missions", icon: "scroll-text" }, { id: "material_trader", label: "Material trader", icon: "arrow-left-right", key: true },
	{ id: "technology_broker", label: "Technology broker", icon: "cpu", key: true }, { id: "interstellar_factors", label: "Interstellar Factors", icon: "handshake", key: true },
	{ id: "black_market", label: "Black market", icon: "venetian-mask", key: true }, { id: "search_and_rescue", label: "Search and rescue", icon: "life-buoy" },
	{ id: "redemption_office", label: "Redemption office", icon: "badge-check" }, { id: "crew_lounge", label: "Crew lounge", icon: "users" },
	{ id: "engineering", label: "Engineer", icon: "cog" }, { id: "tuning", label: "Remote workshop", icon: "sliders-horizontal" },
	{ id: "powerplay", label: "Powerplay", icon: "crown" }, { id: "system_colonization", label: "System colonization", icon: "flag" },
	{ id: "construction", label: "Construction services", icon: "hard-hat" }, { id: "refinery", label: "Refinery contact", icon: "factory" },
	{ id: "carrier_administration", label: "Carrier administration", icon: "landmark" }, { id: "carrier_vendor", label: "Carrier vendor", icon: "warehouse" },
	{ id: "carrier_fuel", label: "Carrier fuel", icon: "container" }, { id: "module_packs", label: "Module packs", icon: "boxes" },
	{ id: "livery", label: "Livery", icon: "paintbrush" }, { id: "pioneer_supplies", label: "Pioneer Supplies", icon: "shirt" }, { id: "shop", label: "Shop", icon: "shopping-bag" },
	{ id: "bartender", label: "Bartender", icon: "martini" }, { id: "social_space", label: "Concourse", icon: "users" }, { id: "apex_interstellar", label: "Apex Interstellar", icon: "car-taxi-front" },
	{ id: "frontline_solutions", label: "Frontline Solutions", icon: "swords" }, { id: "underworld_contact", label: "Underworld contact", icon: "contact" }, { id: "squadron_bank", label: "Squadron bank", icon: "landmark" },
];
/** Those that every station has, or that only the game's menus need. */
const silent = new Set(["autodock", "carrier_management", "contacts", "dock", "flight_controller", "missions_generated", "on_dock_mission", "station_menu", "station_operations"]);
/** What a station offers, and which of the usual services it lacks. */
export function serviceList(offered: readonly string[]) {
	const has = new Set(offered);
	const listed = new Set(services.map(({ id }) => id));
	return [
		...services.filter(({ id }) => has.has(id)).map(service => ({ ...service, off: false })),
		...offered.filter(id => !listed.has(id) && !silent.has(id)).map(id => ({ id, label: words(id), icon: "check" as IconName, off: false })),
		...services.filter(({ id, key }) => key && !has.has(id)).map(service => ({ ...service, off: true })),
	];
}

/** Search has the game's names of some services. */
const gameNames: Record<string, string> = {
	commodities: "market", universal_cartographics: "cartographics", mission_board: "missions", system_colonisation: "system_colonization", fleet_carrier_fuel: "carrier_fuel",
	fleet_carrier_vendor: "carrier_vendor", fleet_carrier_management: "carrier_administration",
};
/** How to show a service that Search has by its name in the game. */
export function serviceLook(name: string) {
	const id = name.toLowerCase().replaceAll(" ", "_");
	const known = services.find(service => service.id === (gameNames[id] ?? id));
	return { label: known?.label ?? name, icon: known?.icon ?? "check" as IconName, popular: known?.key };
}

/** A power by its full name. */
export const powerName = (name: string) => words(name).replace(/ [a-z]/g, letter => letter.toUpperCase());

/** Each has to be a name in BODY_CLASS in edd-galaxy-model/src/vocabulary/lists.rs; a test compares them. */
export const planetClasses: Readonly<Record<string, string>> = {
	earth_like: "Earth-like world", water_world: "Water world", ammonia_world: "Ammonia world", high_metal_content: "High metal content world", metal_rich: "Metal-rich body",
	rocky: "Rocky body", rocky_ice: "Rocky ice world", icy: "Icy body", water_giant_with_life: "Water giant with life", gas_giant_with_water_life: "Gas giant with water-based life",
	gas_giant_with_ammonia_life: "Gas giant with ammonia-based life", gas_giant_class_1: "Class I gas giant", gas_giant_class_2: "Class II gas giant", gas_giant_class_3: "Class III gas giant",
	gas_giant_class_4: "Class IV gas giant", gas_giant_class_5: "Class V gas giant", helium_rich_gas_giant: "Helium-rich gas giant",
};
const stars: Record<string, string> = { TTS: "T Tauri star", AeBe: "Herbig Ae/Be star", neutron_star: "Neutron star", black_hole: "Black hole", supermassive_black_hole: "Supermassive black hole" };
/** "K star" or "Class I gas giant". Undefined if the class is unknown. */
export function classWords({ class: name, kind }: Pick<Body, "class" | "kind">) {
	if (!name) return kind === "star" ? "Star" : kind === "planet" ? "Planet" : undefined;
	if (planetClasses[name] ?? stars[name]) return planetClasses[name] ?? stars[name];
	if (/^[A-Z]_.*giant$/.test(name)) return `${name[0]} ${words(name.slice(2)).toLowerCase()}`;
	if (/^D[A-Z]{0,2}$/.test(name)) return `White dwarf (${name})`;
	if (/^W/.test(name)) return `Wolf-Rayet star (${name})`;
	return /^[A-Z]{1,2}[A-Za-z]?$/.test(name) ? `${name} star` : words(name);
}

const good = new Set(["boom", "investment", "expansion", "civil_liberty", "public_holiday", "technological_leap"]);
export const stateTone = (state: string): Tone => good.has(state) ? "ok" : state === "election" || state === "historic_event" ? "info" : ["bust", "blight", "drought", "lockdown", "retreat", "outbreak"].includes(state) ? "warn" : "danger";

export const count = (amount: number, one: string, many = `${one}s`) => `${amount.toLocaleString("en")} ${amount === 1 ? one : many}`;
/** Light-seconds, or light-years once nobody can read them. */
export const arrival = (ls?: number | null) => ls == null ? undefined : ls >= 3_155_760 ? `${(ls / 31_557_600).toFixed(2)} ly` : `${ls > 0 && ls < 10 ? ls.toFixed(1) : Math.round(ls).toLocaleString("en")} ls`;
/** 1,840,000 as 1.84 million. */
export function people(amount: number) {
	const [size, name] = amount >= 1e9 ? [1e9, " billion"] : amount >= 1e6 ? [1e6, " million"] : [1, ""];
	return `${(amount / size).toLocaleString("en", { maximumFractionDigits: size > 1 ? 2 : 0 })}${name}`;
}

/**
 * What can be built in a claimed system. The facts are those that players report from the
 * construction list of the game; `sources.ts` names where they come from and what is unsure.
 */

export const economies = ["agriculture", "extraction", "high_tech", "industrial", "military", "refinery", "terraforming", "tourism", "contraband"] as const;
export type Economy = typeof economies[number];
export const economyNames: Record<Economy, string> = {
	agriculture: "Agriculture", extraction: "Extraction", high_tech: "High Tech", industrial: "Industrial", military: "Military",
	refinery: "Refinery", terraforming: "Terraforming", tourism: "Tourism", contraband: "Contraband",
};

export type Kind = "starport" | "outpost" | "installation" | "settlement" | "hub";
export type Pad = "small" | "medium" | "large";
export type Tier = 1 | 2 | 3;
/** Construction points. Each kind is paid only with points of its own tier. */
export interface Points { two: number; three: number }

/** What a building adds to or takes from the whole system. */
export interface Effects { security: number; technology: number; wealth: number; living: number; development: number }
export const effectNames: Record<keyof Effects, string> = {
	security: "Security", technology: "Technology", wealth: "Wealth", living: "Standard of living", development: "Development",
};

export interface Layout { name: string; pads: readonly [small: number, medium: number, large: number] }
export interface Building {
	id: string;
	name: string;
	kind: Kind;
	place: "orbit" | "surface";
	tier: Tier;
	/** Its own economy, "body" if it takes those of the body it is at, or null if it has none. */
	economy: Economy | "body" | null;
	/** The looks to choose from, by the name the construction list shows. */
	layouts: readonly Layout[];
	cost: Points;
	/** What it gives once it is finished. */
	gives: Points;
	effects: Effects;
	/** How many people it adds at first and to the most that can live there, in the game's own steps. */
	population: readonly [first: number, most: number];
	/** What has to be finished somewhere in the system before the game offers this. */
	needs?: Need;
	/** What it is good for, for somebody who never built one. */
	good: string;
	/** What the sources disagree about. */
	unsure?: string;
}

/** The buildings any one of which fulfills a requirement. */
const requirements = {
	satellite: { name: "a Satellite", any: ["satellite"] },
	communications: { name: "a Communications Station", any: ["communications"] },
	relay: { name: "a Relay Station", any: ["relay"] },
	farm: { name: "an agricultural settlement", any: ["farm_small", "farm_medium", "farm_large"] },
	space_farm: { name: "a Space Farm", any: ["space_farm"] },
	mining_installation: { name: "a Mining Installation", any: ["mining_installation"] },
	mine: { name: "a mining settlement", any: ["mine_small", "mine_medium", "mine_large"] },
	laboratory: { name: "a research settlement", any: ["bio_small", "bio_medium", "bio_large"] },
	resort: { name: "a tourist settlement", any: ["resort_small", "resort_medium", "resort_large"] },
	base: { name: "a military settlement", any: ["base_small", "base_medium", "base_large"] },
	military_installation: { name: "a Military Installation", any: ["military_installation"] },
} satisfies Record<string, { name: string; any: string[] }>;
export type Need = keyof typeof requirements;
export const needs: Record<Need, { name: string; any: string[] }> = requirements;

type Row = [
	id: string, name: string, tier: Tier, economy: Building["economy"],
	effects: [security: number, technology: number, wealth: number, living: number, development: number],
	population: readonly [number, number], layouts: string, good: string,
	more?: Pick<Building, "needs" | "unsure"> & { three?: number },
];

/** Reads "Hestia 4/4/4, Nona 4/4/4": the names and how many small, medium and large pads each has. */
const layoutsOf = (text: string): Layout[] => text.split(", ").map(layout => {
	const [, name, pads] = layout.match(/^(.+?)(?: (\d+\/\d+\/\d+))?$/)!;
	const [small = 0, medium = 0, large = 0] = pads?.split("/").map(Number) ?? [];
	return { name: name!, pads: [small, medium, large] };
});

/** Ports cost more than other buildings of their tier. Each building gives points of the next tier. */
const rows = (kind: Kind, place: Building["place"], list: Row[]): Building[] => list.map(([id, name, tier, economy, effects, population, layouts, good, { three = 1, ...more } = {}]) => {
	const [security, technology, wealth, living, development] = effects;
	return {
		id, name, kind, place, tier, economy, population, layouts: layoutsOf(layouts), good, ...more,
		effects: { security, technology, wealth, living, development },
		cost: { two: tier === 2 ? kind === "starport" ? 3 : 1 : 0, three: tier === 3 ? 6 : 0 },
		gives: { two: tier === 1 ? 1 : 0, three: tier === 2 ? three : 0 },
	};
});

const none = [0, 0] as const, few = [1, 1] as const;
const early = "Older lists say that it gives a tier 2 point instead. Check the construction list before you count on it.";

export const buildings: readonly Building[] = [
	...rows("outpost", "orbit", [
		["civilian_outpost", "Civilian Outpost", 1, "body", [-1, 0, 1, 2, 1], few, "Vesta 4/1/0", "The usual cheap first port. It takes the economies of the body it orbits, but has no large pad."],
		["commercial_outpost", "Commercial Outpost", 1, "body", [-1, 0, 3, 5, 0], few, "Plutus 3/1/0", "A cheap first port that makes the system richer. It takes the economies of the body it orbits, but has no large pad."],
		["industrial_outpost", "Industrial Outpost", 1, "industrial", [0, 3, 0, 0, 3], few, "Vulcan 2/1/0", "A cheap port that is industrial wherever it stands. No large pad."],
		["scientific_outpost", "Scientific Outpost", 1, "high_tech", [0, 3, 0, 0, 0], few, "Prometheus 2/1/0", "A cheap port that is high tech wherever it stands. No large pad, and no commodity market until something else brings one."],
		["military_outpost", "Military Outpost", 1, "military", [2, 0, 0, 0, 0], few, "Nemesis 2/1/0", "A cheap port that makes the system safer. No large pad, and no commodity market until something else brings one."],
		["pirate_outpost", "Pirate Outpost", 1, "contraband", [-2, 0, 3, 0, 0], few, "Dysnomia 2/1/0", "A cheap port with a black market. It lowers security, has no large pad, and no commodity market until something else brings one."],
	]),
	...rows("starport", "orbit", [
		["coriolis", "Coriolis Starport", 2, "body", [-2, 2, 3, 3, 3], few, "No Truss 8/11/5, Dual Truss 8/11/5, Quad Truss 8/11/5", "The smallest port in orbit with large pads. It takes the economies of the body it orbits."],
		["asteroid_base", "Asteroid Base", 2, "extraction", [-1, 3, 5, -4, 7], few, "Asteroid 8/11/5", "A port with large pads inside a rock. It always has an extraction economy and needs a ring or belt."],
		["orbis", "Orbis Starport", 3, "body", [-3, 7, 8, 5, 9], [5, 1], "Apollo 8/11/5, Artemis 8/11/5", "A large port for many people. Links to it from ports count more than those of a Coriolis, but it takes four times the material."],
		["ocellus", "Ocellus Starport", 3, "body", [-3, 7, 8, 5, 9], [5, 1], "Ocellus 8/11/5", "The same as an Orbis Starport with another look."],
		["dodec", "Dodec Starport", 3, "body", [-4, 8, 9, 7, 10], [8, 4], "Dodec 4/11/5, Quint Truss 4/11/5, Dec Truss 4/11/5", "The largest port in orbit. You have to buy the right to build one first."],
	]),
	...rows("installation", "orbit", [
		["satellite", "Satellite", 1, null, [0, 0, 1, 2, 1], none, "Angelia, Eirene, Hermes", "One of the cheapest ways to a tier 2 point. It allows tourist settlements.", { unsure: "Sources differ on whether it adds to wealth or to development, and whether 1 or 2 to the standard of living." }],
		["communications", "Communications Station", 1, null, [1, 3, 0, 0, 0], none, "Aletheia, Pistis, Soter", "A cheap tier 2 point that also raises technology. It allows the Exploration Hub."],
		["relay", "Relay Station", 1, "high_tech", [1, 0, 0, 0, 1], none, "Enodia, Ichnaea", "A cheap tier 2 point that adds high tech to the port it links to. It allows the Security Station."],
		["space_farm", "Space Farm", 1, "agriculture", [0, 0, 0, 5, 1], none, "Demeter", "A cheap tier 2 point that adds agriculture to the port it links to and raises the standard of living."],
		["mining_installation", "Mining Installation", 1, "extraction", [0, 0, 4, -2, 0], none, "Euthenia, Phorcys", "A cheap tier 2 point that adds extraction to the port it links to. It allows the Industrial Hub."],
		["pirate_base", "Pirate Base", 1, "contraband", [-4, 0, 4, 0, 0], none, "Apate, Laverna", "Brings a black market to the port it links to, and makes the system less safe."],
		["military_installation", "Military Installation", 2, "military", [7, 0, 0, 0, 0], none, "Alastor, Vacuna", "Makes the system much safer. It brings outfitting and shipyards to small ports.", { needs: "base" }],
		["security_station", "Security Station", 2, "military", [9, 0, 0, 3, 3], none, "Dicaeosyne, Eunomia, Nomos, Poena", "The strongest lift for security among the installations.", { needs: "relay" }],
		["government_installation", "Government Installation", 2, null, [2, 0, 0, 7, 3], none, "Harmonia", "Raises the standard of living without changing any economy."],
		["medical_installation", "Medical Installation", 2, "high_tech", [0, 3, 0, 5, 0], none, "Asclepius, Eupraxia", "Adds high tech to the port it links to, and brings Vista Genomics to ports that lack it."],
		["research_station", "Research Station", 2, "high_tech", [0, 8, 0, 0, 3], none, "Astraeus, Coeus, Dione, Dodona", "Raises technology a lot and adds high tech to the port it links to.", { needs: "laboratory" }],
		["tourist_installation", "Tourist Installation", 2, "tourism", [-3, 0, 6, 0, 3], none, "Hedone, Opora, Pasithea", "Adds tourism to the port it links to, and brings commodity markets to outposts that lack one.", { needs: "resort", unsure: "Sources differ on whether it adds to wealth or to the standard of living." }],
		["space_bar", "Space Bar", 2, "tourism", [-2, 0, 0, 3, 0], none, "Bacchus, Dionysus", "Adds tourism to the port it links to, and brings commodity markets to outposts that lack one.", { unsure: "Two sources say that it also adds 3 wealth." }],
	]),
	...rows("outpost", "surface", [
		["civilian_surface_outpost", "Civilian Planetary Outpost", 1, "body", [-2, 0, 0, 3, 0], [2, 1], "Hestia 4/4/4, Decima 4/4/4, Nona 4/4/4, Clotho 4/4/2, Atropos 4/2/2, Lachesis 4/2/2", "The cheapest port with large pads. It takes the economies of the body it stands on."],
		["industrial_surface_outpost", "Industrial Planetary Outpost", 1, "industrial", [-1, 0, 3, 0, 0], few, "Hephaestus 4/4/4, Opis 4/4/4, Tethys 4/4/4, Mefitis 4/4/2, Ponos 4/2/2, Bia 4/2/2", "A port with large pads that is industrial wherever it stands."],
		["scientific_surface_outpost", "Scientific Planetary Outpost", 1, "high_tech", [-1, 5, 0, 0, 1], few, "Necessitas 4/4/4, Ananke 4/4/4, Providentia 4/4/4, Porrima 4/4/2, Fauna 4/2/2, Antevorta 4/2/2", "A port with large pads that is high tech wherever it stands.", { unsure: "One source says that it opens without a commodity market." }],
	]),
	...rows("starport", "surface", [
		["planetary_port", "Planetary Port", 3, "body", [-3, 5, 5, 7, 10], [10, 10], "Zeus 4/4/8, Hera 4/4/8, Poseidon 4/4/8, Aphrodite 4/4/8", "The largest port on the ground, for the most people. It takes the economies of the body it stands on."],
	]),
	...rows("settlement", "surface", [
		["farm_small", "Agricultural Settlement: Small", 1, "agriculture", [0, 0, 0, 3, 0], few, "Consus 1/0/0", "The least material for a tier 2 point. It feeds people and adds agriculture to the port it links to."],
		["farm_medium", "Agricultural Settlement: Medium", 1, "agriculture", [0, 0, 0, 7, 0], few, "Picumnus 1/0/1, Annona 1/0/0", "Raises the standard of living a lot for a tier 1 building, and adds agriculture to the port it links to."],
		["farm_large", "Agricultural Settlement: Large", 2, "agriculture", [0, 0, 0, 10, 0], few, "Ceres 1/0/1, Fornax 2/0/1", "The best building for the standard of living. Its link counts twice as much as that of a smaller farm.", { three: 2 }],
		["mine_small", "Mining Settlement: Small", 1, "extraction", [0, 0, 3, 0, 0], few, "Ourea 1/0/0", "Little material for a tier 2 point. It adds extraction to the port it links to and allows the Extraction Hub."],
		["mine_medium", "Mining Settlement: Medium", 1, "extraction", [0, 0, 5, 0, 0], few, "Mantus 0/1/0, Orcus 1/0/1", "Makes the system richer, and adds extraction to the port it links to."],
		["mine_large", "Mining Settlement: Large", 2, "extraction", [0, 2, 8, -2, 0], few, "Erebus 1/0/1, Aerecura 0/0/1", "Makes the system much richer. Its link counts twice as much as that of a smaller mine.", { three: 2 }],
		["factory_small", "Industrial Settlement: Small", 1, "industrial", [0, 0, 0, 0, 3], few, "Fontus 1/0/0", "Little material for a tier 2 point. It adds industry to the port it links to."],
		["factory_medium", "Industrial Settlement: Medium", 1, "industrial", [0, 0, 0, 0, 6], few, "Meteope 1/0/1, Palici 0/0/1, Minthe 0/1/0", "Raises development, and adds industry to the port it links to."],
		["factory_large", "Industrial Settlement: Large", 2, "industrial", [0, 0, 3, 0, 9], few, "Gaea 0/0/1", "The best settlement for development. Its link counts twice as much as that of a smaller one.", { three: 2 }],
		["base_small", "Military Settlement: Small", 1, "military", [2, 0, 0, 0, 0], few, "Ioke 0/1/0", "Little material for a tier 2 point. It makes the system safer and allows the Military Installation."],
		["base_medium", "Military Settlement: Medium", 1, "military", [4, 0, 0, 0, 0], few, "Enyo 1/1/0, Polemos 1/1/0, Bellona 1/0/0", "Makes the system safer, and allows the Military Installation."],
		["base_large", "Military Settlement: Large", 2, "military", [7, 0, 0, 0, 3], few, "Minerva 2/0/1", "Makes the system much safer. Its link counts twice as much as that of a smaller base.", { three: 2 }],
		["bio_small", "Research Settlement: Small", 2, "high_tech", [0, 3, 0, 0, 1], few, "Pheobe 1/0/0", "Adds high tech to the port it links to, and allows the Research Station.", { unsure: early }],
		["bio_medium", "Research Settlement: Medium", 2, "high_tech", [0, 7, 0, 0, 1], few, "Caerus 3/0/0, Asteria 1/0/0", "Raises technology, and allows the Research Station.", { unsure: early }],
		["bio_large", "Research Settlement: Large", 2, "high_tech", [0, 10, 0, 0, 3], few, "Chronos 1/0/1", "The best settlement for technology, with a large pad.", { three: 2 }],
		["resort_small", "Tourist Settlement: Small", 2, "tourism", [-1, 0, 1, 0, 0], few, "Aergia 0/1/0", "Adds tourism to the port it links to, and allows the Tourist Installation.", { needs: "satellite" }],
		["resort_medium", "Tourist Settlement: Medium", 2, "tourism", [-1, 0, 3, 0, 0], few, "Comus 2/0/1, Gelos 1/0/1", "Adds tourism to the port it links to, with a large pad.", { needs: "satellite" }],
		["resort_large", "Tourist Settlement: Large", 2, "tourism", [-2, 0, 5, 0, 0], few, "Fufluns 2/0/2", "Adds tourism and wealth, and gives two tier 3 points.", { needs: "satellite", three: 2, unsure: "Some sources say that it lowers security by 1 only." }],
	]),
	...rows("hub", "surface", [
		["refinery_hub", "Refinery Hub", 2, "refinery", [-1, 3, 5, -2, 7], few, "Silenus", "The only building that adds refining by itself: steel, titanium and CMM composites. Put it on the body of your refinery port."],
		["industrial_hub", "Industrial Hub", 2, "industrial", [0, 3, 5, -4, 3], few, "Eunostus, Molae, Tellus", "Adds a lot of industry to the port it links to, and brings shipyards to outposts on the ground.", { needs: "mining_installation" }],
		["extraction_hub", "Extraction Hub", 2, "extraction", [0, 0, 10, -4, 3], few, "Tartarus", "The best building for wealth. It adds a lot of extraction to the port it links to.", { needs: "mine" }],
		["high_tech_hub", "High Tech Hub", 2, "high_tech", [-2, 10, 3, 0, 0], few, "Janus", "Raises technology a lot and brings outfitting to small ports."],
		["scientific_hub", "Scientific Hub", 2, "high_tech", [0, 10, 0, 0, 0], few, "Athena, Caelus", "Raises technology a lot, and brings Vista Genomics to ports that lack it."],
		["military_hub", "Military Hub", 2, "military", [10, 0, 0, 0, 0], few, "Alala, Ares", "The best building for security.", { needs: "military_installation" }],
		["exploration_hub", "Exploration Hub", 2, "tourism", [-1, 7, 0, 0, 3], few, "Tellus", "Raises technology, adds tourism to the port it links to, and brings Universal Cartographics to ports that lack it.", { needs: "communications" }],
		["civilian_hub", "Civilian Hub", 2, null, [-3, 0, 0, 3, 3], few, "Aegle", "Raises the standard of living and development without changing any economy.", { needs: "farm" }],
		["outpost_hub", "Outpost Hub", 2, null, [-2, 0, 0, 3, 3], few, "Io", "Brings commodity markets to outposts that lack one, without changing any economy.", { needs: "space_farm" }],
	]),
];

const byId = new Map(buildings.map(building => [building.id, building]));
export const buildingOf = (id: string) => byId.get(id);
/** Ports take links. Everything else only gives them. */
export const isPort = ({ kind }: Building) => kind === "starport" || kind === "outpost";
/** The ports a new claim can start with: those in orbit. */
export const canBeFirst = (building: Building) => isPort(building) && building.place === "orbit";

const sizes = ["small", "medium", "large"] as const;
/** The largest pad that any of its layouts has. */
export const bestPad = ({ layouts }: Building) => sizes.findLast((_, size) => layouts.some(({ pads }) => pads[size]! > 0));
/** Which of these buildings, by id, are what `need` asks for. */
export const fulfills = (need: Need, id: string) => needs[need].any.includes(id);

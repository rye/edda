// Made-up answers for every search. Every name, number and place in here is invented.
const now = Date.now();
const ago = (days: number) => new Date(now - days * 86_400_000).toISOString();

const names = ["Velloran Reach", "Osk Tarrin", "Hiluwa", "Praxis 41", "Nemora", "Tau Serrat", "Corvane", "Ibis Hollow"];
const place = (index: number) => ({ address: String(7207301546731n + BigInt(index)), name: names[index % names.length], position_ly: [412.5 + 4 * index, -38.25, 1907.75] });
const ports = [["Calloway Dock", "orbis"], ["Merrin Hub", "outpost"], ["Ostrava Gate", "coriolis"], ["Sable Terminal", "planetary_port"], ["Nyx Anchorage H0W-41B", "fleet_carrier"], ["Pike's Rest", "settlement"], ["Quill Orbital", "ocellus"], ["Harrow Works", "asteroid_base"]] as const;
const medium = new Set([1, 5]);
const station = (index: number) => ({
	id: String(3_700_000_001 + index), name: ports[index][0], type: ports[index][1], system: place(index), distance_ly: 4.21 * index + (index ? 3.3 : 0), arrival_ls: [421, 1299, 24_826, 418, null, 2288, 36, 7412][index],
	pads: { small: 4, medium: 6, large: index === 4 ? null : medium.has(index) ? 0 : 8 }, largest_pad: medium.has(index) ? "medium" : "large",
	updated_at: ago(index * 1.7 + .02), docked_at: ago(index * 1.7 + .02), market_at: ago(index * 1.7 + .02), modules_at: index % 3 ? ago(index * 4) : null, ships_at: ago(index * 6 + 1),
});
const prices = [9_214, 8_770, 9_902, 9_015, 11_480, 9_350, 8_996, 10_120], amounts = [41_306, 1_208, 18_455, 760, 312, 24, 96_011, 5_530];
const market = (index: number) => ({ ...station(index), commodity: "Gold", buy_price: prices[index], sell_price: prices[index] * 5 + 713, supply: amounts[index], demand: amounts[index] });

const system = (index: number) => ({
	...place(index), distance_ly: 5.37 * index, star_class: ["K", "M", "G", "DA", "neutron_star", null, "F", "TTS"][index], body_count: [17, 6, 31, 9, 2, null, 12, 4][index],
	population: [1_840_000, 0, 3_270_500_000, 12_400, 0, null, 860, 0][index], allegiance: ["alliance", null, "federation", "independent", null, null, "empire", null][index], updated_at: index === 5 ? null : ago(index * index * 3 + .1),
});
const claim = (index: number) => ({
	...system(index), factions_at: ago(1 + index), controlling_faction: "Velloran Cooperative", power_state: "unoccupied", powers: [], power_at: ago(2),
	factions: [{ name: "Velloran Cooperative", influence_percent: 31.8 - index * 4.6, state: "boom", active_states: index % 2 ? [] : ["boom"], pending_states: index ? [] : ["expansion"] }],
	survey: { rocky: 3 - index % 3, nearest_rocky: `${names[index]} 2 a`, nearest_rocky_ls: 312 + index * 95, classified: 9, high_metal_content: index % 4, unmapped: 6, unknown_claims: index, footfalls: 5 - index % 5, footfalls_within_30_ly: 23 - index * 3, systems_within_30_ly: 7, value_cr: index % 2 ? null : 4_310_000, oldest_claim: ago(31 + index) },
	support: { name: "Hiluwa", address: "7207301546733", distance_ly: 17.06, power_state: "stronghold", power: "arissa_lavigny_duval", power_at: ago(4), factions_at: null },
});

const inhabited = (index: number, distance_ly: number) => ({ ...place(index), distance_ly, population: 3_400_000, economy: "refinery", second_economy: "extraction", controlling_faction: "Free Haulers of Osk", factions_at: ago(1), power: "arissa_lavigny_duval", power_state: "fortified", power_at: ago(3) });
/** The first has everything, the third no scan, the fourth no contact, and for the last there was no time. */
const colony = (index: number) => {
	const isKnown = index !== 2, amount = Math.max(1, 6 - index);
	const reason = (fact: string, points: number, count = 1) => ({ fact, count, points });
	const scores = {
		supplies: isKnown ? [reason("landable_rocky", Math.min(65, 40 + 5 * amount), amount), reason("near_landable_rocky", 10, 2), reason("landable_metal", 16, 2), reason("ore_rings", 5)] : [],
		room: isKnown ? [reason("landable", 5 * amount + 10, amount + 3), reason("near_landable", 2 * amount, amount), reason("planets", 14, 14)] : [],
		special: index % 2 === 0 && isKnown ? [reason("earth_like", 40), reason("terraformable", 7, 2), reason("pristine_rings", 5), reason("hotspots", 6, 3)] : [],
		location: [{ fact: "home", distance_ly: 11.4 * (index + 1), points: 40 - 4.56 * (index + 1) }, ...index === 3 ? [] : [{ fact: "supply_hub", distance_ly: 12.8, points: 17.2 }], reason("neighbors", 6, 3), reason("power_support", 20)],
	};
	const totals = Object.fromEntries(Object.entries(scores).map(([aspect, reasons]) => [aspect, { score: Math.min(100, reasons.reduce((sum, { points }) => sum + points, 0)), reasons }]));
	return {
		...place(index), name: index === 5 ? null : names[index], distance_ly: 11.4 * (index + 1), home_distance_ly: 11.4 * (index + 1), star_class: ["K", "F", null, "M", "G", null][index], body_count: isKnown ? 23 : null, updated_at: isKnown ? ago(4 + 90 * index) : null,
		total: Object.values(totals).reduce((sum, { score }) => sum + score, 0) / 4, scores: totals,
		scan: { state: ["complete", "partial", "none", "unknown_total", "partial"][index], reported_total: index === 3 || !isKnown ? null : 23, known: isKnown ? 23 : 0, scanned: isKnown ? 23 - index * 4 : 0 },
		bodies: isKnown ? { stars: 2, planets: 21, landable: amount + 3, kinds: [{ class: "icy", count: 8, landable: 0 }, { class: "rocky", count: amount, landable: amount }, { class: "high_metal_content", count: 3, landable: 2 }, { class: "gas_giant_class_1", count: 2, landable: 0 }, { class: "earth_like", count: 1, landable: 0 }] } : { stars: 0, planets: 0, landable: 0, kinds: [] },
		refinery_world: isKnown ? { body_id: 7, name: `${names[index]} 2 a`, arrival_ls: 312 + index * 950 } : null,
		rings: isKnown ? [{ body_id: 4, ordinal: 1, name: `${names[index]} 3 A Ring`, class: "metallic", reserve: "pristine", hotspots: [{ name: "platinum", count: 2 }, { name: "painite", count: 1 }] }, { body_id: 4, ordinal: 2, name: `${names[index]} 3 B Ring`, class: "icy", reserve: "pristine", hotspots: [] }] : [],
		port_economies: isKnown ? [{ economy: "refinery", bodies: amount }, { economy: "extraction", bodies: 3 }, { economy: "high_tech", bodies: 2 }, { economy: "industrial", bodies: 2 }] : [],
		inhabited_within_15_ly: 3, nearest_inhabited: inhabited(6, 8.31), supply_hub: index === 3 ? null : inhabited(7, 12.8), power_support: inhabited(6, 8.31),
		claim_station: index === 3 ? null : { id: "3700000002", name: "Merrin Hub", faction: "Velloran Cooperative", allegiance: "empire", arrival_ls: 1299, docked_at: ago(6), largest_pad: "medium", distance_ly: 8.31, system: inhabited(6, 0) },
		warnings: index === 1 ? [{ kind: "colonization_beacon", name: null, seen_at: ago(40) }] : index === 2 ? [{ kind: "unknown_population", name: null, seen_at: null }] : index === 3 ? [{ kind: "construction_site", name: "Orbital Construction Site: Tamsin Relay", seen_at: ago(130) }] : index === 4 ? [{ kind: "unknown_station", name: "Merrin Landing", seen_at: ago(12) }] : [],
		...index === 5 && { details_missing: true, warnings: undefined, scan: undefined, bodies: undefined, claim_station: null, rings: undefined, port_economies: undefined, refinery_world: undefined },
	};
};

/** One of every kind, two of them in one system. The last ones are old. */
const opportunity = (index: number) => {
	const us = { type: "power", name: "aisling_duval" }, them = { type: "power", name: "archon_delaine" };
	const [ours, theirs] = [{ type: "faction", name: "Velloran Cooperative" }, { type: "faction", name: "Free Haulers of Osk" }];
	const standing = (faction: string, influence_percent: number, change_in_a_week: number | null) => ({ faction, influence_percent, change_in_a_week });
	const actions = { reinforce: ["exploration_data", "bounties", "power_commodities", "rare_goods", "support_missions"], work: ["missions", "exploration_data", "bounties", "trade"] };
	const some = [
		{ kind: "conflict", helps: [ours], hinders: [theirs], certainty: "reported", actions: ["conflict_zones", "combat_missions", "combat_bonds"], why: { conflict: "civil_war", status: "active", is_about_control: true, work_for: { faction: ours.name, days_won: 2, stake: "Merrin Hub" }, against: { faction: theirs.name, days_won: 3, stake: null } } },
		{ kind: "hold_system", helps: [us], hinders: [], certainty: "likely", actions: actions.reinforce, power: us.name, why: { power: us.name, state: "fortified", next_state: "exploited", progress_percent: -1.4, control_points: 9_100, is_below: true, reinforcement: 4_120, undermining: 31_850 } },
		{ kind: "undermine_system", helps: [], hinders: [them], certainty: "possible", actions: ["power_commodities", "cheap_goods", "support_missions", "holoscreens", "power_ships"], power: them.name, why: { power: them.name, state: "exploited", next_state: "unoccupied", progress_percent: 5, control_points: 17_500, is_below: false, reinforcement: null, undermining: null } },
		{ kind: "raise_system", helps: [us], hinders: [], certainty: "possible", actions: actions.reinforce, power: us.name, why: { power: us.name, state: "exploited", next_state: "fortified", progress_percent: 93, control_points: 24_500, is_below: false, reinforcement: 18_000, undermining: 0 } },
		{ kind: "acquire_system", helps: [us], hinders: [them], certainty: "likely", actions: ["power_conflict_zones", "bounties", "rare_goods", "trade_from_support", "support_missions"], why: { power: us.name, progress_percent: 35, control_points: 78_000, is_contested: true, contenders: [{ power: them.name, progress_percent: 50, control_points: 60_000 }, { power: us.name, progress_percent: 35, control_points: 42_000 }], supported_from: { address: "7207301546733", name: "Hiluwa", state: "fortified", distance_ly: 15.2 } } },
		{ kind: "control", helps: [ours], hinders: [], certainty: "possible", actions: actions.work, why: { controller: standing("Osk Tarrin Crimson Drive", 31.4, -2.2), challenger: standing(ours.name, 28.9, 6.1), work_for: ours.name, against: "Osk Tarrin Crimson Drive" } },
		{ kind: "retreat", helps: [ours], hinders: [], certainty: "reported", actions: actions.work, why: { ...standing(ours.name, 2.1, null), state: "pending" } },
		{ kind: "expansion", helps: [], hinders: [theirs], certainty: "possible", actions: actions.work, why: { ...standing(theirs.name, 71.2, 3.4), state: null } },
	][index]!;
	const isOld = index > 5;
	return { ...place(index === 5 ? 0 : index), distance_ly: 9.7 * (index + 1), population: [3_270_500_000, 1_840_000, 12_400, 860, 77_000, 3_270_500_000, null, 41_000][index], score: 95 - 6 * index, outdated: isOld, reported_at: ago(isOld ? index : .03 * (index + 1)), ...some };
};

const classes = ["rocky", "high_metal_content", "earth_like", "icy", "water_world", "rocky_ice", "ammonia_world", "metal_rich"];
const labels = ["A 3 a", "2", "B 4", "7 c", "1", "5 b", "C 1", "A 1"];
const bodyRow = (index: number) => ({
	system: place(index), distance_ly: 5.37 * index, body_id: index + 3, name: index === 5 ? null : `${names[index]} ${labels[index]}`, class: classes[index], landable: index === 6 ? null : ![2, 4].includes(index),
	arrival_ls: [418.6, 262, 1840, 96_300, 512, 2205, 88, 14.2][index], gravity_g: [.14, 1.12, .94, .08, 1.31, .22, null, .41][index], atmosphere: ["thin_carbon_dioxide", "none", "earth_like", "thin_ammonia", null, "none", null, "none"][index],
	terraforming: index === 1 || index === 4 ? "terraformable" : "none", value_cr: [1_204_300, 2_870_000, 3_655_000, 1_020_000, 2_910_000, 1_050_000, 1_730_000, 1_100_000][index],
	signals: [{ name: "biological", count: 1 + index % 5, ring: null }, ...index % 3 ? [{ name: "stratum", count: null, ring: null }, { name: "bacterium", count: null, ring: null }] : []],
	claims: { observed_at: ago(index * 5 + 1) }, scanned_at: ago(index * 5 + 1), signals_at: ago(index * 5 + 1), genera_at: index % 3 ? ago(index * 5) : null,
});
const vein = (index: number) => ({
	...bodyRow(index), class: "rocky", landable: true, farming: {
		method: index === 3 ? null : { collect: "Crystalline Fragments", at: "geological sites" }, geological_sites: (["reported", "reported", "unknown", "none_reported"] as const)[index % 4], geological_signals: index % 4 < 2 ? 3 + index : null,
		surface_percent: 4.4 - index * .5, pool_share_percent: index === 3 ? null : 38.5 - index * 4, competing_materials: index === 3 ? null : index % 2 ? [] : [{ name: "zinc", surface_percent: 5.8 }, { name: "tin", surface_percent: 1.6 }],
		reasons: index % 4 < 2 ? [`${3 + index} geological signals reported.`, "Few other materials come from the same source."] : ["Nobody has reported a signal scan, so there may be no sites."],
	},
});
const mined = (index: number, mineral: string) => ({
	...bodyRow(index), class: "gas_giant_class_1", landable: false, rings: [{ ordinal: 1, name: `${names[index]} ${labels[index]} A Ring`, class: "metallic", signals_at: ago(20 + 9 * index) }, { ordinal: 2, name: `${names[index]} ${labels[index]} B Ring`, class: "icy", signals_at: ago(400) }],
	signals: [{ name: mineral, count: index === 3 ? null : 1 + index % 3, ring: 1 }, ...index % 2 ? [{ name: mineral, count: 1, ring: 2 }] : []],
});
const guide = { title: "A field guide to brain trees", url: "https://example.test/guide", published: "2025-03-14", game_version: "4.0" };
const farming = {
	ranking: "Bodies with reported geological signals come first, then those with the largest estimated share.",
	method: { name: "Crystalline Fragments", found_at: "geological sites", rule: "Shoot the needle crystals and collect what falls.", caveats: ["The share is an estimate from the materials of the body."], sources: [guide] },
	documented_farms: [{ evidence: "documented_farm", system_address: "7207301546734", position_ly: [452, -20, 1950], distance_ly: 61.7, farm: {
		material: "selenium", system: "Praxis 41", body: "Praxis 41 2 a", coordinates: [-12.6, 88.1], landmark: "a crater with a dark rim", headings: null, method: "Brain tree patch", also_drops: ["arsenic", "zinc"], reported_yield: "About 90 selenium in an hour", source: guide,
	} }],
};

const center_context = { kind: "last_confirmed_commander", transport_gap: false, location: { system_name: "Velloran Reach", observation: { observed_at: ago(.12) } } };
const limitations = ["Only stations that players visited while they shared their data are known.", "Prices change after every report."];

/** The answer to a search, or undefined if it is not one. "Tea" is too much for the server, and nobody sells "Tritium". "Steel" and a far "Tritium" take too long. */
export function answerSearch(pathname: string, body: Record<string, unknown>): { status: number; body: unknown } | undefined {
	const search = pathname.match(/^\/v1\/dashboard\/search\/galaxy\/([a-z]+)$/)?.[1];
	const filter = (body.filter ?? {}) as Record<string, any>;
	const ok = (row: (index: number) => object, most = 8, rest: object = {}) => ({ status: 200, body: { rows: Array.from({ length: most }, (_, index) => row(index)), search_complete: true, searched_radius_ly: 100, center_context, limitations, ...rest } });
	switch (search) {
		case "terms": return { status: 200, body: { terms: body.vocabulary === "module" ? ["Fuel Scoop", "Fuel Tank", "Repair Limpet Controller"] : body.vocabulary === "ship" ? ["Python", "Type-9 Heavy"] : ["Gold", "Palladium", "Selenium", "Silver", "Steel", "Tea", "Tritium"] } };
		case "names": return { status: 200, body: {
			stations: ports.map(([name, type], index) => ({ id: station(index).id, name, type, system: place(index), updated_at: ago(index + 1) })).filter(({ name }) => name.toLowerCase().startsWith(String(body.prefix).toLowerCase())), bodies: [], search_complete: true,
		} };
		case "markets": return filter.commodity === "Tea" ? { status: 503, body: { error: "galaxy_query_busy" } } : filter.commodity === "Tritium" ? ok(market, 0, Number(body.radius_ly) > 100 ? { search_complete: false, searched_radius_ly: Number(body.radius_ly) > 10_000 ? 0 : 482.96, continuation: { unavailable: "data_changed" } } : {}) :
			filter.commodity === "Steel" ? ok(market, 3, { search_complete: false, searched_radius_ly: 41.3, continuation: { token: "preview", expires_in_seconds: 600, requests_left: 14 } }) : ok(market);
		case "continue": return ok(market);
		case "stations": return filter.min_pad === "large" ? ok(index => station([0, 2, 3, 6, 7][index]!), 5) : ok(station);
		case "systems": return filter.survey || filter.faction || filter.claim_faction ? ok(claim, 6) : ok(system);
		case "colonies": return Number(body.radius_ly) > 1_000 ? ok(colony, 3, { search_complete: false, searched_radius_ly: 211.7 }) : ok(colony, 6);
		case "opportunities": {
			const known = { looked_at: { systems: 412, without_report: 37, outdated: 58 }, powerplay_cycle: { started_at: ago(4.3), ends_at: ago(-2.7) } };
			if (Number(body.radius_ly) > 1_000) return ok(opportunity, 5, { ...known, search_complete: false, searched_radius_ly: 41.3, powers_radius_ly: 482.9, factions_radius_ly: 41.3 });
			return filter.support?.factions?.includes("Nobody") ? ok(opportunity, 0, known) : ok(opportunity, 8, known);
		}
		case "bodies": return ok(filter.signals && filter.signals[0].name !== "biological" ? index => mined(index, filter.signals[0].name) : bodyRow);
		case "materials": return ok(vein, 6, farming);
		default: return undefined;
	}
}

const deepSearch = (index: number, fields: object) => ({
	id: String(index).repeat(32), kind: "markets", commander: "vesper", view: { mode: "commodities", commodity: "Steel", side: "sell", radius_ly: 1000, quantity: 720 * index }, state: "stopped", reason: null, problem: null, ahead_in_queue: null,
	created_at: ago(index * .8), finished_at: ago(index * .8 - .01), expires_at: ago(index * .8 - 7), data_at: ago(index * .8), worked_seconds: 212.4, most_seconds: 600, radius_ly: 1000, searched_radius_ly: 482.96, rows: 5, can_resume: false, ...fields,
});
/** The background searches of an administrator, in every state. */
const deepSearches = [
	deepSearch(1, { state: "running", created_at: ago(.002), finished_at: null, expires_at: null }),
	deepSearch(2, { state: "queued", created_at: ago(.001), finished_at: null, expires_at: null, data_at: null, searched_radius_ly: 0, rows: 0, ahead_in_queue: 0 }),
	deepSearch(3, { state: "complete", searched_radius_ly: 1000, rows: 8 }),
	deepSearch(4, { reason: "canceled", can_resume: true }),
	deepSearch(5, { reason: "data_changed" }),
	deepSearch(6, { reason: "time_limit", searched_radius_ly: 0, rows: 0 }),
];

/** The answer to a request about background searches. */
export function answerDeepSearch(pathname: string, method: string): { status: number; body: unknown } | undefined {
	const path = "/v1/dashboard/deep-searches";
	if (pathname === path && method === "GET") return { status: 200, body: { status: "available", searches: deepSearches, limits: { at_once: 1, queue: 5, searches: 20, work_seconds: 600, resume_seconds: 600, keep_days: 7 } } };
	const search = pathname === path ? deepSearches[1] : deepSearches.find(({ id }) => pathname.startsWith(`${path}/${id}`));
	return search && { status: 200, body: { ...search, answer: { rows: Array.from({ length: search.rows }, (_, index) => market(index)), search_complete: search.state === "complete", searched_radius_ly: search.searched_radius_ly } } };
}

const outdated = `(() => { const box = document.querySelector('[name="radius_ly"]'); Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(box, "40"); box.dispatchEvent(new Event("input", { bubbles: true })); })()`;
/** Opens the search bar with a text, and with some filters if `filters` says so. */
export const find = (text: string, filters = false) => `(async () => {
	const wait = async selector => { for (let tries = 0; tries < 50; tries++) { await new Promise(done => setTimeout(done, 40)); if (!selector || document.querySelector(selector)) return; } };
	const box = document.querySelector(".find input");
	const set = (field, value) => { Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), "value").set.call(field, value); field.dispatchEvent(new Event(field.tagName === "SELECT" ? "change" : "input", { bubbles: true })); };
	box.focus(); set(box, ${JSON.stringify(text)});
	if (!${filters}) return;
	document.querySelector(".find-filters").click(); await wait(".find-category select");
	set(document.querySelector(".find-category select"), "stations"); await wait(".find-form .search-options input");
	document.querySelectorAll(".find-form .search-options input")[4].click(); await wait();
	set(document.querySelector('.find-form [name="radius_ly"]'), "30"); await wait();
})()`;
/** Presses one after the other, once each is there. */
const press = (...selectors: string[]) => `(async () => { for (const selector of ${JSON.stringify(selectors)}) for (let tries = 0; tries < 50; tries++) {
	const button = document.querySelector(selector);
	if (button) { button.click(); await new Promise(done => setTimeout(done, 150)); break; }
	await new Promise(done => setTimeout(done, 40));
} })()`;
export const searchPages = [
	{ name: "find-shortcuts", path: "/search", act: find("selenium") },
	{ name: "find-filters", path: "/search", act: find("", true) },
	{ name: "find-map", path: "/explorer", act: find("repair") },
	{ name: "search", path: "/search" },
	{ name: "search-buy", path: "/search?mode=commodities&commodity=Gold" },
	{ name: "search-sell", path: "/search?mode=commodities&commodity=Gold&side=sell&quantity=720&min_pad=large&max_age_days=30" },
	{ name: "search-edited", path: "/search?mode=commodities&commodity=Gold", act: outdated },
	{ name: "search-partial", path: "/search?mode=commodities&commodity=Steel" },
	{ name: "search-partial-best", path: "/search?mode=commodities&commodity=Steel&side=sell&radius_ly=10000", act: `(async () => { for (const chip of document.querySelectorAll(".search-recovery [aria-pressed]")) { chip.click(); await new Promise(done => setTimeout(done, 40)); } })()` },
	{ name: "search-partial-none", path: "/search?mode=commodities&commodity=Tritium&radius_ly=10000" },
	{ name: "search-deep", path: "/search?mode=commodities&commodity=Steel&side=sell", act: `[...document.querySelectorAll(".search-deep button")].filter(button => button.textContent === "Show results")[1]?.click()` },
	{ name: "search-uncovered", path: "/search?mode=commodities&commodity=Tritium&side=sell&radius_ly=20000" },
	{ name: "search-none", path: "/search?mode=commodities&commodity=Tritium" },
	{ name: "search-failed", path: "/search?mode=commodities&commodity=Tea" },
	{ name: "search-invalid", path: "/search?mode=commodities&commodity=Gold&radius_ly=-5&max_age_days=soon" },
	{ name: "search-stations", path: "/search?mode=stations&services=Refuel,Repair" },
	{ name: "search-systems", path: "/search?mode=systems&min_population=1" },
	{ name: "search-factions", path: "/search?mode=systems&survey=overview&faction=Velloran+Cooperative" },
	{ name: "search-colonies", path: "/search?mode=colonies", act: press(".search-card details:nth-of-type(1) summary", ".search-card details:nth-of-type(2) summary", ".search-card details:nth-of-type(3) summary") },
	// An old link, which used to be a search for systems.
	{ name: "search-colonies-moved", path: "/search?mode=systems&survey=overview&colonizable=true&max_population=0&rocky=true&claim_faction=Velloran+Cooperative&radius_ly=2000" },
	{ name: "search-politics-form", path: "/search?mode=politics", act: press(".search-submit") },
	{ name: "search-politics", path: "/search?mode=politics&support=Aisling+Duval;Velloran+Cooperative;&oppose=Archon+Delaine;Free+Haulers+of+Osk;" },
	{ name: "search-politics-none", path: "/search?mode=politics&support=Nobody;" },
	{ name: "search-politics-partial", path: "/search?mode=politics&support=Zachary+Hudson;Velloran+Cooperative;&oppose=Empire;&radius_ly=5000" },
	{ name: "search-footfall", path: "/search?mode=exploration" },
	{ name: "search-life", path: "/search?mode=exploration&kind=biology" },
	{ name: "search-value", path: "/search?mode=exploration&kind=value" },
	{ name: "search-hotspot", path: "/search?mode=exploration&kind=hotspot&mineral=painite" },
	{ name: "search-farming", path: "/search?mode=farming" },
	...([
		{ name: "visitor-search", path: "/search" },
		{ name: "visitor-refused", path: "/search?mode=commodities&commodity=Gold&radius_ly=500&buy_order=price", act: press(".search-submit") },
		{ name: "visitor-limited", path: "/search?mode=commodities&commodity=Tea", act: press(".search-submit") },
		{ name: "visitor-found", path: "/search?mode=commodities&commodity=Gold&radius_ly=500&buy_order=price", act: press(".search-submit", ".search-found .search-offers button") },
		{ name: "visitor-systems", path: "/search?mode=systems", act: press(".search-offers button", ".search-found [aria-pressed]") },
		{ name: "visitor-farming", path: "/search?mode=farming" },
	]).map(page => ({ ...page, as: "signed-out" as const })),
];

/** What this made-up server offers to visitors, with the defaults written out as the API does. */
const [x, y, z] = place(0).position_ly;
const near = (kind: string, radius_ly: number, limit: number, within_ly: number, filter: object) => ({ kind, request: { center: [x, y, z], radius_ly, limit, filter }, within_ly });
const anyStation = { name: null, types: [], include_carriers: true, surface: null, services: [], modules: [], ships: [], min_pad: null, max_arrival_ls: null };
const gold = { commodity: "Gold", rare: false, side: "buy", min_quantity: 1, price_limit: null, max_market_age_hours: null, order: "distance", station: anyStation };
const offers = [
	near("markets", 40, 20, 100, gold),
	near("markets", 40, 20, 100, { ...gold, side: "sell", station: { ...anyStation, include_carriers: false, min_pad: "large" } }),
	near("systems", 60, 20, 100, { name_prefix: null, min_population: 0, max_population: 0, survey: null, catalog: [], bodies: [] }),
	near("bodies", 50, 20, 25, { classes: [], landable: true, signals: [{ name: "biological", min_count: 3, include_unconfirmed: false }], no_footfall: false, order: "distance" }),
	near("hotspots", 50, 20, 25, { mineral: "platinum" }),
];
const differs = ["radius_ly", "filter.order"];

/** The searches for visitors. "Tea" is over the limit of one visitor, and nothing else runs than what is on offer. */
export function answerPublic(pathname: string, body?: Record<string, any>): { status: number; body: unknown } | undefined {
	if (!body) return pathname === "/v1/public/search" ? { status: 200, body: { status: "available", searches: offers } } : undefined;
	const kind = pathname.slice("/v1/public/search/".length);
	if (body.filter.commodity === "Tea") return { status: 429, body: { error: "public_search_limited", limit: "caller", retry_after_seconds: 40, alternatives: [{ ...offers[0], differs: ["radius_ly", "filter.commodity"] }], all_alternatives: "/v1/public/search" } };
	const isOffer = offers.some(({ request }) => JSON.stringify([request.radius_ly, request.filter]) === JSON.stringify([body.radius_ly, body.filter]));
	if (!isOffer) return { status: 403, body: { error: "public_search_refused", reason: "not_approved", alternatives: [{ ...offers[0], differs }, ...offers.slice(2, 4).map(offer => ({ ...offer, differs: ["kind"] }))], all_alternatives: "/v1/public/search" } };
	const found = answerSearch(`/v1/dashboard/search/galaxy/${kind}`, body);
	return found && { ...found, body: { ...found.body as object, center_context: { kind: "explicit_coordinates", center_ly: body.center } } };
}

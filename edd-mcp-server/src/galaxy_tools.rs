//! Tools for the searches in the typed galaxy tables.
use crate::{Bridge, tools::json_result};
use edd_galaxy_search::{
	Around, BodySearch, CarrierMaterialSearch, ChangeSearch, ColonySearch, GapSearch,
	HistorySearch, HotspotSearch, MarketSearch, MaterialSearch, OpportunitySearch, RouteSearch,
	StationRead, StationSearch, SystemRead, SystemSearch, TourSearch, TradeSearch,
};
use rmcp::{
	ErrorData as McpError, RoleServer, handler::server::wrapper::Parameters, model::CallToolResult,
	schemars, service::RequestContext, tool, tool_router,
};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// A tour takes the server up to 20 seconds.
const TOUR_TIME: Duration = Duration::from_secs(22);

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct TermsArgs {
	/// For example `station_service`.
	vocabulary: String,
}

impl Bridge {
	async fn search_typed(
		&self,
		kind: &str,
		request: &impl Serialize,
		ctx: RequestContext<RoleServer>,
	) -> Result<CallToolResult, McpError> {
		let search = async {
			self.post_search(kind, &serde_json::to_value(request)?)
				.await
		};
		Self::unless_cancelled(ctx, search).await
	}

	async fn unless_cancelled(
		ctx: RequestContext<RoleServer>,
		operation: impl Future<Output = anyhow::Result<serde_json::Value>>,
	) -> Result<CallToolResult, McpError> {
		json_result(tokio::select! {
			() = ctx.ct.cancelled() => Err(anyhow::anyhow!("request cancelled")),
			result = operation => result,
		})
	}
}

#[tool_router(router = galaxy_router, vis = "pub(crate)")]
impl Bridge {
	#[tool(
		description = "Find the nearest systems that match every filter: the start of the name (name_prefix, at any distance unless radius_ly is given), population, number of bodies, how long ago anybody reported from there (max_age_hours, min_age_hours), allegiance, government, economy, security, power and its state, class of the arrival star, a minor faction with its influence, states of factions, active wars and elections, signal sources (resource sites, navigation beacons, conflict zones, tourist beacons, titans), bodies that the system must have, or colonizable for uninhabited systems within reach of an inhabited one. departure_faction requires a different inhabited system controlled by that faction strictly under 15 ly away and returns its distance and factions_at. departure_power requires control at that same origin. claim_faction and claim_allegiance require a matching station with a reported colonisation contact there, even if a different faction controls the system. Returns departure.claim_station. For populated acquisition leads combine min_population=1, power_states=[unoccupied] and acquisition_power. survey=overview includes classified planets even with unknown footfall history. acquisition_power checks a separate Fortified (20 ly) or Stronghold (30 ly) support system. Combine with colonizable for prospective claims. A landable rocky world is only a lead for surface Refinery construction, not proof of available slots. For exploration, survey=scanned_only requires complete reported counts and explicit negative mapping and relevant footfall flags. no_activity_reported also allows missing data. footfall finds pockets of potential first footfalls even in partly mapped systems. The 30 ly totals only cover returned rows including the center, and value_cr is a partial scan and map estimate excluding bonuses. To find where a survey can add the most to the public catalog, list any of these in catalog: undated (nobody reported being there; route_only marks systems known only from plotted routes), no_total (no reported number of bodies), missing_bodies (the reported total is above the cataloged stars, planets and moons). zero_total, count_matches and inconsistent (more cataloged than reported) are the other states. Each result then has catalog with state, reported_total, cataloged, gap (null unless bodies are missing), no_record_at_least, lacking_detail for known bodies without a class or scan, unknown_kind, scan ages, and reported unmapped and no-footfall leads. A honk supplies a total, FSS scans identify bodies, and mapping is a separate opportunity. None of these states means unvisited or guarantees a discovery, and they say nothing about the commander's own scans, which get_system_survey has. Start from near_system, center [x,y,z] in light-years, or the last confirmed commander location. search_complete false means that the time was up: the rows only cover searched_radius_ly, the rest is unknown, and no rows then does not mean none. Unknown values are null and match no filter. IDs are decimal strings. Public reports, partial and of different ages: no match is not evidence of absence.",
		annotations(
			read_only_hint = true,
			destructive_hint = false,
			idempotent_hint = true,
			open_world_hint = false
		)
	)]
	async fn galaxy_systems(
		&self,
		Parameters(args): Parameters<Around<SystemSearch>>,
		ctx: RequestContext<RoleServer>,
	) -> Result<CallToolResult, McpError> {
		self.search_typed("systems", &args, ctx).await
	}

	#[tool(
		description = "Find stars, planets and moons by class, landing, atmosphere, volcanism, terraforming, gravity, temperature, mass, size, distance from the arrival star, share of surface materials, biological and geological signals, genera, ring class, reserve level, mineral hotspots, estimated value, age of the report, or no reported footfall. Nearest first, or with filter.order ranked by value, the first material, the first signal or gravity: for the most valuable water worlds use classes [water_world] and order value. scanned_at is the time of the scan, signals_at that of the surface signals, and each of the rings has a signals_at for its hotspots. value_cr estimates credits for scanning and mapping a body that others have already discovered and mapped; only bodies above 300,000 have one, so min_value_cr 0 finds all of those. A genus matches only where a surface scan reported it; include_unconfirmed adds bodies with biological signals and unreported genera, which may not have it. A genus does not establish a species or value. hide_completed (opt-in) leaves out bodies where this commander's own ScanOrganic Analyse journal events, sold or not, cover every genus that surface scans list; bodies with no listed genus stay in, the cut is made before the nearest are taken, and analyzed_genera_reports gives the coverage of those analyses (analyses_may_be_missing means some bodies may still show). no_footfall goes by what one scan reported at claims.observed_at, which is no proof that nobody has landed: call it no footfall reported, with its age. Start from near_system, center [x,y,z] in light-years, or the last confirmed commander location. search_complete false means that the time was up: the rows only cover searched_radius_ly, the rest is unknown, and no rows then does not mean none. Unknown values are null and match no filter. IDs are decimal strings. Public reports, partial and of different ages: no match is not evidence of absence.",
		annotations(
			read_only_hint = true,
			destructive_hint = false,
			idempotent_hint = true,
			open_world_hint = false
		)
	)]
	async fn galaxy_bodies(
		&self,
		Parameters(args): Parameters<Around<BodySearch>>,
		ctx: RequestContext<RoleServer>,
	) -> Result<CallToolResult, McpError> {
		self.search_typed("bodies", &args, ctx).await
	}

	#[tool(
		description = "Find the nearest stations, settlements and carriers by name, type, surface, services (for example repair, technology_broker, interstellar_factors, black_market; reported at docked_at), material trader kind, modules, ships, pad size, allegiance, government, economy, owning minor faction, distance from the arrival star and age. A technology_broker service says nothing about the kind of broker. Only this commander's own TechnologyBroker journal events (written when they unlock something) report it: rows carry technology_broker with type, status (verified, unknown, stale or conflicting), contradicted (an older report named the other kind), observed_at, age_hours when known, evidence and observed_unlocks, and technology_broker_reports gives their coverage. technology_broker_type (guardian or human) keeps only brokers verified that way within radius_ly, selected before the nearest are taken; other brokers are unknown, not absent, so search services [technology_broker] and check the catalog in game. max_age_hours does not age these reports; max_broker_evidence_age_hours (not negative) does. In markets, trades and hotspots, station.technology_broker_type gives rows a short technology_broker (type, status, observed_at, age_hours when known, contradicted); ask galaxy_stations for the evidence. observed_unlocks says what was unlocked, not what the broker or Outfitting offers now. Carriers count only with include_carriers, or when asked for by type or name, and can be elsewhere by now. Start from near_system, center [x,y,z] in light-years, or the last confirmed commander location. search_complete false means that the time was up: the rows only cover searched_radius_ly, the rest is unknown, and no rows then does not mean none. Unknown values are null and match no filter. IDs are decimal strings. Public reports, partial and of different ages: no match is not evidence of absence.",
		annotations(
			read_only_hint = true,
			destructive_hint = false,
			idempotent_hint = true,
			open_world_hint = false
		)
	)]
	async fn galaxy_stations(
		&self,
		Parameters(args): Parameters<Around<StationSearch>>,
		ctx: RequestContext<RoleServer>,
	) -> Result<CallToolResult, McpError> {
		self.search_typed("stations", &args, ctx).await
	}

	#[tool(
		description = "Find where to buy or sell a commodity, best price first or nearest first, with least supply or demand, a price limit, the age of the market, and any filter for the station. filter.side is what the player does, and buy if left out. For a question such as where can I sell platinum, set side to sell: the rows are stations that want it, with sell_price and demand of at least 1 t. Set rare to find who sells rare goods, and station.types to fleet_carrier for carriers that trade. With station.technology_broker_type, rows carry a short technology_broker (type, status, observed_at, age_hours when known, contradicted); galaxy_stations has the evidence. Prices and quantities are as of market_at and change. Start from near_system, center [x,y,z] in light-years, or the last confirmed commander location. search_complete false means that the time was up: the rows only cover searched_radius_ly, the rest is unknown, and no rows then does not mean none. Unknown values are null and match no filter. IDs are decimal strings. Public reports, partial and of different ages: no match is not evidence of absence.",
		annotations(
			read_only_hint = true,
			destructive_hint = false,
			idempotent_hint = true,
			open_world_hint = false
		)
	)]
	async fn galaxy_markets(
		&self,
		Parameters(args): Parameters<Around<MarketSearch>>,
		ctx: RequestContext<RoleServer>,
	) -> Result<CallToolResult, McpError> {
		self.search_typed("markets", &args, ctx).await
	}

	#[tool(
		description = "Find pairs of stations with the highest profit for a ton there and back, computed from the nearest 1500 markets. Filters: longest hop, cargo, age of the markets, and any filter for the stations. With station.technology_broker_type, each station in a pair carries a technology_broker summary including contradicted. Use galaxy_stations for evidence. Start from near_system, center [x,y,z] in light-years, or the last confirmed commander location. search_complete false means that the time was up: the rows only cover searched_radius_ly, the rest is unknown, and no rows then does not mean none. Unknown values are null and match no filter. IDs are decimal strings. Public reports, partial and of different ages: no match is not evidence of absence.",
		annotations(
			read_only_hint = true,
			destructive_hint = false,
			idempotent_hint = true,
			open_world_hint = false
		)
	)]
	async fn galaxy_trades(
		&self,
		Parameters(args): Parameters<Around<TradeSearch>>,
		ctx: RequestContext<RoleServer>,
	) -> Result<CallToolResult, McpError> {
		self.search_typed("trades", &args, ctx).await
	}

	#[tool(
		description = "Find the nearest ring hotspots of a mineral by count, ring class and reserve level, together with the best prices for it in the same radius. With filter.sell_radius_ly the answer is rings instead: each ring with hotspots of the mineral, its hotspot_count, other_hotspots reported on the same ring (their places within the ring are not known), reserve, ring class, arrival_ls and signal times, ranked by hotspot_count, then other hotspots, then distance, with limit counting rings; and sell, the best sell-side price within sell_radius_ly of the ring's system with demand, distance_ly and age_hours. sell.status is found, no_sell_in_range (searched completely, nobody buys enough), partial (time ran out within the radius) or timeout (no radius covered); sell_coverage counts them. A hotspot count is a signal, not a yield. With station.technology_broker_type, only the market rows carry a technology_broker summary including contradicted. Use galaxy_stations for evidence. Start from near_system, center [x,y,z] in light-years, or the last confirmed commander location. search_complete false means that the time was up: the rows only cover searched_radius_ly, the rest is unknown, and no rows then does not mean none. Unknown values are null and match no filter. IDs are decimal strings. Public reports, partial and of different ages: no match is not evidence of absence.",
		annotations(
			read_only_hint = true,
			destructive_hint = false,
			idempotent_hint = true,
			open_world_hint = false
		)
	)]
	async fn galaxy_hotspots(
		&self,
		Parameters(args): Parameters<Around<HotspotSearch>>,
		ctx: RequestContext<RoleServer>,
	) -> Result<CallToolResult, McpError> {
		self.search_typed("hotspots", &args, ctx).await
	}

	#[tool(
		description = "Find the landable bodies with the most of a raw material, each with the nearest trader that exchanges raw materials. The first material decides the order. With filter.farming true, rows explain candidate ranks and documented_farms lists player reports separately. Check farm_lookup_complete. Selenium uses geological signals and the historical Crystalline Fragments pool share among reported materials, obsolete in Odyssey. Other materials use surface abundance. Set filter.farming_order to distance for nearest first. Composition never gives drops per hour, node density or a guaranteed yield, and a documented farm is a player report that Eddington has not checked. Start from near_system, center [x,y,z] in light-years, or the last confirmed commander location. search_complete false means that the time was up: the rows only cover searched_radius_ly, the rest is unknown, and no rows then does not mean none. Unknown values are null and match no filter. IDs are decimal strings. Public reports, partial and of different ages: no match is not evidence of absence.",
		annotations(
			read_only_hint = true,
			destructive_hint = false,
			idempotent_hint = true,
			open_world_hint = false
		)
	)]
	async fn galaxy_materials(
		&self,
		Parameters(args): Parameters<Around<MaterialSearch>>,
		ctx: RequestContext<RoleServer>,
	) -> Result<CallToolResult, McpError> {
		self.search_typed("materials", &args, ctx).await
	}

	#[tool(
		description = "Find fleet carriers whose bar sells or buys an on-foot material (a component, data item, good or consumable such as aerogel), best price first or nearest first, with least quantity, a price limit and the age of the list. Side buy finds carriers that sell it. Prices and quantities are as of materials_at and change. The place of the carrier is as of placed_at, and it can be elsewhere by now. Start from near_system, center [x,y,z] in light-years, or the last confirmed commander location. search_complete false means that the time was up: the rows only cover searched_radius_ly, the rest is unknown, and no rows then does not mean none. Unknown values are null and match no filter. IDs are decimal strings. Public reports, partial and of different ages: no match is not evidence of absence.",
		annotations(
			read_only_hint = true,
			destructive_hint = false,
			idempotent_hint = true,
			open_world_hint = false
		)
	)]
	async fn galaxy_carrier_materials(
		&self,
		Parameters(args): Parameters<Around<CarrierMaterialSearch>>,
		ctx: RequestContext<RoleServer>,
	) -> Result<CallToolResult, McpError> {
		self.search_typed("carrier-materials", &args, ctx).await
	}

	#[tool(
		description = "Find the nearest inhabited systems where population, influence or prices changed within so many hours, for example since the last visit, with the values before and now. Start from near_system, center [x,y,z] in light-years, or the last confirmed commander location. search_complete false means that the time was up: the rows only cover searched_radius_ly, the rest is unknown, and no rows then does not mean none. Unknown values are null and match no filter. IDs are decimal strings. Public reports, partial and of different ages: no match is not evidence of absence.",
		annotations(
			read_only_hint = true,
			destructive_hint = false,
			idempotent_hint = true,
			open_world_hint = false
		)
	)]
	async fn galaxy_changes(
		&self,
		Parameters(args): Parameters<Around<ChangeSearch>>,
		ctx: RequestContext<RoleServer>,
	) -> Result<CallToolResult, McpError> {
		self.search_typed("changes", &args, ctx).await
	}

	#[tool(
		description = "Rank the systems that could be claimed as a colony: nobody is known to live there, no known station, within 15 light-years of an inhabited one. Each has a total from 0 to 100 and four scores with the reasons and points behind them: supplies (landable rocky and metal-rich worlds, for its own steel, titanium and CMM Composite), room (many landable planets and moons), special (Earth-like and water worlds, terraformables, life, pristine rings, hotspots, black holes, neutron stars) and location (near home_system or the start, near a populous refinery, extraction or industrial system, inhabited neighbors, reach of a power). filter.weights sets how much each score counts, 0 to 10, 5 if left out: raise the one that the player cares about. must_have needs every one of landable_rocky, landable_metal, earth_like, water_world, terraformable, life, pristine_rings, black_hole_or_neutron_star, full_scan; min_landable a number of landable bodies. claim_faction and claim_allegiance require a station with a System Colonisation contact of that owner in reach, departure_faction and departure_power such a station in a system that they control, and acquisition_power the reach of a Fortified system or Stronghold. Points are only given for what was reported, so check scan: with state partial, none or unknown_total a scan could add points, and a low score says little. Even with state complete, life, hotspots and ring reserves can be missing, which other scans report. warnings say what can mean that a system is taken after all: unknown_population, unknown_station (its type was not reported), construction_site (of a claim that has probably ended) and colonization_beacon (of a claim that may have ended). Repeat them with seen_at, their last report. bodies, refinery_world, rings, claim_station, supply_hub and power_support are the facts. port_economies lists which economies the bodies give a port, by the notes of game Update 3; their strength and what a build produces are player research. Free building sites, the orbital site for a primary port, permits that a system needs and claims by others are only visible in the game, so tell the player to check them. Best first over the whole radius. Start from near_system, center [x,y,z] in light-years, or the last confirmed commander location. search_complete false means that the time was up: the rows only cover searched_radius_ly, better ones may be farther, and no rows then does not mean none. Unknown values are null. IDs are decimal strings. Public reports, partial and of different ages: no match is not evidence of absence.",
		annotations(
			read_only_hint = true,
			destructive_hint = false,
			idempotent_hint = true,
			open_world_hint = false
		)
	)]
	async fn galaxy_colonies(
		&self,
		Parameters(args): Parameters<Around<ColonySearch>>,
		ctx: RequestContext<RoleServer>,
	) -> Result<CallToolResult, McpError> {
		self.search_typed("colonies", &args, ctx).await
	}

	#[tool(
		description = "Find where the player can help the Powerplay powers, minor factions and superpowers that they support, or hinder those that they oppose. filter.support and filter.oppose each take powers (such as aisling_duval), factions (names of minor factions) and superpowers (alliance, empire, federation; these count only for conflicts and control). Use only names that the player gave. Each row is one thing to do in one system: kind is hold_system (a supported power's system is below its level, or drops this week at up to twice the pace so far), raise_system (close to the next level, or gets close this week at the pace so far), acquire_system (no power controls it and a supported power reaches it), undermine_system (an opposed power's system is close to dropping, or gets close this week at the pace so far), conflict (a war, civil war or election, active or pending), control (the faction in control is only just ahead), retreat (the game reported it) or expansion. A name counts more than a superpower. No rows are ever about headquarters of powers. helps and hinders say who gains and loses, why has the numbers, and in conflict and control work_for names the faction whose side to take. certainty is reported (the game said so), likely (follows from reported numbers) or possible. actions are what counts there in general, not a list of what is on offer. control_points are what is missing, by sizes that players measured; one is about four merits. undermining has the weekly decay in it, which is no work of players. Merits for a power count only for players pledged to it, so for undermine_system the player acts for their own power. Most urgent first, less a little for the distance. outdated true means that the report is from before the last change, weekly on Thursday at 07:00 UTC for powers and daily for factions: tell the player to look in the game first. looked_at says how many inhabited systems were compared and for how many nobody reported anything, so no rows does not mean nothing to do. Start from near_system, center [x,y,z] in light-years, or the last confirmed commander location. search_complete false means that the time was up: all was compared within searched_radius_ly, powers within powers_radius_ly and factions within factions_radius_ly (null if not asked for), more may be farther, and no rows then does not mean none. Unknown values are null. IDs are decimal strings. Public reports, partial and of different ages.",
		annotations(
			read_only_hint = true,
			destructive_hint = false,
			idempotent_hint = true,
			open_world_hint = false
		)
	)]
	async fn galaxy_opportunities(
		&self,
		Parameters(args): Parameters<Around<OpportunitySearch>>,
		ctx: RequestContext<RoleServer>,
	) -> Result<CallToolResult, McpError> {
		self.search_typed("opportunities", &args, ctx).await
	}

	#[tool(
		description = "Find names to try in the galaxy map of the game: systems that are probably missing in the records, from gaps in the numbers of a boxel (the cube that the end of a generated name spells, such as Wregoe BC-D d12-). If numbers 0, 1, 3 and 5 are known, 2 and 4 are candidates. Give boxel (its name, or the name or address of any system in it) or bounds (low_ly and high_ly corners in light-years from Sol, at most 1280 along each edge), which means every boxel that the box touches, optionally of some size_classes (a is 10 light-years wide, each class doubles, h is 1280). Each boxel has its bounds, the evidence (known_systems, own_names, undated, highest_number) and candidates with number, address, proposed_names and reason. A number is a candidate only after a lookup of its exact address found no record. That proves neither that the system exists nor where it is: say that it is unverified and could be anywhere in the bounds, and let the commander look for the name in the game. Numbers above highest_number and boxels without a known system are unknown, not empty. If continue_at is set, ask again with it and the same request for the next page. Check search_complete. unread lists parts that took too long. For limited_size_classes (g and h), only numbers 0 through 4095 were checked even on the last page. Addresses are decimal strings.",
		annotations(
			read_only_hint = true,
			destructive_hint = false,
			idempotent_hint = true,
			open_world_hint = false
		)
	)]
	async fn galaxy_boxel_gaps(
		&self,
		Parameters(args): Parameters<GapSearch>,
		ctx: RequestContext<RoleServer>,
	) -> Result<CallToolResult, McpError> {
		self.search_typed("boxel-gaps", &args, ctx).await
	}

	#[tool(
		description = "Plot a route for a ship from one system to another, up to 5000 ly in a straight line, with the fewest jumps that the search finds, through systems that somebody reported. rules.jump_range_ly is needed: ask the player for the range with a full tank and the cargo aboard, and don't guess it. Optional rules: first_jump_range_ly, scoopable_every (at least one star that gives fuel in so many jumps, with a full tank at the start), avoid_remnants (no stop at neutron stars and white dwarfs), and neutron_boost (four times the range from neutron stars) or white_dwarf_boost (one and a half times), which damage the drive, so set them only if the player wants that. Without from_system it starts at the last confirmed system of the commander. Each stop has address, name, position, star_class, scoopable (null if the class is unknown), jump_ly from the stop before, boost if one is needed for that jump, and updated_at (null if only plotted routes name the system). is_fewest says whether fewer jumps are ruled out through the reported systems. fewest_possible_jumps is only the straight line. status not_found_in_corridor, out_of_time and read_limit mean that no route was found, never that none exists: many systems are not reported. searched has the corridor in light-years around the straight line that was read, and crowded_cells: the map cells there of which only some systems were read, so with any of those a route through the others is possible. cut_off names the end from which nothing more can be reached under the given rules, so a wider search does not help: the cause can be that systems are missing in the records, but also the range, the fuel rule or avoided stars, so another rule can help. nearest_reached says how far the ship gets. Permits, heat, damage and exact fuel use are not looked at, so let the player check the route in the galaxy map of the game. This is not the route that the player has plotted in the game, which get_current_route has. Addresses are decimal strings.",
		annotations(
			read_only_hint = true,
			destructive_hint = false,
			idempotent_hint = true,
			open_world_hint = false
		)
	)]
	async fn galaxy_route(
		&self,
		Parameters(args): Parameters<RouteSearch>,
		ctx: RequestContext<RoleServer>,
	) -> Result<CallToolResult, McpError> {
		self.search_typed("route", &args, ctx).await
	}

	#[tool(
		description = "Plan a tour for the time that the player has: which systems to visit, in which order, what to do in each, about how long it takes and what it may bring, with the plotted jumps between them. aim=payday takes planets that are worth a scan and a map, keeps a tenth of the time in reserve and ends where the data can be sold (end nowhere_to_sell means that none fits). aim=first_light looks for systems with gaps in the public records, those without any scan on file first, and for planets that a report called untouched. aim=scenic_route goes to to_system with stops at rare stars, living worlds, rings, close pairs and life, different ones and spread along the way, that add at most extra_jumps to the plotted straight way. direct_jumps null means that this way could not be plotted, so never say how many jumps the stops add. payday and first_light need minutes: ask how long the player wants to play. rules are those of galaxy_route, and rules.jump_range_ly is needed: ask for the range with a full tank and cargo, or take it from what the player said, and don't guess it. Without from_system it starts at the last confirmed system of the commander. What the commander scanned, mapped or walked on, sold or not, is left out. To change a plan, send its stops in the order to keep, pinned true for those that must stay, and the addresses in dropped. time, travel and stay are seconds with low, likely and high: give a range, not one number. pace says for each number whether it is from the commander's own journal (is_own) or a guess. credits are estimates, and biological signals are not in them. Being the first is always a chance: that nobody reported a place doesn't mean that nobody was there, so never promise it, and give reported_at. is_plotted false means that some jumps are estimates. is_best_so_far means that a route or the planner was cut short and another plan can be better, and is_search_cut_short that not everything around was looked at. is_full means that the tour has as many stops as it can and much of the time is left: offer to plan the next one from its end. is_history_known false means that the journal could not be read, so places that the commander knows can be in it. is_out_of_range means that no route was found with this range, not that none exists. is_over means that the pinned stops, or the way to to_system, take more than was asked for. This only plans: it starts no expedition and changes nothing in the game. It takes up to 20 seconds, and one is planned at a time (grand_tour_busy: try again shortly). Addresses are decimal strings. Null is unknown.",
		annotations(
			read_only_hint = true,
			destructive_hint = false,
			idempotent_hint = true,
			open_world_hint = false
		)
	)]
	async fn galaxy_grand_tour(
		&self,
		Parameters(args): Parameters<TourSearch>,
		ctx: RequestContext<RoleServer>,
	) -> Result<CallToolResult, McpError> {
		let plan = async {
			let request = serde_json::to_value(&args)?;
			self.post_search_within("grand-tour", &request, TOUR_TIME)
				.await
		};
		Self::unless_cancelled(ctx, plan).await
	}

	#[tool(
		description = "Read up to 100 systems by name or address, for example the stops of a route: society, factions, conflicts, powers and signal sources, and on request its bodies with their rings and its stations, 40 of each at a time: known_bodies and known_stations say how many there are, and offset gives the next ones. A system that nobody reported gives null. If other systems have the same name, same_name lists them with their addresses, so ask for the address. Unknown values are null and match no filter. IDs are decimal strings. Public reports, partial and of different ages: no match is not evidence of absence.",
		annotations(
			read_only_hint = true,
			destructive_hint = false,
			idempotent_hint = true,
			open_world_hint = false
		)
	)]
	async fn galaxy_read_systems(
		&self,
		Parameters(args): Parameters<SystemRead>,
		ctx: RequestContext<RoleServer>,
	) -> Result<CallToolResult, McpError> {
		self.search_typed("read-systems", &args, ctx).await
	}

	#[tool(
		description = "Read one station by its market ID, on request with its whole market, prohibited goods, modules and ships. Unknown values are null and match no filter. IDs are decimal strings. Public reports, partial and of different ages: no match is not evidence of absence.",
		annotations(
			read_only_hint = true,
			destructive_hint = false,
			idempotent_hint = true,
			open_world_hint = false
		)
	)]
	async fn galaxy_read_station(
		&self,
		Parameters(args): Parameters<StationRead>,
		ctx: RequestContext<RoleServer>,
	) -> Result<CallToolResult, McpError> {
		self.search_typed("read-station", &args, ctx).await
	}

	#[tool(
		description = "Read how the population and the influence of factions in a system, or the prices at a station, changed. Each value holds from its time until the next one, and what never changed has no rows. Unknown values are null and match no filter. IDs are decimal strings. Public reports, partial and of different ages: no match is not evidence of absence.",
		annotations(
			read_only_hint = true,
			destructive_hint = false,
			idempotent_hint = true,
			open_world_hint = false
		)
	)]
	async fn galaxy_history(
		&self,
		Parameters(args): Parameters<HistorySearch>,
		ctx: RequestContext<RoleServer>,
	) -> Result<CallToolResult, McpError> {
		self.search_typed("history", &args, ctx).await
	}

	#[tool(
		description = "List the values that a filter knows. Use it to turn a player's word into a value before a search, and ask the player if several fit. The vocabularies are body_class, atmosphere, volcanism, terraforming, reserve, ring_class, body_signal, station_type, station_service, economy, government, allegiance, security, power, power_state, faction_state, conflict_type, system_signal, commodity, module, ship and onfoot_material.",
		annotations(
			read_only_hint = true,
			destructive_hint = false,
			idempotent_hint = true,
			open_world_hint = false
		)
	)]
	async fn galaxy_terms(
		&self,
		Parameters(args): Parameters<TermsArgs>,
		ctx: RequestContext<RoleServer>,
	) -> Result<CallToolResult, McpError> {
		self.search_typed("terms", &args, ctx).await
	}
}

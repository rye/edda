//! Public tool contract shared by the SDK, HTTP process and stdio tests.
use anyhow::{Context, Result, ensure};
use serde_json::Value;

pub(crate) const TOOLS: [&str; 53] = [
	"list_commanders",
	"get_construction_depot",
	"suggest_construction_haul",
	"get_unsold_data",
	"get_owned_ships",
	"get_missions",
	"get_vouchers",
	"get_crime_debts",
	"get_trades",
	"get_system_survey",
	"get_commander_profile",
	"get_wealth_history",
	"get_ranks",
	"get_faction_reputation",
	"get_engineers",
	"get_powerplay",
	"get_community_goals",
	"get_query_performance",
	"get_write_timing",
	"find_route_neutron_stars",
	"get_current_route",
	"list_market_snapshots",
	"diff_market_snapshots",
	"get_game_file",
	"get_commander_context",
	"get_material_inventory",
	"get_body_context",
	"get_exploration_opportunities",
	"wait_for_events",
	"recent_commander_events",
	"nearby_eddn_events",
	"search_bodies",
	"get_system",
	"get_body",
	"get_cache_coverage",
	"galaxy_systems",
	"galaxy_bodies",
	"galaxy_stations",
	"galaxy_markets",
	"galaxy_trades",
	"galaxy_hotspots",
	"galaxy_materials",
	"galaxy_carrier_materials",
	"galaxy_changes",
	"galaxy_colonies",
	"galaxy_opportunities",
	"galaxy_boxel_gaps",
	"galaxy_route",
	"galaxy_grand_tour",
	"galaxy_read_systems",
	"galaxy_read_station",
	"galaxy_history",
	"galaxy_terms",
];

pub(crate) fn validate_discovery(value: &Value) -> Result<()> {
	let tools = value["tools"].as_array().context("MCP tool list missing")?;
	let mut names = tools
		.iter()
		.map(|v| v["name"].as_str().unwrap_or_default())
		.collect::<Vec<_>>();
	names.sort_unstable();
	let mut expected = TOOLS.to_vec();
	expected.sort_unstable();
	ensure!(
		names == expected,
		"MCP tool inventory differs from the expected tool contract"
	);
	for tool in tools {
		let search = tool["name"] == "search_bodies";
		ensure!(
			tool["inputSchema"]["type"] == "object",
			"MCP tool schema is not an object"
		);
		ensure!(
			tool["annotations"]["readOnlyHint"] == !search
				&& tool["annotations"]["idempotentHint"] == !search
				&& tool["annotations"]["destructiveHint"] == false,
			"MCP tool side-effect annotations differ from the current contract"
		);
	}
	Ok(())
}

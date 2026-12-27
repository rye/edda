//! The statements that merge reports into the tables.
//!
//! The reports are first copied into temporary tables with the same columns.
//! The rules are the ones in docs/design/GALAXY-STORAGE.md: a group of facts is
//! replaced only by a newer report with all of it, and other reports fill in
//! what nobody reported. A group's time is set only in a report with all of it.
//!
//! Each statement leaves rows alone that would not change, because PostgreSQL
//! writes a new version of a row on every update.
use crate::rows::{Group, Table};
use std::{fmt::Write, sync::LazyLock};

/// Statements in the order in which they have to run. Each runs only if its
/// table got rows.
pub(crate) static STATEMENTS: LazyLock<Vec<(Table, String)>> = LazyLock::new(|| {
	let mut statements = vec![(Table::Group, NEWER.to_owned())];
	statements.extend(history());
	statements.extend([
		(
			Table::System,
			insert_new(Table::System, "s.x IS NOT NULL", "(address)"),
		),
		(Table::System, update_systems()),
		(
			Table::Body,
			insert_new(Table::Body, "true", "(system_address, body_id)"),
		),
		(Table::Body, update_bodies()),
		(
			Table::Ring,
			insert_new(Table::Ring, "true", "(system_address, body_id, ordinal)"),
		),
		(Table::Ring, update_rings()),
		(
			Table::Station,
			insert_new(Table::Station, "s.x IS NOT NULL", "(id)"),
		),
		(Table::Station, update_stations()),
	]);
	statements.extend(members());
	statements.extend([
		(Table::CarrierMaterial, MATERIALS.to_owned()),
		(Table::BodyClaim, CLAIMS.to_owned()),
		(Table::BodyOrganism, ORGANISMS.to_owned()),
		(Table::CodexEntry, CODEX_ENTRIES.to_owned()),
		(Table::CodexSighting, CODEX_SIGHTINGS.to_owned()),
		(Table::SystemSignal, SIGNALS.to_owned()),
		(Table::Sighting, SIGHTINGS.to_owned()),
		(Table::UnmappedFact, UNMAPPED.to_owned()),
		(Table::System, RELEASE_FOR_SYSTEMS.to_owned()),
		(Table::Station, RELEASE_FOR_STATIONS.to_owned()),
	]);
	statements
});

/// Creates the temporary tables of a connection.
pub(crate) fn create_stages() -> String {
	let mut sql = String::new();
	for table in Table::ALL.into_iter().filter(|table| table.is_stored()) {
		let name = table.name();
		// Unlike `LIKE`, this leaves out constraints.
		let _ = writeln!(
			sql,
			"CREATE TEMPORARY TABLE IF NOT EXISTS stage_{name} ON COMMIT DELETE ROWS
			AS SELECT * FROM galaxy.{name} WITH NO DATA;"
		);
	}
	sql + "CREATE TEMPORARY TABLE IF NOT EXISTS stage_group
			(kind smallint, id bigint, body_id smallint, ring smallint, at timestamptz)
			ON COMMIT DELETE ROWS;
		CREATE TEMPORARY TABLE IF NOT EXISTS stage_sighting
			(system_address bigint, seen_at timestamptz, call_sign text, given_name text)
			ON COMMIT DELETE ROWS;"
}

/// Keeps only the groups that are newer than what is stored. This runs before
/// the stored times change.
const NEWER: &str = "
	DELETE FROM stage_group AS g USING galaxy.system AS t
	WHERE g.kind IN (1, 2, 3) AND t.address = g.id
		AND g.at <= CASE g.kind WHEN 3 THEN t.power_at ELSE t.factions_at END;
	DELETE FROM stage_group AS g USING galaxy.body AS t
	WHERE g.kind IN (4, 5) AND g.ring = 0 AND t.system_address = g.id AND t.body_id = g.body_id
		AND g.at <= CASE g.kind WHEN 4 THEN t.signals_at ELSE t.genera_at END;
	DELETE FROM stage_group AS g USING galaxy.ring AS t
	WHERE g.kind IN (4, 5) AND g.ring > 0 AND t.system_address = g.id AND t.body_id = g.body_id
		AND t.ordinal = g.ring AND g.at <= t.signals_at;
	DELETE FROM stage_group AS g USING galaxy.station AS t
	WHERE g.kind = 6 AND t.id = g.id AND g.at <= t.market_at;";

/// Records changes while the tables still have the old values. The first change
/// of a value also records what it was before, and when that was last reported.
fn history() -> [(Table, String); 3] {
	let society = newer("society_at", "society_source");
	let factions = Group::Factions as i16;
	let market = Group::Market as i16;
	[
		(
			Table::System,
			format!(
				"WITH changed AS (
					SELECT s.address, t.society_at AS old_at, t.population AS old,
						s.society_at AS new_at, s.population AS new
					FROM stage_system AS s JOIN galaxy.system AS t USING (address)
					WHERE {society} AND s.population <> t.population
				)
				INSERT INTO galaxy.population_history (system_address, changed_at, population)
				SELECT address, new_at, new FROM changed
				UNION ALL
				SELECT address, old_at, old FROM changed AS c WHERE old_at IS NOT NULL AND NOT EXISTS (
					SELECT FROM galaxy.population_history AS h WHERE h.system_address = c.address)
				ON CONFLICT DO NOTHING"
			),
		),
		(
			Table::Group,
			format!(
				"WITH changed AS (
					SELECT g.id AS address, faction_id, y.factions_at AS old_at, old, g.at AS new_at, new
					FROM stage_group AS g
					JOIN galaxy.system AS y ON y.address = g.id AND y.factions_at IS NOT NULL
					CROSS JOIN LATERAL (
						-- A faction that is no longer there has no influence.
						SELECT faction_id, t.influence AS old,
							CASE WHEN s.system_address IS NULL THEN 0 ELSE s.influence END AS new
						FROM (SELECT * FROM stage_system_faction WHERE system_address = g.id) AS s
						FULL JOIN (SELECT * FROM galaxy.system_faction WHERE system_address = g.id) AS t
							USING (faction_id)
					) AS f
					WHERE g.kind = {factions} AND new IS DISTINCT FROM old AND new IS NOT NULL
				)
				INSERT INTO galaxy.influence_history (system_address, changed_at, faction_id, influence)
				SELECT address, new_at, faction_id, new FROM changed
				UNION ALL
				SELECT address, old_at, faction_id, old FROM changed AS c
				WHERE old IS NOT NULL AND NOT EXISTS (
					SELECT FROM galaxy.influence_history AS h
					WHERE h.system_address = c.address AND h.faction_id = c.faction_id)
				ON CONFLICT DO NOTHING"
			),
		),
		(
			Table::Market,
			format!(
				"WITH changed AS (
					SELECT s.station_id, s.commodity_id, y.market_at AS old_at, g.at AS new_at,
						t.buy_price AS old_buy, t.sell_price AS old_sell, s.buy_price, s.sell_price
					FROM stage_group AS g
					JOIN galaxy.station AS y ON y.id = g.id
					JOIN stage_market AS s ON s.station_id = g.id
					JOIN galaxy.market AS t USING (station_id, commodity_id)
					WHERE g.kind = {market}
						AND (s.buy_price, s.sell_price) <> (t.buy_price, t.sell_price)
				)
				INSERT INTO galaxy.price_history
					(station_id, changed_at, buy_price, sell_price, commodity_id)
				SELECT station_id, new_at, buy_price, sell_price, commodity_id FROM changed
				UNION ALL
				SELECT station_id, old_at, old_buy, old_sell, commodity_id FROM changed AS c
				WHERE old_at IS NOT NULL AND NOT EXISTS (
					SELECT FROM galaxy.price_history AS h
					WHERE h.station_id = c.station_id AND h.commodity_id = c.commodity_id)
				ON CONFLICT DO NOTHING"
			),
		),
	]
}

fn insert_new(table: Table, condition: &str, key: &str) -> String {
	let name = table.name();
	let columns = table.columns().join(", ");
	format!(
		"INSERT INTO galaxy.{name} ({columns}) SELECT {columns} FROM stage_{name} AS s
		WHERE {condition} ON CONFLICT {key} DO NOTHING"
	)
}

/// Whether the group that `s` reports replaces the one in `t`. Two sources can
/// pass on the same report, so the source decides between equal times.
fn newer(at: &str, source: &str) -> String {
	format!(
		"(s.{at} IS NOT NULL AND (t.{at} IS NULL OR (s.{at}, s.{source}) > (t.{at}, t.{source})))"
	)
}

/// What a column becomes.
enum Rule<'a> {
	/// The newer value if this condition holds, and otherwise the older one. A
	/// value that nobody reported never replaces another.
	Newer(&'a str),
	/// What the report says if this condition holds, even if it says nothing.
	Replace(&'a str),
	Greatest,
	/// The stored value, unless there is none.
	Keep,
	/// This expression.
	Is(&'a str),
}

impl Rule<'_> {
	fn value(&self, column: &str) -> String {
		match self {
			Self::Newer(newer) => format!(
				"CASE WHEN {newer} THEN coalesce(s.{column}, t.{column}) ELSE coalesce(t.{column}, s.{column}) END"
			),
			Self::Replace(newer) => {
				format!("CASE WHEN {newer} THEN s.{column} ELSE t.{column} END")
			}
			Self::Greatest => format!("greatest(t.{column}, s.{column})"),
			Self::Keep => format!("coalesce(t.{column}, s.{column})"),
			Self::Is(value) => (*value).to_owned(),
		}
	}
}

/// Updates the rows that were there, each column by its rule. `conditions` are
/// computed once per row and can be used by the rules as `s.<name>`.
fn update(
	table: Table,
	keys: &[&str],
	conditions: &[(&str, String)],
	rule: impl Fn(&str) -> Rule<'static>,
) -> String {
	let name = table.name();
	let matches = keys
		.iter()
		.map(|key| format!("s.{key} = t.{key}"))
		.collect::<Vec<_>>()
		.join(" AND ");
	let conditions = conditions
		.iter()
		.fold(String::new(), |list, (name, condition)| {
			format!("{list}, {condition} AS {name}")
		});
	// Only merging sets this one.
	let placed_at: &[_] = match table {
		Table::Station => &["placed_at"],
		_ => &[],
	};
	let columns: Vec<_> = table
		.columns()
		.iter()
		.chain(placed_at)
		.filter(|column| !keys.contains(column))
		.collect();
	let set = columns
		.iter()
		.map(|column| format!("{column} = {}", rule(column).value(column)))
		.collect::<Vec<_>>()
		.join(",\n\t");
	let changed = columns
		.iter()
		.map(|column| format!("t.{column} IS DISTINCT FROM {}", rule(column).value(column)))
		.collect::<Vec<_>>()
		.join("\n\tOR ");
	format!(
		"UPDATE galaxy.{name} AS t SET\n\t{set}
		FROM (SELECT s.*{conditions} FROM stage_{name} AS s JOIN galaxy.{name} AS t ON {matches}) AS s
		WHERE {matches} AND (\n\t{changed})"
	)
}

/// A report without a time, such as a plotted route, only fills blanks. Any
/// report with a time is newer than a system that nobody has seen.
fn update_systems() -> String {
	let newest =
		"(s.updated_at IS NOT NULL AND (t.updated_at IS NULL OR s.updated_at > t.updated_at))";
	update(
		Table::System,
		&["address"],
		&[
			("is_newest", newest.into()),
			("new_society", newer("society_at", "society_source")),
			(
				"new_factions",
				"(s.factions_at IS NOT NULL AND (t.factions_at IS NULL OR s.factions_at > t.factions_at))".into(),
			),
			(
				"new_power",
				"(s.power_at IS NOT NULL AND (t.power_at IS NULL OR s.power_at > t.power_at))".into(),
			),
			// A system has either a region or a name, or neither.
			("new_name", format!("({newest} AND s.x IS NOT NULL)")),
		],
		|column| match column {
			"updated_at" | "society_at" | "factions_at" | "power_at" => Rule::Greatest,
			"region" | "name" => Rule::Replace("s.new_name"),
			"x" | "y" | "z" | "body_count" | "non_body_count" => Rule::Newer("s.is_newest"),
			"star_class" => Rule::Keep,
			"controlling_faction" => Rule::Replace("s.new_factions"),
			"power" | "power_state" | "powers" | "power_progress" | "power_reinforcement"
			| "power_undermining" => Rule::Replace("s.new_power"),
			_ => Rule::Newer("s.new_society"),
		},
	)
}

fn update_bodies() -> String {
	update(
		Table::Body,
		&["system_address", "body_id"],
		&[("is_newer", newer("scanned_at", "scan_source"))],
		|column| match column {
			"scanned_at" | "signals_at" | "genera_at" => Rule::Greatest,
			// The body moves, so its place is only worth something together with the
			// time of the same scan. Everything else about an orbit stays as it is.
			"mean_anomaly_deg" => Rule::Is(
				"CASE WHEN s.is_newer THEN s.mean_anomaly_deg
					WHEN t.scanned_at IS NULL THEN coalesce(t.mean_anomaly_deg, s.mean_anomaly_deg)
					ELSE t.mean_anomaly_deg END",
			),
			_ => Rule::Newer("s.is_newer"),
		},
	)
}

/// Rings never change. Some sources round them, and the greater value is as good
/// as the other.
fn update_rings() -> String {
	update(
		Table::Ring,
		&["system_address", "body_id", "ordinal"],
		&[],
		|column| match column {
			"signals_at" | "mass_mt" | "inner_radius_km" | "outer_radius_km" => Rule::Greatest,
			_ => Rule::Keep,
		},
	)
}

/// Codes of station types that are in space.
const IN_SPACE: &str = "1, 2, 3, 4, 5, 6, 7, 8, 9, 15";

/// The game writes `SurfaceStation`, which is 11, for some stations in space too. No
/// station ever lands, so a type in space stays, and also replaces an 11. Only somebody
/// who saw where on the ground it is knows better.
static STATION_KIND: LazyLock<String> = LazyLock::new(|| {
	format!(
		"CASE WHEN coalesce(s.latitude_deg, t.latitude_deg) IS NULL AND s.kind = 11 AND t.kind IN ({IN_SPACE}) THEN t.kind
			WHEN coalesce(s.latitude_deg, t.latitude_deg) IS NULL AND t.kind = 11 AND s.kind IN ({IN_SPACE}) THEN s.kind
			WHEN s.is_newer THEN coalesce(s.kind, t.kind) ELSE coalesce(t.kind, s.kind) END"
	)
});

/// A report without a place, such as a carrier's list of materials, says when the
/// station was seen, but not that it was still in the stored system. So the place
/// has a time of its own.
fn update_stations() -> String {
	let group = |at: &str| format!("(s.{at} IS NOT NULL AND (t.{at} IS NULL OR s.{at} > t.{at}))");
	update(
		Table::Station,
		&["id"],
		&[
			("is_newer", newer("docked_at", "source")),
			(
				"is_placed",
				format!("(s.x IS NOT NULL AND s.updated_at > {PLACED_AT})"),
			),
			("new_market", group("market_at")),
			("new_modules", group("modules_at")),
			("new_ships", group("ships_at")),
			// The body is the old one only as long as the system is.
			(
				"has_moved",
				format!(
					"(s.x IS NOT NULL AND s.updated_at > {PLACED_AT} AND s.system_address <> t.system_address)"
				),
			),
		],
		|column| {
			match column {
			"updated_at" | "docked_at" | "market_at" | "modules_at" | "ships_at" => Rule::Greatest,
			"system_address" | "x" | "y" | "z" => Rule::Newer("s.is_placed"),
			"placed_at" => Rule::Is(
				"nullif(CASE WHEN s.is_placed THEN s.updated_at ELSE coalesce(t.placed_at, t.updated_at) END, greatest(t.updated_at, s.updated_at))",
			),
			"body_id" => Rule::Replace(
				"(s.has_moved OR (t.body_id IS NULL AND s.system_address = t.system_address) OR (s.is_newer AND s.body_id IS NOT NULL))",
			),
			"kind" => Rule::Is(&STATION_KIND),
			// Markets from before this was recorded were reported before a move.
			"market_system" => Rule::Is(
				"CASE WHEN s.new_market THEN s.market_system
					ELSE coalesce(t.market_system,
						CASE WHEN s.has_moved AND t.market_at IS NOT NULL THEN t.system_address END) END",
			),
			"prohibited" => Rule::Newer("s.new_market"),
			"modules" => Rule::Newer("s.new_modules"),
			"ships" => Rule::Newer("s.new_ships"),
			_ => Rule::Newer("s.is_newer"),
		}
		},
	)
}

/// Replaces the members of groups that are newer.
#[expect(clippy::too_many_lines, reason = "half of it is a list")]
fn members() -> Vec<(Table, String)> {
	struct Members {
		table: Table,
		/// Which groups, and how a row of `t` belongs to one.
		group: &'static str,
		key: &'static [&'static str],
		/// More about the rows of `t` and `s` that belong to the group.
		only: &'static str,
	}
	[
		Members {
			table: Table::SystemFaction,
			group: "g.kind = 1 AND t.system_address = g.id",
			key: &["system_address", "faction_id"],
			only: "true",
		},
		Members {
			table: Table::SystemConflict,
			group: "g.kind = 2 AND t.system_address = g.id",
			key: &["system_address", "first_faction", "second_faction"],
			only: "true",
		},
		Members {
			table: Table::SystemPower,
			group: "g.kind = 3 AND t.system_address = g.id",
			key: &["system_address", "power"],
			only: "true",
		},
		Members {
			table: Table::BodySignal,
			group: "g.kind = 4 AND t.system_address = g.id AND t.body_id = g.body_id AND t.ring = g.ring",
			key: &["system_address", "body_id", "ring", "signal"],
			only: "t.count IS NOT NULL",
		},
		Members {
			table: Table::BodySignal,
			group: "g.kind = 5 AND t.system_address = g.id AND t.body_id = g.body_id AND t.ring = g.ring",
			key: &["system_address", "body_id", "ring", "signal"],
			only: "t.count IS NULL",
		},
		Members {
			table: Table::Market,
			group: "g.kind = 6 AND t.station_id = g.id",
			key: &["station_id", "commodity_id"],
			only: "true",
		},
	]
	.into_iter()
	.flat_map(
		|Members {
		     table,
		     group,
		     key,
		     only,
		 }| {
			let name = table.name();
			let columns = table.columns();
			let matches = key
				.iter()
				.map(|key| format!("s.{key} = t.{key}"))
				.collect::<Vec<_>>()
				.join(" AND ");
			let delete = format!(
			"DELETE FROM galaxy.{name} AS t USING stage_group AS g
			WHERE {group} AND {only} AND NOT EXISTS (SELECT FROM stage_{name} AS s WHERE {matches})"
		);
			let values: Vec<_> = columns
				.iter()
				.filter(|column| !key.contains(column))
				.collect();
			let list = |prefix: &str| {
				values
					.iter()
					.map(|column| format!("{prefix}{column}"))
					.collect::<Vec<_>>()
					.join(", ")
			};
			let set = values
				.iter()
				.map(|column| format!("{column} = excluded.{column}"))
				.collect::<Vec<_>>()
				.join(", ");
			// Even a conflict that updates nothing locks the row, which writes its page.
			// So rows that stay the same are left out beforehand.
			let insert = format!(
				"INSERT INTO galaxy.{name} ({all})
			SELECT {from} FROM stage_{name} AS t JOIN stage_group AS g ON {group}
			WHERE {only} AND NOT EXISTS (
				SELECT FROM galaxy.{name} AS s
				WHERE {matches} AND ROW({old}) IS NOT DISTINCT FROM ROW({new})
			)
			ON CONFLICT ({key}) DO UPDATE SET {set}",
				all = columns.join(", "),
				from = columns
					.iter()
					.map(|column| format!("t.{column}"))
					.collect::<Vec<_>>()
					.join(", "),
				key = key.join(", "),
				old = list("s."),
				new = list("t."),
			);
			[(Table::Group, delete), (table, insert)]
		},
	)
	.collect()
}

/// When the place of the station `t` was reported.
const PLACED_AT: &str = "coalesce(t.placed_at, t.updated_at)";

const MATERIALS: &str = "
	INSERT INTO galaxy.carrier_material AS t
		(station_id, observed_at, is_sale, materials, prices, quantities)
	SELECT station_id, observed_at, is_sale, materials, prices, quantities
	FROM stage_carrier_material
	ON CONFLICT (station_id, is_sale) DO UPDATE SET observed_at = excluded.observed_at,
		materials = excluded.materials, prices = excluded.prices, quantities = excluded.quantities
	WHERE excluded.observed_at > t.observed_at";

/// Nobody takes a footfall back, so a later report without it is wrong.
const CLAIMS: &str = "
	INSERT INTO galaxy.body_claim AS t
		(system_address, observed_at, body_id, discovered, mapped, footfall)
	SELECT system_address, observed_at, body_id, discovered, mapped, footfall FROM stage_body_claim
	ON CONFLICT (system_address, body_id) DO UPDATE SET
		observed_at = greatest(t.observed_at, excluded.observed_at),
		discovered = CASE WHEN excluded.observed_at > t.observed_at
			THEN coalesce(excluded.discovered, t.discovered) ELSE coalesce(t.discovered, excluded.discovered) END,
		mapped = CASE WHEN excluded.observed_at > t.observed_at
			THEN coalesce(excluded.mapped, t.mapped) ELSE coalesce(t.mapped, excluded.mapped) END,
		footfall = greatest(t.footfall, excluded.footfall)
	WHERE excluded.observed_at > t.observed_at
		OR (t.discovered IS NULL AND excluded.discovered IS NOT NULL)
		OR (t.mapped IS NULL AND excluded.mapped IS NOT NULL)
		OR greatest(t.footfall, excluded.footfall) IS DISTINCT FROM t.footfall";

const ORGANISMS: &str = "
	INSERT INTO galaxy.body_organism AS t (system_address, first_observed_at, last_observed_at,
		body_id, genus, species, variant)
	SELECT system_address, min(first_observed_at), max(last_observed_at), body_id, max(genus),
		species, max(variant)
	FROM stage_body_organism GROUP BY system_address, body_id, species
	ON CONFLICT (system_address, body_id, species) DO UPDATE SET
		first_observed_at = least(t.first_observed_at, excluded.first_observed_at),
		last_observed_at = greatest(t.last_observed_at, excluded.last_observed_at),
		genus = coalesce(t.genus, excluded.genus),
		variant = coalesce(t.variant, excluded.variant)
	WHERE excluded.first_observed_at < t.first_observed_at
		OR excluded.last_observed_at > t.last_observed_at
		OR (t.genus IS NULL AND excluded.genus IS NOT NULL)
		OR (t.variant IS NULL AND excluded.variant IS NOT NULL)";

const CODEX_ENTRIES: &str = "
	INSERT INTO galaxy.codex_entry AS t (id, name, category, subcategory)
	SELECT id, max(name), max(category), max(subcategory) FROM stage_codex_entry GROUP BY id
	ON CONFLICT (id) DO UPDATE SET name = coalesce(t.name, excluded.name),
		category = coalesce(t.category, excluded.category),
		subcategory = coalesce(t.subcategory, excluded.subcategory)
	WHERE (t.name IS NULL AND excluded.name IS NOT NULL)
		OR (t.category IS NULL AND excluded.category IS NOT NULL)
		OR (t.subcategory IS NULL AND excluded.subcategory IS NOT NULL)";

const CODEX_SIGHTINGS: &str = "
	INSERT INTO galaxy.codex_sighting AS t
		(system_address, entry_id, first_seen_at, last_seen_at, body_id, region)
	SELECT system_address, entry_id, min(first_seen_at), max(last_seen_at), body_id, max(region)
	FROM stage_codex_sighting GROUP BY system_address, entry_id, body_id
	ON CONFLICT (system_address, entry_id, body_id) DO UPDATE SET
		first_seen_at = least(t.first_seen_at, excluded.first_seen_at),
		last_seen_at = greatest(t.last_seen_at, excluded.last_seen_at),
		region = coalesce(t.region, excluded.region)
	WHERE excluded.first_seen_at < t.first_seen_at OR excluded.last_seen_at > t.last_seen_at
		OR (t.region IS NULL AND excluded.region IS NOT NULL)";

/// Marks the held messages whose place came with these reports, in the same
/// transaction. The arrays make the server look up each value in an index. It
/// would guess how to join, because the temporary tables have no statistics.
const RELEASE_FOR_SYSTEMS: &str = "
	UPDATE galaxy.held_message SET is_ready = true WHERE NOT is_ready AND system_address =
		ANY (ARRAY(SELECT address FROM stage_system WHERE x IS NOT NULL));
	UPDATE galaxy.held_message SET is_ready = true WHERE NOT is_ready AND system_name =
		ANY (ARRAY(SELECT lower(name) FROM stage_system WHERE name IS NOT NULL))";

const RELEASE_FOR_STATIONS: &str = "
	UPDATE galaxy.held_message SET is_ready = true WHERE NOT is_ready AND station_id =
		ANY (ARRAY(SELECT id FROM stage_station WHERE x IS NOT NULL))";

/// The same sources are reported with every arrival, so an hour decides whether
/// it is worth a new version of the row.
const SIGNALS: &str = "
	INSERT INTO galaxy.system_signal AS t (system_address, seen_at, kind, count, name)
	SELECT system_address, seen_at, kind, count, name FROM stage_system_signal
	ON CONFLICT (system_address, kind, name) DO UPDATE SET
		seen_at = excluded.seen_at, count = excluded.count
	WHERE excluded.seen_at > t.seen_at AND (excluded.count <> t.count
		OR excluded.seen_at > t.seen_at + interval '1 hour')";

const SIGHTINGS: &str = "
	UPDATE galaxy.station AS t SET
		system_address = s.system_address, x = s.x, y = s.y, z = s.z,
		body_id = CASE WHEN s.system_address = t.system_address THEN t.body_id END,
		updated_at = greatest(t.updated_at, s.seen_at),
		placed_at = nullif(s.seen_at, greatest(t.updated_at, s.seen_at)),
		given_name = coalesce(s.given_name, t.given_name),
		market_system = coalesce(t.market_system,
			CASE WHEN t.market_at IS NOT NULL THEN t.system_address END)
	FROM (
		SELECT DISTINCT ON (call_sign) call_sign, given_name, seen_at, system_address, x, y, z
		FROM stage_sighting JOIN galaxy.system ON address = system_address
		ORDER BY call_sign, seen_at DESC
	) AS s
	WHERE lower(t.name) = lower(s.call_sign) AND s.seen_at > coalesce(t.placed_at, t.updated_at)
		AND (s.system_address <> t.system_address OR s.given_name <> t.given_name
			OR s.seen_at > coalesce(t.placed_at, t.updated_at) + interval '1 hour')";

const UNMAPPED: &str = "
	INSERT INTO galaxy.unmapped_fact AS t (source, observed_at, subject, path, value)
	SELECT DISTINCT ON (path, subject, source) source, observed_at, subject, path, value
	FROM stage_unmapped_fact ORDER BY path, subject, source, observed_at DESC
	ON CONFLICT (path, subject, source) DO UPDATE SET
		observed_at = excluded.observed_at, value = excluded.value
	WHERE excluded.observed_at > t.observed_at AND excluded.value <> t.value";

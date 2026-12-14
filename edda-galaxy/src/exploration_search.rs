//! Nearest bodies worth a visit: valuable to map, with biological signals, or
//! landable with no footfall reported. Read through [`crate::nearest`].
use crate::nearest::{
	EXTENT, Limits, Nearest, Outcome, STATEMENT_TIMEOUT_MS, STOPPED, begin, half_width, response,
	scan, seen_within, timed_out,
};
use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use edda_domain::query::{
	ExplorationKind, ExplorationQuery, ExplorationSort, atmosphere_type, genus_name, genus_symbol,
};
use serde_json::{Value, json};
use sqlx::PgConnection;
use std::time::{Duration, Instant};

const SEARCH: &str = include_str!("exploration_search.sql");
const DETAILS: &str = include_str!("exploration_details.sql");
const SIGNALS: &str = "body_signal";
/// These rows are small and stored near their neighbors, so a batch can be
/// larger than one of systems.
const MAX_BATCH: usize = 500;
/// The same for cutoffs that look up other relations for each body, as a batch
/// that times out is lost.
const MAX_PROBED_BATCH: usize = 200;
/// The statement timeout of the final read of names.
const DETAILS_TIMEOUT_MS: i64 = 1000;

/// Bounds on the work of one search. A search that reaches one returns the
/// exact results within the distance it covered.
#[derive(Debug, Clone, Copy)]
pub struct ExplorationSearchBudget {
	/// Bodies read in nearest-first order.
	pub visits: usize,
	/// Time after which no further batch starts. The last batch can add two
	/// seconds, its statement timeout, and the read of names one more.
	pub time: Duration,
}

impl Default for ExplorationSearchBudget {
	fn default() -> Self {
		Self {
			visits: 1_000_000,
			time: Duration::from_secs(3),
		}
	}
}

/// Whether a body is landable, from its signals or its own report. Reports only
/// ever change from false to true, when a game release opened more bodies.
fn landable(signals: bool) -> String {
	let signal = if signals {
		"(SELECT s.landable FROM edda_galaxy.body_signal s
			WHERE s.system_address=visited.system_address AND s.body_id=visited.body_id::numeric OFFSET 0)"
	} else {
		"NULL::boolean"
	};
	format!(
		"greatest({signal},(SELECT CASE e.data->'isLandable' WHEN 'true' THEN true WHEN 'false' THEN false END
			FROM edda_galaxy.entity e
			WHERE e.world='live' AND e.kind='body' AND e.key=visited.system_address||':'||visited.body_id OFFSET 0))"
	)
}

/// A time in the format of other searches. Year 1 marks an unknown time.
fn clock(column: &str) -> String {
	format!(
		"CASE WHEN {column} BETWEEN '0002-01-01Z' AND '9999-12-31Z'
			THEN to_char({column} AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"000Z\"') END"
	)
}

const VALUE_CUTOFFS: &str = "($8::bigint IS NULL OR est_value_mapped >= $8)
		AND ($9::boolean IS NOT TRUE OR /* landable */)";
const VALUE_FACTS: &str = "'sub_type',sub_type,'terraform_state',terraform_state,
		'est_value_mapped',est_value_mapped,'est_value_unmapped',est_value_unmapped";

/// A supplied count map without a biological entry is an observed zero. The
/// spelling of an atmosphere varies by source.
const BIOLOGY_OBSERVED: &str = "CASE
			WHEN signal_counts->'biological' BETWEEN '0'::jsonb AND '4294967295'::jsonb THEN signal_counts->'biological'
			WHEN jsonb_typeof(signal_counts)='object' AND NOT signal_counts ? 'biological' THEN '0'::jsonb
		END AS biological_count,
		coalesce(genuses,'{}') AS genera,
		replace(replace(lower(atmosphere_type),'sulfur','sulphur'),' rich','-rich') AS atmosphere,
		greatest(counts_at,genuses_at)";
const BIOLOGY_CUTOFFS: &str = "ring_name IS NULL
		AND (cardinality(genera)>0 OR biological_count > '0'::jsonb)
		AND ($8::text IS NULL OR $8=ANY(genera) OR ($9::boolean AND cardinality(genera)=0))
		AND ($10::bigint IS NULL OR biological_count >= to_jsonb($10))
		AND ($11::boolean IS NOT TRUE OR landable)
		AND ($12::float8 IS NULL OR gravity_g BETWEEN 0 AND $12)
		AND ($13::text IS NULL OR atmosphere=$13)";
const BIOLOGY_FACTS: &str = "'sub_type',sub_type,'landable',landable,
		'genuses',to_jsonb(genera),'biological_count',biological_count,
		'genuses_observed_at',CASE WHEN cardinality(genera)>0 THEN /* clock of genuses_at */ END,
		'confirmation',CASE WHEN cardinality(genera)>0 THEN 'dss' ELSE 'fss_only' END,
		'gravity_g',CASE WHEN gravity_g BETWEEN 0 AND 1e6 THEN gravity_g END,
		'atmosphere_type',atmosphere";

/// A report can predate the population of its system. The jsonpath matches only
/// a positive number, as when reports are stored.
const FOOTFALL_CUTOFFS: &str = "(SELECT e.data @? '$.population ? (@ > 0)' FROM edda_galaxy.entity e
			WHERE e.world='live' AND e.kind='system' AND e.key=visited.system_address OFFSET 0) IS NOT TRUE";
const FOOTFALL_FACTS: &str = "'landable',true,'footfall_status','no_footfall_reported'";

struct Source {
	table: &'static str,
	index: &'static str,
	/// Repeats the partial index predicate, so the planner can use the index.
	predicate: &'static str,
	/// Extra columns, ending in the observation time.
	observed: &'static str,
	cutoffs: &'static str,
	facts: &'static str,
	/// Facts that only the final read supplies.
	details: &'static [&'static str],
}

impl Source {
	fn of(kind: ExplorationKind) -> Self {
		match kind {
			ExplorationKind::Value => Self {
				table: "body_value",
				index: "galaxy_body_value_xz",
				predicate: "",
				observed: "observed_at",
				cutoffs: VALUE_CUTOFFS,
				facts: VALUE_FACTS,
				details: &["system_name", "body_name", "landable"],
			},
			ExplorationKind::Biology => Self {
				table: SIGNALS,
				index: "galaxy_body_signal_xz",
				predicate: "",
				observed: BIOLOGY_OBSERVED,
				cutoffs: BIOLOGY_CUTOFFS,
				facts: BIOLOGY_FACTS,
				details: &["system_name", "body_name"],
			},
			ExplorationKind::FirstFootfall => Self {
				table: "body_footfall",
				index: "galaxy_body_footfall_xz",
				predicate: "NOT footfalled AND",
				observed: "observed_at",
				cutoffs: FOOTFALL_CUTOFFS,
				facts: FOOTFALL_FACTS,
				details: &["system_name", "body_name", "sub_type", "system_population"],
			},
		}
	}

	fn sql(&self, signals: bool) -> String {
		SEARCH
			.replace("/* cutoffs */", self.cutoffs)
			.replace("/* landable */", &landable(signals))
			.replace("/* facts */", self.facts)
			.replace("/* clock of seen_at */", &clock("seen_at"))
			.replace("/* clock of genuses_at */", &clock("genuses_at"))
			.replace("/* observed */", self.observed)
			.replace("/* table */", self.table)
			.replace("/* predicate */", self.predicate)
	}
}

/// Binds the shared placeholders, then those of the query's kind.
fn bind<'q>(
	sql: &'q str,
	query: &ExplorationQuery,
	center: [f64; 3],
	now: DateTime<Utc>,
) -> Result<sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments>> {
	let [seen_after, seen_before] = seen_within(query.max_age_seconds, now)?;
	let shared = sqlx::query(sql)
		// Cursor statements are planned for their values on every execution.
		.persistent(false)
		.bind(center[0])
		.bind(center[1])
		.bind(center[2])
		.bind(half_width(query.radius_ly))
		.bind(query.max_arrival_ls)
		.bind(seen_after)
		.bind(seen_before);
	Ok(match query.kind {
		ExplorationKind::Value => shared
			.bind(query.min_value.map(i64::try_from).transpose()?)
			.bind(query.landable_only),
		ExplorationKind::Biology => shared
			.bind(query.genus.as_deref().and_then(genus_symbol))
			.bind(query.include_unconfirmed)
			.bind(query.min_bio_count.map(i64::from))
			.bind(query.landable_only)
			.bind(query.max_gravity_g)
			.bind(query.atmosphere.as_deref().and_then(atmosphere_type)),
		// Every body with a footfall report is landable.
		ExplorationKind::FirstFootfall => shared,
	})
}

/// Checks that this kind's own table can be searched, and returns whether body
/// signals can be read. Other kinds do not depend on either.
async fn installed(db: &mut PgConnection, source: &Source) -> Result<bool> {
	let readable: Vec<bool> = sqlx::query_scalar(
		"SELECT coalesce(pg_catalog.has_table_privilege(to_regclass('edda_galaxy.'||name)::oid,'SELECT'),false)
		 FROM unnest($1::text[]) WITH ORDINALITY AS wanted(name,position) ORDER BY position",
	)
	.bind([source.table, SIGNALS])
	.fetch_all(&mut *db)
	.await?;
	ensure!(
		readable[0],
		"this exploration search requires edda_galaxy.{}; run the galaxy migration and repeat the reader grant",
		source.table
	);
	let indexed: bool = sqlx::query_scalar(
		"SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_index i
		 WHERE i.indexrelid=to_regclass('edda_galaxy.'||$1)
			AND i.indisvalid AND i.indisready AND i.indislive)",
	)
	.bind(source.index)
	.fetch_one(db)
	.await?;
	ensure!(
		indexed,
		"this exploration search requires the {} index",
		source.index
	);
	Ok(readable[1])
}

/// Adds names and the other facts that only an entity row holds.
async fn add_details(
	db: &mut PgConnection,
	source: &Source,
	signals: bool,
	rows: &mut [Value],
) -> Result<()> {
	let column = |field: &str| -> Vec<Option<String>> {
		rows.iter()
			.map(|row| row[field].as_str().map(str::to_owned))
			.collect()
	};
	let (addresses, bodies) = (column("system_address"), column("body_id"));
	let landable = if source.details.contains(&"landable") {
		landable(signals)
	} else {
		"NULL::boolean".into()
	};
	let sql = DETAILS.replace("/* landable */", &landable);
	let mut tx = begin(db, DETAILS_TIMEOUT_MS).await?;
	let details: Vec<Value> = sqlx::query_scalar(&sql)
		.persistent(false)
		.bind(addresses)
		.bind(bodies)
		.fetch_all(&mut *tx)
		.await?;
	tx.rollback().await?;
	for (row, mut detail) in rows.iter_mut().zip(details) {
		for &field in source.details {
			row[field] = detail[field].take();
		}
	}
	Ok(())
}

/// Find the nearest bodies of one kind that satisfy every cutoff.
///
/// # Errors
/// Returns an error if the query or resolved coordinates are invalid, the store
/// uses the tiered layout, the kind's table or index is missing or unreadable,
/// or the database fails or times out before any body was read.
pub async fn find_exploration_target(
	db: &mut PgConnection,
	query: &ExplorationQuery,
	center: [f64; 3],
	budget: ExplorationSearchBudget,
) -> Result<Value> {
	ensure!(
		query.is_valid() && center.iter().all(|n| n.abs() <= EXTENT),
		"invalid exploration query"
	);
	// System and body attributes are projected only into the legacy entity rows.
	ensure!(
		!crate::tiered::enabled(db).await?,
		"exploration search requires the legacy galaxy layout"
	);
	let started = Instant::now();
	let now = Utc::now();
	let source = Source::of(query.kind);
	let signals = installed(db, &source).await?;
	let mut nearest = Nearest::new(center, query.radius_ly, usize::try_from(query.limit)?);
	if query.sort == ExplorationSort::Value {
		nearest = nearest.highest("est_value_mapped");
	}
	let probed = match query.kind {
		ExplorationKind::Value => query.landable_only,
		ExplorationKind::Biology => false,
		ExplorationKind::FirstFootfall => true,
	};
	let limits = Limits {
		visits: budget.visits,
		batch: if probed { MAX_PROBED_BATCH } else { MAX_BATCH },
		started,
		time: budget.time,
		statement_timeout_ms: STATEMENT_TIMEOUT_MS,
	};
	let declare = source.sql(signals);
	let outcome = scan(
		db,
		bind(&declare, query, center, now)?,
		limits,
		&mut nearest,
	)
	.await?;
	let mut rows = nearest.into_rows(outcome, now);
	let mut limitations = Vec::new();
	let (reached, complete) = match outcome {
		Outcome::Complete(reached) => (reached, true),
		Outcome::Partial(reached) => {
			limitations.push(STOPPED);
			(reached, false)
		}
	};
	if let Err(error) = add_details(db, &source, signals, &mut rows).await {
		if !error.downcast_ref::<sqlx::Error>().is_some_and(timed_out) {
			return Err(error);
		}
		for row in &mut rows {
			for &field in source.details {
				row[field] = Value::Null;
			}
		}
		limitations.push("Names and other details could not be read in time, so they are null.");
	}
	for row in &mut rows {
		if let Some(genera) = row["genuses"].as_array() {
			let name = |genus: &Value| genus.as_str().and_then(genus_name);
			// An unlisted genus keeps its codex symbol.
			let names: Vec<Value> = genera
				.iter()
				.map(|genus| name(genus).map_or_else(|| genus.clone(), |name| json!(name)))
				.collect();
			row["genus_names"] = json!(names);
		}
	}
	limitations.extend(caveats(query.kind, signals));
	Ok(response(
		&rows,
		center,
		Some(reached),
		complete,
		&limitations,
	))
}

/// What the results of a kind do not establish.
fn caveats(kind: ExplorationKind, signals: bool) -> Vec<&'static str> {
	let mut caveats = vec![
		"Known bodies only, so an empty result is not evidence of absence. A cutoff excludes bodies where its value is unknown.",
	];
	match kind {
		ExplorationKind::Value => {
			caveats.push(
				"Values are estimates for a body already discovered and mapped by others, without an efficiency bonus. Bodies below the projection's value floor are not stored.",
			);
			if !signals {
				caveats
					.push("Body signals are unavailable, so landable is known for fewer bodies.");
			}
		}
		ExplorationKind::Biology => {
			caveats.push(
				"A genus does not establish a species, variant or value. A body with confirmation fss_only has biological signals, but no surface scan has reported its genera.",
			);
		}
		ExplorationKind::FirstFootfall => {
			caveats.push(
				"Covers only landable bodies reported by recent public scans. No footfall reported is what one scan said at observed_at, not proof that nobody has landed since or before. Systems known to be populated are left out.",
			);
		}
	}
	caveats
}

#[cfg(test)]
mod tests;

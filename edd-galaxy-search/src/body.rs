//! Bodies near a point, with their rings and signals.
use crate::{
	Found, Near, Refused, SearchError,
	analyzed::AnalyzedGenera,
	near::{Best, MIN_SHELL_TIME, Otherwise, Shell, run, walk, walk_or_with_execution},
	refuse, refuse_unless,
	terms::{codes, name_of},
};
use anyhow::Result;
use edd_galaxy_model::{
	report::MATERIALS,
	vocabulary::{
		ATMOSPHERE, BODY_CLASS, BODY_SIGNAL, RESERVE, RING_CLASS, TERRAFORMING, VOLCANISM,
	},
};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, Postgres, QueryBuilder};
use std::{
	fmt::Write,
	sync::Arc,
	time::{Duration, Instant},
};

/// A raw material that the surface of a body must have.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MaterialFilter {
	/// A raw material, for example polonium.
	pub name: String,
	/// Least share of the surface in percent, 0 if left out.
	#[serde(default)]
	pub min_percent: f32,
}

/// Signals, a genus of organisms or hotspots that a body or its rings must have.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct SignalFilter {
	/// A kind of surface signal such as biological or geological, a genus such as
	/// stratum, or a mineral with a hotspot in a ring such as platinum.
	pub name: String,
	/// Fewest signals of it: on the surface, or hotspots in one single ring. A genus has
	/// no count, so leave this out for one.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub min_count: Option<i16>,
	/// For a genus: also bodies with biological signals whose genera nobody has
	/// reported. They may not have this one.
	#[serde(default)]
	pub include_unconfirmed: bool,
}

/// Which bodies come first in the answer. Equal ones come nearest first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Order {
	/// Nearest first.
	#[default]
	Distance,
	/// The most of the first of `materials` first. The filter must name one.
	Material,
	/// The most of the first of `signals` first, on the surface and in all rings
	/// together. The filter must name one.
	Signal,
	/// The highest gravity first.
	Gravity,
	/// The highest `value_cr` first. Bodies without one are left out.
	Value,
}

/// What a body must be like. A filter that is left out accepts everything, and an
/// unknown value satisfies no filter.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct BodySearch {
	/// Any of these classes, for example `earthlike_world`, `water_world`,
	/// `rocky_body` or `neutron_star`.
	pub classes: Vec<String>,
	/// Whether ships can land on it. If left out, both kinds and unknown ones match.
	pub landable: Option<bool>,
	/// Any of these atmospheres, for example none or `thin_ammonia`.
	pub atmospheres: Vec<String>,
	/// Any of these kinds of volcanism.
	pub volcanism: Vec<String>,
	/// Whether there is volcanism of any kind.
	pub volcanic: Option<bool>,
	/// Any of these states, for example terraformable.
	pub terraforming: Vec<String>,
	/// Lowest surface gravity in g, where Earth has 1.
	pub min_gravity_g: Option<f32>,
	/// Highest surface gravity in g, where Earth has 1.
	pub max_gravity_g: Option<f32>,
	/// Lowest surface temperature in kelvin.
	pub min_temperature_k: Option<f32>,
	/// Highest surface temperature in kelvin.
	pub max_temperature_k: Option<f32>,
	/// Lowest mass, in masses of Earth.
	pub min_mass_earths: Option<f32>,
	/// Highest mass, in masses of Earth.
	pub max_mass_earths: Option<f32>,
	/// Smallest radius in kilometers.
	pub min_radius_km: Option<f32>,
	/// Largest radius in kilometers.
	pub max_radius_km: Option<f32>,
	/// Farthest from the arrival star in light-seconds.
	pub max_arrival_ls: Option<f32>,
	/// Every one of these surface materials.
	pub materials: Vec<MaterialFilter>,
	/// Every one of these signals, on the surface or in a ring.
	pub signals: Vec<SignalFilter>,
	/// Has a ring or belt of any of these classes: icy, metallic, `metal_rich` or
	/// rocky. Hotspots asked for in `signals` must then be in such a ring.
	pub ring_classes: Vec<String>,
	/// Any of these reserve levels, for example pristine.
	pub reserves: Vec<String>,
	/// Only landable bodies in systems without known inhabitants where a scan of the
	/// last 180 days said that nobody had walked on them, no scan has said otherwise,
	/// and nobody has reported a sample of an organism.
	pub no_footfall: bool,
	/// Least estimated credits for scanning and mapping the body, if others have
	/// already done both. Bodies for 300,000 or less have no estimate, so 0 finds
	/// all that have one.
	pub min_value_cr: Option<i32>,
	/// Reported within so many hours: what is known about the footfall with
	/// `no_footfall`, the signals with `signals`, both with both, and otherwise the scan.
	pub max_age_hours: Option<i32>,
	/// Nearest first if left out.
	pub order: Order,
	/// Leave out bodies where this commander analyzed every genus that surface
	/// scans list, by their own `ScanOrganic` journal events, sold or not. A body
	/// that lists no genus is never left out. Only the bodies search reads them.
	#[serde(skip_serializing_if = "std::ops::Not::not")]
	pub hide_completed: bool,
}

/// Why `hide_completed` cannot be answered without the analyses.
const NO_ANALYSES: &str =
	"hide_completed needs this commander's analyses of organisms, which only a bodies search reads";

/// A body filter that [`find_bodies`] accepts, made from a [`BodySearch`].
///
/// A [`BodySearch`] can ask to leave out bodies that the commander finished
/// ([`BodySearch::hide_completed`]). That needs the commander's own analyses of
/// organisms, which are not in the catalog. This type makes sure that they were passed
/// in: use [`ResolvedBodySearch::include_all`] for a request without that wish, and
/// [`ResolvedBodySearch::exclude_analyzed`] for one with it. Making one does not use the
/// database.
///
/// ```
/// use edd_galaxy_search::{AnalyzedGenera, BodySearch, ResolvedBodySearch};
/// use std::sync::Arc;
///
/// let plain = ResolvedBodySearch::include_all(&BodySearch::default())?;
/// assert!(plain.analyses().is_none());
///
/// let private = BodySearch { hide_completed: true, ..BodySearch::default() };
/// // Without the analyses, the search would silently show finished bodies.
/// assert!(ResolvedBodySearch::include_all(&private).is_err());
/// // A journal without any analysis is fine.
/// let resolved = ResolvedBodySearch::exclude_analyzed(&private, Arc::new(AnalyzedGenera::default()))?;
/// assert!(resolved.analyses().is_some());
/// # Ok::<(), anyhow::Error>(())
/// ```
///
/// It cannot be made for hiding bodies without the analyses:
///
/// ```compile_fail
/// use edd_galaxy_search::{BodySearch, ResolvedBodySearch};
/// let _ = ResolvedBodySearch::exclude_analyzed(&BodySearch::default());
/// ```
///
/// The search does not accept the request itself:
///
/// ```compile_fail
/// use edd_galaxy_search::{BodySearch, Near, find_bodies};
/// # async fn wrong(db: &mut sqlx::PgConnection, area: &Near) {
/// let request = BodySearch { hide_completed: true, ..BodySearch::default() };
/// let _ = find_bodies(db, &request, area, std::time::Duration::from_secs(1)).await;
/// # }
/// ```
#[derive(Clone)]
pub struct ResolvedBodySearch {
	filter: BodySearch,
	completion: Completion,
}

/// Which bodies to consider; exclusion always carries the required evidence.
#[derive(Clone)]
enum Completion {
	IncludeAll,
	ExcludeAnalyzed(Arc<AnalyzedGenera>),
}

impl std::fmt::Debug for ResolvedBodySearch {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		// The private journal evidence must not appear in debug output.
		f.debug_struct("ResolvedBodySearch")
			.field("filter", &self.filter)
			.field(
				"excludes_analyzed",
				&matches!(self.completion, Completion::ExcludeAnalyzed(_)),
			)
			.finish_non_exhaustive()
	}
}

impl ResolvedBodySearch {
	/// Accepts a request that does not ask to leave out finished bodies.
	///
	/// Use it for searches that cannot read a commander's journal.
	///
	/// # Errors
	/// Refuses a request with [`BodySearch::hide_completed`].
	pub fn include_all(filter: &BodySearch) -> Result<Self, Refused> {
		refuse_unless!(!filter.hide_completed, "{NO_ANALYSES}");
		Ok(Self {
			filter: filter.clone(),
			completion: Completion::IncludeAll,
		})
	}

	/// Accepts a request to leave out finished bodies, with the analyses of the
	/// commander.
	///
	/// `analyses` can be empty, which means that the commander analyzed nothing yet. They
	/// are private, so take them from the commander's own journal and not from a request.
	///
	/// # Errors
	/// Refuses a request without [`BodySearch::hide_completed`].
	pub fn exclude_analyzed(
		filter: &BodySearch,
		analyses: Arc<AnalyzedGenera>,
	) -> Result<Self, Refused> {
		refuse_unless!(
			filter.hide_completed,
			"analysis evidence requires hide_completed"
		);
		Ok(Self {
			filter: filter.clone(),
			completion: Completion::ExcludeAnalyzed(analyses),
		})
	}

	/// The analyses that decide which bodies are left out, or `None` if all are included.
	///
	/// A caller may report how much of the journal they cover. The bodies and genera in
	/// them are private, so do not send or log them.
	#[must_use]
	pub fn analyses(&self) -> Option<&AnalyzedGenera> {
		match &self.completion {
			Completion::IncludeAll => None,
			Completion::ExcludeAnalyzed(analyses) => Some(analyses.as_ref()),
		}
	}
}

/// Finds stars, planets and moons near a point.
///
/// Each row of the answer is one body, and null is what nobody reported:
///
/// - `system` with `address`, `name` and `position_ly`, then `distance_ly`, `body_id` and
///   `name`
/// - `class`, `landable`, `arrival_ls`, `gravity_g`, `temperature_k`, `radius_km`,
///   `atmosphere`, `pressure_atm`, `volcanism`, `terraforming` and `reserve`
/// - `value_cr`: the estimated credits for scanning and mapping it, see
///   [`BodySearch::min_value_cr`]
/// - `materials_percent`: an object with the share of each material of the surface
/// - `rings`: `ordinal`, `name`, `class`, `mass_mt`, `inner_radius_km`, `outer_radius_km`
///   and `signals_at`. The `ordinal` is 1 for the A ring and 101 for the A belt. `name` is
///   null if it is just the name of the body with that letter.
/// - `signals`: `name`, `count`, which is null for a genus, and `ring`, the `ordinal` of
///   the ring or null for the surface
/// - `claims`: `discovered`, `mapped` and `footfall` say whether a scan found that
///   somebody had already done it. `observed_at` is the time of the newest such scan.
/// - `scanned_at`, `signals_at` and `genera_at`: when each group of facts was reported
///
/// Bodies that are only known because others orbit them are left out, and so are
/// barycenters.
///
/// # Errors
/// Returns [`SearchError::Refused`] if the request makes no sense, for example for an
/// unknown name, and [`SearchError::Execution`] if the database fails.
pub async fn find_bodies(
	db: &mut PgConnection,
	search: &ResolvedBodySearch,
	near: &Near,
	time: Duration,
) -> Result<Found, SearchError> {
	find_bodies_with_execution(db, search, near, time, &mut crate::Execution::ordinary()).await
}

/// Like [`find_bodies`], and it can go on where an earlier search ended.
///
/// [`Checkpoint`](crate::Checkpoint) explains how. The filter and the area must be those
/// of the search that the checkpoint is from.
///
/// # Errors
/// Returns [`SearchError::Refused`] if the request makes no sense, and
/// [`SearchError::Execution`] if the checkpoint is from another area or the database
/// fails.
pub async fn find_bodies_with_execution(
	db: &mut PgConnection,
	search: &ResolvedBodySearch,
	near: &Near,
	time: Duration,
	execution: &mut crate::Execution,
) -> Result<Found, SearchError> {
	Ok(find_ordered(db, search, near, time, false, execution).await?)
}

pub(crate) async fn find_ordered(
	db: &mut PgConnection,
	search: &ResolvedBodySearch,
	near: &Near,
	time: Duration,
	farming: bool,
	execution: &mut crate::Execution,
) -> Result<Found> {
	let filter = Filter::new(db, search).await?;
	let search = &search.filter;
	let rank = if farming
		&& search.order == Order::Material
		&& filter
			.materials
			.first()
			.is_some_and(|(name, _)| *name == "selenium")
	{
		crate::farming::selenium_rank()
	} else {
		filter.rank()?
	};
	let limit = near.sql_limit()?;
	let best = match search.order {
		Order::Distance => Best::Nearest,
		_ => Best::Ranked,
	};
	// One that goes on has tried the index already.
	let may_use_index = search.order == Order::Value && !execution.is_resumed();
	let (time, whole) = if may_use_index && near.radius_ly >= WIDE && time >= MIN_SHELL_TIME {
		near.check()?;
		let start = Instant::now();
		let ready = has_value_index(db, (time / 4).min(Duration::from_millis(100))).await?;
		let remaining = time.saturating_sub(start.elapsed());
		let whole = (ready && remaining >= MIN_SHELL_TIME)
			.then(|| Otherwise::Whole(filter.best_values(limit, near)));
		(remaining, whole)
	} else {
		(time, None)
	};
	walk_or_with_execution(db, near, best, time, execution, whole, |shell| {
		filter.statement(&rank, limit, shell, false)
	})
	.await
}

/// From this radius in light-years the most valuable bodies are looked for in the
/// order of their value, before a walk. Up to about here each shell is wider than
/// the one before, so a walk needs less than ten statements. Farther out a shell
/// has only as many cells as one statement may read, and their number grows with
/// the cube of the radius.
const WIDE: f64 = 500.0;

/// Whether the index `body_value_best` is there and can be used. Without it a
/// statement for the whole radius would read and sort every value.
async fn has_value_index(db: &mut PgConnection, time: Duration) -> Result<bool> {
	// An interrupted concurrent build can leave an invalid index. Also reject
	// same-named indexes on another table, a partial index or a different key.
	let query = QueryBuilder::new(
		"SELECT 1 FROM pg_catalog.pg_index i
		 JOIN pg_catalog.pg_class c ON c.oid = i.indexrelid
		 JOIN pg_catalog.pg_am a ON a.oid = c.relam
		 JOIN pg_catalog.pg_attribute k ON k.attrelid = i.indrelid AND k.attnum = i.indkey[0]
		 WHERE i.indexrelid = to_regclass('galaxy.body_value_best')
		   AND i.indrelid = 'galaxy.body_value'::regclass AND i.indisvalid AND i.indisready
		   AND i.indpred IS NULL AND a.amname = 'btree' AND k.attname = 'value_cr'",
	);
	Ok(run(db, query, time)
		.await?
		.is_some_and(|rows| !rows.is_empty()))
}

/// Finds bodies with a ring hotspot of the first signal, the body with the best
/// matching ring first. A ring is better with more hotspots of the signal, then
/// with more hotspots of others on the same ring; nearer breaks ties. Because a
/// body ranks as its best ring, the best `limit` rings are on the best `limit`
/// bodies.
pub(crate) async fn find_by_best_ring(
	db: &mut PgConnection,
	search: &BodySearch,
	near: &Near,
	time: Duration,
) -> Result<Found> {
	let filter = Filter::new(db, &ResolvedBodySearch::include_all(search)?).await?;
	let rank = filter.ring_rank()?;
	let limit = near.sql_limit()?;
	walk(db, near, Best::Ranked, time, |shell| {
		filter.statement(&rank, limit, shell, true)
	})
	.await
}

/// How much more one hotspot of the signal counts than one of another mineral on
/// the same ring. Others count at most one less, so they only break ties.
// Each ring has at most one smallint count per smallint signal code.
// Their sum fits below 2^31, and the combined key fits exactly in float8.
pub(crate) const RING_KEY: i64 = 1 << 31;

/// Filters with the names in them looked up.
pub(crate) struct Filter {
	search: BodySearch,
	completion: Completion,
	codes: [(&'static str, Vec<i16>); 5],
	rings: Vec<i16>,
	materials: Vec<(&'static str, f32)>,
	signals: Vec<(i16, SignalFilter)>,
}

impl Filter {
	pub(crate) async fn new(db: &mut PgConnection, resolved: &ResolvedBodySearch) -> Result<Self> {
		let search = &resolved.filter;
		let mut materials = Vec::new();
		for filter in &search.materials {
			materials.push((material(&filter.name)?, filter.min_percent));
		}
		let names: Vec<_> = search.signals.iter().map(|one| one.name.clone()).collect();
		let signals = codes(db, &BODY_SIGNAL, &names)
			.await?
			.into_iter()
			.zip(search.signals.iter().cloned())
			.collect();
		Ok(Self {
			search: search.clone(),
			completion: resolved.completion.clone(),
			codes: [
				("class", codes(db, &BODY_CLASS, &search.classes).await?),
				(
					"atmosphere",
					codes(db, &ATMOSPHERE, &search.atmospheres).await?,
				),
				("volcanism", codes(db, &VOLCANISM, &search.volcanism).await?),
				(
					"terraforming",
					codes(db, &TERRAFORMING, &search.terraforming).await?,
				),
				("reserve", codes(db, &RESERVE, &search.reserves).await?),
			],
			rings: codes(db, &RING_CLASS, &search.ring_classes).await?,
			materials,
			signals,
		})
	}

	/// SQL for what to order by.
	fn rank(&self) -> Result<String> {
		Ok(match self.search.order {
			Order::Distance => "0::float8".to_owned(),
			Order::Value => "v.value_cr::float8".to_owned(),
			Order::Gravity => "coalesce(b.gravity_g, 0)::float8".to_owned(),
			Order::Material => {
				let (name, _) = self
					.materials
					.first()
					.ok_or_else(|| refuse("name a material to order by"))?;
				format!("b.material_{name}_pct::float8")
			}
			Order::Signal => {
				let (signal, _) = self
					.signals
					.first()
					.ok_or_else(|| refuse("name a signal to order by"))?;
				format!(
					"(SELECT coalesce(sum(count), 0)::float8 FROM galaxy.body_signal
						WHERE system_address = b.system_address AND body_id = b.body_id AND signal = {signal})"
				)
			}
		})
	}

	/// SQL for the key of the best ring of a body `b` with the first signal, as in
	/// [`find_by_best_ring`]. Only rings that the filters accept count.
	fn ring_rank(&self) -> Result<String> {
		let (signal, filter) = self
			.signals
			.first()
			.ok_or_else(|| refuse("name a mineral to rank rings by"))?;
		let most_others = RING_KEY - 1;
		let mut rank = format!(
			"(SELECT coalesce(max(coalesce(g.count, 0)::float8 * {RING_KEY} + least((SELECT coalesce(sum(o.count), 0)
					FROM galaxy.body_signal AS o WHERE o.system_address = g.system_address
						AND o.body_id = g.body_id AND o.ring = g.ring AND o.signal <> g.signal), {most_others})), 0)
				FROM galaxy.body_signal AS g WHERE g.system_address = b.system_address
					AND g.body_id = b.body_id AND g.ring > 0 AND g.signal = {signal}"
		);
		if let Some(least) = filter.min_count {
			let _ = write!(rank, " AND g.count >= {least}");
		}
		if !self.rings.is_empty() {
			let classes: Vec<_> = self.rings.iter().map(ToString::to_string).collect();
			let _ = write!(
				rank,
				" AND EXISTS (SELECT FROM galaxy.ring AS r WHERE r.system_address = g.system_address
					AND r.body_id = g.body_id AND r.ordinal = g.ring AND r.class = ANY('{{{}}}'::smallint[]))",
				classes.join(",")
			);
		}
		rank.push(')');
		Ok(rank)
	}

	fn statement(
		&self,
		rank: &str,
		limit: i64,
		shell: &Shell,
		is_exact: bool,
	) -> QueryBuilder<Postgres> {
		let mut query = QueryBuilder::new("SELECT f.distance, f.rank, ");
		query.push(answer("f"));
		if is_exact {
			query.push(" || jsonb_build_object('exact_distance_ly', f.distance)");
		}
		query.push(
			" AS row FROM (SELECT b.system_address, b.body_id, s.region, s.name AS system_name, s.x, s.y, s.z, ",
		);
		if self.search.min_value_cr.is_some() || self.search.order == Order::Value {
			// These few have their place, so nothing else is read of the others. They
			// come in the order of the answer, so that the limit stops the search.
			query.push(format!(
				"v.distance, {rank} AS rank FROM (SELECT v.system_address, v.body_id, v.value_cr, "
			));
			shell.distance(&mut query, "v");
			query.push(" AS distance FROM galaxy.body_value AS v WHERE ");
			shell.bound(&mut query, "v");
			if let Some(least) = self.search.min_value_cr {
				query.push(" AND v.value_cr >= ").push_bind(least);
			}
			query.push(if self.search.order == Order::Value {
				" ORDER BY v.value_cr::float8 DESC, distance"
			} else {
				" ORDER BY distance"
			});
			query.push(
				", v.system_address, v.body_id OFFSET 0) AS v
				JOIN galaxy.system AS s ON s.address = v.system_address
				JOIN galaxy.body AS b ON b.system_address = v.system_address AND b.body_id = v.body_id
				WHERE true",
			);
		} else {
			shell.distance(&mut query, "s");
			query.push(format!(
				" AS distance, {rank} AS rank FROM galaxy.system AS s
				JOIN galaxy.body AS b ON b.system_address = s.address WHERE "
			));
			shell.bound(&mut query, "s");
		}
		self.push_facts(&mut query);
		query.push(" ORDER BY rank DESC, distance, b.system_address, b.body_id LIMIT ");
		query.push_bind(limit);
		query.push(
			") AS f JOIN galaxy.body AS b USING (system_address, body_id)
			ORDER BY f.rank DESC, f.distance, f.system_address, f.body_id",
		);
		query
	}

	/// The most valuable bodies of the whole radius. It goes down the index of the
	/// values, which also has the places, and ends as soon as no later value can be
	/// in the answer. Of equal values it keeps only as many as the answer has.
	fn best_values(&self, limit: i64, near: &Near) -> QueryBuilder<Postgres> {
		let whole = Shell::whole(near);
		let mut query = QueryBuilder::new("SELECT f.distance, f.rank, ");
		query.push(answer("f"));
		query.push(
			" AS row FROM (SELECT b.system_address, b.body_id, s.region, s.name AS system_name, s.x, s.y, s.z,
				v.value_cr::float8 AS rank, ",
		);
		whole.distance(&mut query, "v");
		query.push(
			" AS distance FROM galaxy.body_value AS v
			JOIN galaxy.system AS s ON s.address = v.system_address
			JOIN galaxy.body AS b ON b.system_address = v.system_address AND b.body_id = v.body_id
			WHERE ",
		);
		whole.bound(&mut query, "v");
		if let Some(least) = self.search.min_value_cr {
			query.push(" AND v.value_cr >= ").push_bind(least);
		}
		self.push_facts(&mut query);
		// Not as a float, which the index does not have.
		query.push(" ORDER BY v.value_cr DESC, distance, v.system_address, v.body_id LIMIT ");
		query.push_bind(limit);
		query.push(
			") AS f JOIN galaxy.body AS b USING (system_address, body_id)
			ORDER BY f.rank DESC, f.distance, f.system_address, f.body_id",
		);
		query
	}

	/// Adds the conditions for a row `b` of `galaxy.body` in the system `s`.
	pub(crate) fn push(&self, query: &mut QueryBuilder<Postgres>) {
		if let Some(least) = self.search.min_value_cr {
			query.push(
				" AND EXISTS (SELECT FROM galaxy.body_value AS v
					WHERE v.system_address = b.system_address AND v.body_id = b.body_id AND v.value_cr >= ",
			);
			query.push_bind(least).push(")");
		}
		self.push_facts(query);
	}

	/// Adds all of them but the value.
	fn push_facts(&self, query: &mut QueryBuilder<Postgres>) {
		let search = &self.search;
		// Barycenters, and bodies that are known only because others orbit them,
		// are nothing to fly to.
		query.push(" AND (b.class IS NOT NULL OR b.signals_at IS NOT NULL)");
		for (column, codes) in &self.codes {
			if !codes.is_empty() {
				query.push(format!(" AND b.{column} = ANY("));
				query.push_bind(codes.clone());
				query.push(")");
			}
		}
		if let Some(landable) = search.landable {
			query.push(" AND b.landable = ").push_bind(landable);
		}
		if let Some(volcanic) = search.volcanic {
			query.push(" AND (b.volcanism > 0) = ").push_bind(volcanic);
		}
		for (column, least, most) in [
			("gravity_g", search.min_gravity_g, search.max_gravity_g),
			(
				"temperature_k",
				search.min_temperature_k,
				search.max_temperature_k,
			),
			(
				"mass_earths",
				search.min_mass_earths,
				search.max_mass_earths,
			),
			("radius_km", search.min_radius_km, search.max_radius_km),
			("arrival_ls", None, search.max_arrival_ls),
		] {
			if let Some(least) = least {
				query.push(format!(" AND b.{column} >= ")).push_bind(least);
			}
			if let Some(most) = most {
				query.push(format!(" AND b.{column} <= ")).push_bind(most);
			}
		}
		for (name, least) in &self.materials {
			query
				.push(format!(" AND b.material_{name}_pct >= "))
				.push_bind(*least);
		}
		if self.signals.is_empty() && !self.rings.is_empty() {
			query.push(
				" AND EXISTS (SELECT FROM galaxy.ring AS r WHERE r.system_address = b.system_address
					AND r.body_id = b.body_id AND r.class = ANY(",
			);
			query.push_bind(self.rings.clone()).push("))");
		}
		self.push_signals(query);
		self.push_reports(query);
		if let Completion::ExcludeAnalyzed(analyzed) = &self.completion {
			analyzed.push_unfinished(query, GENUS);
		}
	}

	fn push_signals(&self, query: &mut QueryBuilder<Postgres>) {
		// The lists of body IDs come from small tables by the key of the system, so
		// that only bodies in them are read.
		for (signal, filter) in &self.signals {
			query.push(
				" AND b.body_id = ANY(ARRAY(SELECT g.body_id FROM galaxy.body_signal AS g
					WHERE g.system_address = s.address AND (g.signal = ",
			);
			query.push_bind(*signal);
			if let Some(least) = filter.min_count {
				query.push(" AND g.count >= ").push_bind(least);
			} else if *signal == BIOLOGICAL {
				// Whoever reports a genus need not report how many there are.
				query.push(format!(" AND g.count > 0 OR {GENUS}"));
			}
			if filter.include_unconfirmed {
				query.push(format!(
					" OR g.signal = {BIOLOGICAL} AND g.count > 0 AND NOT EXISTS (SELECT FROM galaxy.body_signal AS o
						WHERE o.system_address = g.system_address AND o.body_id = g.body_id AND o.ring = 0
							AND o.count IS NULL)"
				));
			}
			query.push(")");
			if !self.rings.is_empty() {
				query.push(
					" AND EXISTS (SELECT FROM galaxy.ring AS r WHERE r.system_address = g.system_address
						AND r.body_id = g.body_id AND r.ordinal = g.ring AND r.class = ANY(",
				);
				query.push_bind(self.rings.clone()).push("))");
			}
			query.push("))");
		}
	}

	/// Adds what has to be reported about footfall, and how long ago the facts may
	/// have been reported.
	fn push_reports(&self, query: &mut QueryBuilder<Postgres>) {
		let search = &self.search;
		if search.no_footfall {
			query.push(format!(
				// The game doesn't report footfall reliably in inhabited systems.
				" AND b.landable AND (s.population > 0) IS NOT TRUE
				AND b.body_id = ANY(ARRAY(SELECT c.body_id FROM galaxy.body_claim AS c
					WHERE c.system_address = s.address AND NOT c.footfall
						AND c.observed_at >= now() - interval '{FOOTFALL_DAYS} days'"
			));
			if let Some(hours) = search.max_age_hours {
				query.push(" AND c.observed_at >= ");
				push_since(query, hours);
			}
			query.push(
				"))
				AND NOT EXISTS (SELECT FROM galaxy.body_organism AS o
					WHERE o.system_address = b.system_address AND o.body_id = b.body_id)",
			);
		}
		if let Some(hours) = search.max_age_hours {
			if !self.signals.is_empty() {
				query.push(
					" AND greatest(b.signals_at, b.genera_at, (SELECT max(r.signals_at) FROM galaxy.ring AS r
						WHERE r.system_address = b.system_address AND r.body_id = b.body_id)) >= ",
				);
				push_since(query, hours);
			} else if !search.no_footfall {
				query.push(" AND b.scanned_at >= ");
				push_since(query, hours);
			}
		}
	}
}

/// The code of biological signals in [`BODY_SIGNAL`].
const BIOLOGICAL: i16 = 1;
/// SQL for whether a row `g` of `galaxy.body_signal` is a genus on a body.
const GENUS: &str = "g.ring = 0 AND g.count IS NULL";
/// Days after which a report that nobody had walked on a body says too little.
pub(crate) const FOOTFALL_DAYS: u16 = 180;

/// Adds the time so many hours ago.
fn push_since(query: &mut QueryBuilder<Postgres>, hours: i32) {
	query.push("now() - make_interval(hours => ");
	query.push_bind(hours).push(")");
}

/// The name of a material in a column.
///
/// # Errors
/// Refuses a name that is not a raw material.
pub(crate) fn material(name: &str) -> Result<&'static str, Refused> {
	let key = name.trim().to_lowercase();
	// The game writes sulphur.
	let key = if key == "sulphur" { "sulfur" } else { &key };
	MATERIALS
		.into_iter()
		.find(|known| *known == key)
		.ok_or_else(|| {
			refuse(format!(
				"unknown raw material {name:?}; known are {}",
				MATERIALS.join(", ")
			))
		})
}

/// SQL for everything worth saying about a body `b`. The columns of its system are
/// in a row `f`.
pub(crate) fn answer(f: &str) -> String {
	let mut materials = String::new();
	for name in MATERIALS {
		let _ = write!(
			materials,
			"{}'{name}', b.material_{name}_pct",
			if materials.is_empty() { "" } else { ", " }
		);
	}
	format!(
		"jsonb_build_object(
			'system', jsonb_build_object(
				'address', {f}.system_address::text,
				'name', galaxy.system_name({f}.system_address, {f}.region, {f}.system_name),
				'position_ly', jsonb_build_array({f}.x, {f}.y, {f}.z)),
			'distance_ly', round({f}.distance::numeric, 2),
			'body_id', b.body_id,
			'name', coalesce(b.name, CASE WHEN b.designation IS NOT NULL THEN btrim(concat(
				galaxy.system_name({f}.system_address, {f}.region, {f}.system_name), ' ', b.designation)) END),
			'class', {class},
			'landable', b.landable,
			'arrival_ls', b.arrival_ls,
			'gravity_g', b.gravity_g,
			'temperature_k', b.temperature_k,
			'radius_km', b.radius_km,
			'atmosphere', {atmosphere},
			'pressure_atm', b.pressure_atm,
			'volcanism', {volcanism},
			'terraforming', {terraforming},
			'reserve', {reserve},
			'value_cr', (SELECT v.value_cr FROM galaxy.body_value AS v
				WHERE v.system_address = b.system_address AND v.body_id = b.body_id),
			'materials_percent', nullif(jsonb_strip_nulls(jsonb_build_object({materials})), '{{}}'),
			'rings', (SELECT jsonb_agg(jsonb_build_object('ordinal', r.ordinal, 'name', r.name,
					'class', {ring_class}, 'mass_mt', r.mass_mt, 'inner_radius_km', r.inner_radius_km,
					'outer_radius_km', r.outer_radius_km,
					'signals_at', r.signals_at) ORDER BY r.ordinal)
				FROM galaxy.ring AS r WHERE r.system_address = b.system_address AND r.body_id = b.body_id),
			'signals', (SELECT jsonb_agg(jsonb_build_object('name', {signal}, 'count', g.count,
					'ring', nullif(g.ring, 0)) ORDER BY g.ring, g.signal)
				FROM galaxy.body_signal AS g
				WHERE g.system_address = b.system_address AND g.body_id = b.body_id),
			'claims', (SELECT jsonb_build_object('discovered', c.discovered, 'mapped', c.mapped,
					'footfall', c.footfall, 'observed_at', c.observed_at)
				FROM galaxy.body_claim AS c
				WHERE c.system_address = b.system_address AND c.body_id = b.body_id),
			'scanned_at', b.scanned_at,
			'signals_at', b.signals_at,
			'genera_at', b.genera_at)",
		class = name_of(&BODY_CLASS, "b.class"),
		atmosphere = name_of(&ATMOSPHERE, "b.atmosphere"),
		volcanism = name_of(&VOLCANISM, "b.volcanism"),
		terraforming = name_of(&TERRAFORMING, "b.terraforming"),
		reserve = name_of(&RESERVE, "b.reserve"),
		ring_class = name_of(&RING_CLASS, "r.class"),
		signal = name_of(&BODY_SIGNAL, "g.signal"),
	)
}

/// One entry of the `signals` of an [`answer`].
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct Signal {
	pub name: Option<String>,
	pub count: Option<i64>,
	/// Absent for a signal on the surface.
	pub ring: Option<i64>,
}

impl Signal {
	/// The signals of a row, which has none if they are unknown.
	pub(crate) fn of(row: &serde_json::Value) -> Vec<Self> {
		Vec::deserialize(&row["signals"]).unwrap_or_default()
	}

	pub(crate) fn name(&self) -> &str {
		self.name.as_deref().unwrap_or_default()
	}
}

/// Reads what players reported about footfalls on the bodies of a system.
///
/// Each entry is the ID of a body and whether it may still be without one:
///
/// - `true`: a scan of the last 180 days said that nobody had walked on this landable
///   body, no report says otherwise, and the system has no known inhabitants.
/// - `false`: a report says that somebody walked there or sampled an organism.
///
/// Any other body is missing. The entries are in no order, and there are at most 512. The
/// catalog can lack the population of a system. To be sure that nobody lives there, look
/// in the commander's own journal.
///
/// # Errors
/// Returns an error if the database fails.
pub async fn footfall_reports(
	db: &mut PgConnection,
	address: edd_galaxy_model::address::SystemAddress,
) -> Result<Vec<(i16, bool)>> {
	// Include positive claims and organic samples even without a matching body scan.
	Ok(sqlx::query_as(
		"WITH reports AS (
			SELECT c.body_id, c.footfall IS TRUE AS walked,
				c.footfall IS FALSE AND b.landable AND (s.population > 0) IS NOT TRUE
				AND c.observed_at BETWEEN now() - make_interval(days => $2) AND now() AS candidate
			FROM galaxy.body_claim c JOIN galaxy.system s ON s.address = c.system_address
			LEFT JOIN galaxy.body b USING (system_address, body_id)
			WHERE c.system_address = $1
			UNION ALL SELECT body_id, true, false FROM galaxy.body_organism WHERE system_address = $1
		) SELECT body_id, NOT bool_or(walked) FROM reports
		GROUP BY body_id HAVING bool_or(walked) OR bool_or(candidate) LIMIT 512",
	)
	.bind(address.to_i64())
	.bind(i32::from(FOOTFALL_DAYS))
	.fetch_all(db)
	.await?)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::Around;
	use serde_json::json;

	fn parse(filter: &serde_json::Value) -> serde_json::Result<Around<BodySearch>> {
		serde_json::from_value(json!({"filter": filter}))
	}

	#[test]
	fn hiding_finished_bodies_is_asked_for_and_needs_the_analyses() {
		let default_filter = parse(&json!({})).unwrap().filter;
		assert!(!default_filter.hide_completed);
		assert!(
			serde_json::to_value(default_filter)
				.unwrap()
				.get("hide_completed")
				.is_none()
		);
		let request = parse(&json!({"hide_completed": true})).unwrap();
		assert!(request.filter.hide_completed);
		let refused = ResolvedBodySearch::include_all(&request.filter).unwrap_err();
		assert!(refused.0.contains("hide_completed"), "{refused}");
		let resolved =
			ResolvedBodySearch::exclude_analyzed(&request.filter, Arc::default()).unwrap();
		assert!(resolved.analyses().unwrap().bodies.is_empty());
		let public = ResolvedBodySearch::include_all(&BodySearch::default()).unwrap();
		assert!(public.analyses().is_none());
		ResolvedBodySearch::exclude_analyzed(&BodySearch::default(), Arc::default()).unwrap_err();
	}

	#[test]
	fn resolved_evidence_is_redacted_from_debug() {
		let filter = BodySearch {
			hide_completed: true,
			..BodySearch::default()
		};
		let resolved = ResolvedBodySearch::exclude_analyzed(
			&filter,
			Arc::new(AnalyzedGenera {
				bodies: [((812_345_678, 42), [120].into())].into(),
				coverage: json!({"marker": "secret_coverage"}),
			}),
		)
		.unwrap();
		let shown = format!("{resolved:?}");
		assert!(!shown.contains("812345678"));
		assert!(!shown.contains("secret_coverage"));
		assert!(resolved.analyses().is_some());
	}

	fn ring_filter(min_count: Option<i16>, rings: Vec<i16>) -> Filter {
		let signal = SignalFilter {
			name: "platinum".into(),
			min_count,
			include_unconfirmed: false,
		};
		Filter {
			search: BodySearch::default(),
			completion: Completion::IncludeAll,
			codes: [
				("class", vec![]),
				("atmosphere", vec![]),
				("volcanism", vec![]),
				("terraforming", vec![]),
				("reserve", vec![]),
			],
			rings,
			materials: vec![],
			signals: vec![(42, signal)],
		}
	}

	#[test]
	fn a_body_ranks_as_its_best_matching_ring() {
		let rank = ring_filter(None, vec![]).ring_rank().unwrap();
		assert!(rank.contains("g.ring > 0 AND g.signal = 42"), "{rank}");
		assert!(rank.contains(&format!("* {RING_KEY} + least(")), "{rank}");
		assert!(
			rank.contains("o.ring = g.ring AND o.signal <> g.signal"),
			"{rank}"
		);
		assert!(!rank.contains("g.count >="), "{rank}");
		assert!(!rank.contains("r.class"), "{rank}");
		let rank = ring_filter(Some(2), vec![1, 3]).ring_rank().unwrap();
		assert!(rank.contains("g.count >= 2"), "{rank}");
		assert!(
			rank.contains("r.class = ANY('{1,3}'::smallint[])"),
			"{rank}"
		);
		let mut none = ring_filter(None, vec![]);
		none.signals.clear();
		none.ring_rank().unwrap_err();
	}

	#[test]
	fn a_request_cannot_bring_its_own_analyses() {
		let analyses = json!({"bodies": {"1:2": [120]}});
		let error = parse(&json!({"hide_completed": true, "analyzed_genera": analyses}));
		assert!(error.unwrap_err().to_string().contains("unknown field"));
		let sent = serde_json::to_value(BodySearch {
			hide_completed: true,
			..BodySearch::default()
		})
		.unwrap();
		assert!(sent.get("analyzed_genera").is_none(), "{sent}");
		assert_eq!(sent["hide_completed"], true);
	}
}

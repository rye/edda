//! Bodies near a point, with their rings and signals.
use crate::{
	Found, Near,
	near::{Best, Shell, walk},
	refuse,
	terms::{codes, name_of},
};
use anyhow::Result;
use edda_galaxy_model::{
	report::MATERIALS,
	vocabulary::{
		ATMOSPHERE, BODY_CLASS, BODY_SIGNAL, RESERVE, RING_CLASS, TERRAFORMING, VOLCANISM,
	},
};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, Postgres, QueryBuilder};
use std::{fmt::Write, time::Duration};

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MaterialFilter {
	/// A raw material, for example polonium.
	pub name: String,
	/// Least share of the surface in percent.
	#[serde(default)]
	pub min_percent: f32,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct SignalFilter {
	/// A kind of surface signal such as biological or geological, a genus such as
	/// stratum, or a mineral with a hotspot in a ring such as platinum.
	pub name: String,
	/// Fewest signals of it. A genus has no count, so leave this out for one.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub min_count: Option<i16>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Order {
	/// Nearest first.
	#[default]
	Distance,
	/// The most of the first material first.
	Material,
	/// The most of the first signal first.
	Signal,
	/// The highest gravity first.
	Gravity,
}

/// What a body must be like. A filter that is left out accepts everything, and an
/// unknown value satisfies no filter.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct BodySearch {
	/// Any of these classes, for example `earthlike_world`, `rocky_body` or
	/// `neutron_star`.
	pub classes: Vec<String>,
	pub landable: Option<bool>,
	/// Any of these atmospheres, for example none or `thin_ammonia`.
	pub atmospheres: Vec<String>,
	/// Any of these kinds of volcanism.
	pub volcanism: Vec<String>,
	/// Whether there is volcanism of any kind.
	pub volcanic: Option<bool>,
	/// Any of these states, for example terraformable.
	pub terraforming: Vec<String>,
	pub min_gravity_g: Option<f32>,
	pub max_gravity_g: Option<f32>,
	pub min_temperature_k: Option<f32>,
	pub max_temperature_k: Option<f32>,
	pub min_mass_earths: Option<f32>,
	pub max_mass_earths: Option<f32>,
	pub min_radius_km: Option<f32>,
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
	/// Only landable bodies in uninhabited systems where the newest report says
	/// that nobody had walked on them, and nobody has sampled an organism.
	pub no_footfall: bool,
	pub order: Order,
}

/// Finds bodies near a point.
///
/// # Errors
/// Returns [`crate::Refused`] if the request makes no sense, and other errors if
/// the database fails.
pub async fn find_bodies(
	db: &mut PgConnection,
	search: &BodySearch,
	near: &Near,
	time: Duration,
) -> Result<Found> {
	let filter = Filter::new(db, search).await?;
	let rank = filter.rank()?;
	let limit = i64::try_from(near.limit)?;
	let best = match search.order {
		Order::Distance => Best::Nearest,
		_ => Best::Ranked,
	};
	walk(db, near, best, time, |shell| {
		filter.statement(&rank, limit, shell)
	})
	.await
}

/// Filters with the names in them looked up.
pub(crate) struct Filter {
	search: BodySearch,
	codes: [(&'static str, Vec<i16>); 5],
	rings: Vec<i16>,
	materials: Vec<(&'static str, f32)>,
	signals: Vec<(i16, Option<i16>)>,
}

impl Filter {
	pub async fn new(db: &mut PgConnection, search: &BodySearch) -> Result<Self> {
		let mut materials = Vec::new();
		for filter in &search.materials {
			materials.push((material(&filter.name)?, filter.min_percent));
		}
		let names: Vec<_> = search.signals.iter().map(|one| one.name.clone()).collect();
		let signals = codes(db, &BODY_SIGNAL, &names)
			.await?
			.into_iter()
			.zip(search.signals.iter().map(|one| one.min_count))
			.collect();
		Ok(Self {
			search: search.clone(),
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

	fn statement(&self, rank: &str, limit: i64, shell: &Shell) -> QueryBuilder<'static, Postgres> {
		let mut query = QueryBuilder::new("SELECT f.distance, f.rank, ");
		query.push(answer("f"));
		query.push(
			" AS row FROM (SELECT b.system_address, b.body_id, s.region, s.name AS system_name, s.x, s.y, s.z, ",
		);
		shell.distance(&mut query, "s");
		query.push(format!(" AS distance, {rank} AS rank"));
		query.push(
			" FROM galaxy.system AS s JOIN galaxy.body AS b ON b.system_address = s.address WHERE ",
		);
		shell.bound(&mut query, "s");
		self.push(&mut query);
		query.push(" ORDER BY rank DESC, distance LIMIT ");
		query.push_bind(limit);
		query.push(
			") AS f JOIN galaxy.body AS b USING (system_address, body_id) ORDER BY f.rank DESC, f.distance",
		);
		query
	}

	/// Adds the conditions for a row `b` of `galaxy.body` in the system `s`.
	pub fn push(&self, query: &mut QueryBuilder<'static, Postgres>) {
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
		for (signal, least) in &self.signals {
			query.push(
				" AND EXISTS (SELECT FROM galaxy.body_signal AS g WHERE g.system_address = b.system_address
					AND g.body_id = b.body_id AND g.signal = ",
			);
			query.push_bind(*signal);
			if let Some(least) = least {
				query.push(" AND g.count >= ").push_bind(*least);
			}
			if !self.rings.is_empty() {
				query.push(
					" AND EXISTS (SELECT FROM galaxy.ring AS r WHERE r.system_address = g.system_address
						AND r.body_id = g.body_id AND r.ordinal = g.ring AND r.class = ANY(",
				);
				query.push_bind(self.rings.clone()).push("))");
			}
			query.push(")");
		}
		if search.no_footfall {
			query.push(
				// The game doesn't report footfall reliably in inhabited systems.
				" AND b.landable AND (s.population > 0) IS NOT TRUE
				AND EXISTS (SELECT FROM galaxy.body_claim AS c
					WHERE c.system_address = b.system_address AND c.body_id = b.body_id
						AND NOT c.footfall)
				AND NOT EXISTS (SELECT FROM galaxy.body_organism AS o
					WHERE o.system_address = b.system_address AND o.body_id = b.body_id)",
			);
		}
	}
}

/// The name of a material in a column.
///
/// # Errors
/// Refuses a name that is not a raw material.
pub(crate) fn material(name: &str) -> Result<&'static str> {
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
			'volcanism', {volcanism},
			'terraforming', {terraforming},
			'reserve', {reserve},
			'materials_percent', nullif(jsonb_strip_nulls(jsonb_build_object({materials})), '{{}}'),
			'rings', (SELECT jsonb_agg(jsonb_build_object('ordinal', r.ordinal, 'name', r.name,
					'class', {ring_class}, 'mass_mt', r.mass_mt, 'inner_radius_km', r.inner_radius_km,
					'outer_radius_km', r.outer_radius_km) ORDER BY r.ordinal)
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
			'signals_at', b.signals_at)",
		class = name_of(&BODY_CLASS, "b.class"),
		atmosphere = name_of(&ATMOSPHERE, "b.atmosphere"),
		volcanism = name_of(&VOLCANISM, "b.volcanism"),
		terraforming = name_of(&TERRAFORMING, "b.terraforming"),
		reserve = name_of(&RESERVE, "b.reserve"),
		ring_class = name_of(&RING_CLASS, "r.class"),
		signal = name_of(&BODY_SIGNAL, "g.signal"),
	)
}

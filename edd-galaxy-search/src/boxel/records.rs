//! What a search for gaps reads.
use super::{LOOKUP, scope::Step};
use crate::{
	directory::{cells_between, push_cells},
	near::run,
};
use anyhow::{Context, Result};
use edd_galaxy_model::{
	address::{Cube, SystemAddress},
	names::RegionId,
};
use sqlx::{PgConnection, Postgres, QueryBuilder, Row, postgres::PgRow};
use std::{
	collections::HashSet,
	time::{Duration, Instant},
};

/// Lowest numbers of a large boxel that are looked up.
pub(super) const LARGE_NUMBERS: u64 = 4_096;

/// A statement with less time than this is not worth starting.
const MIN_TIME: Duration = Duration::from_millis(5);

/// Known systems of one boxel that got their names in the same way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Group {
	/// The one with the highest number.
	pub highest: SystemAddress,
	pub region: Option<RegionId>,
	pub own_name: bool,
	pub systems: u64,
	pub route_only: u64,
}

/// The public records, or a test's own.
pub(super) trait Records {
	/// The known systems of a step, or nothing if that takes too long. There can be
	/// groups of boxels nearby too.
	async fn groups(&mut self, step: &Step, time: Duration) -> Result<Option<Vec<Group>>>;

	/// Which of some addresses are known, or nothing if that takes too long.
	async fn known(
		&mut self,
		addresses: &[SystemAddress],
		time: Duration,
	) -> Result<Option<HashSet<SystemAddress>>>;
}

/// The `galaxy` schema.
pub(super) struct Stored<'a>(pub &'a mut PgConnection);

impl Records for Stored<'_> {
	async fn groups(&mut self, step: &Step, time: Duration) -> Result<Option<Vec<Group>>> {
		if let Some(cube) = step.large() {
			return self.lowest(cube, time).await;
		}
		let bounds = step.bounds();
		// The low bits of an address are its boxel, so the highest address of a boxel
		// has the highest number.
		let mut query = QueryBuilder::new(
			"SELECT max(s.address) AS highest, s.region, s.name IS NOT NULL AS own_name,
				count(*) AS systems, count(*) FILTER (WHERE s.updated_at IS NULL) AS route_only
			FROM ",
		);
		push_cells(&mut query, cells_between([(bounds.low_ly, bounds.high_ly)]));
		query.push(" WHERE s.address & 7 = ANY(");
		query.push_bind(step.sizes().map(i64::from).collect::<Vec<_>>());
		query.push(
			") GROUP BY s.address & (1::bigint << 44 - 3 * (s.address & 7)::integer) - 1,
				s.region, s.name IS NOT NULL",
		);
		let Some(rows) = self.read(query, time).await? else {
			return Ok(None);
		};
		rows.iter()
			.map(|row| {
				Ok(Group {
					highest: system(row.try_get("highest")?)?,
					region: row.try_get::<Option<i16>, _>("region")?.map(RegionId),
					own_name: row.try_get("own_name")?,
					systems: row.try_get::<i64, _>("systems")?.try_into()?,
					route_only: row.try_get::<i64, _>("route_only")?.try_into()?,
				})
			})
			.collect::<Result<_>>()
			.map(Some)
	}

	async fn known(
		&mut self,
		addresses: &[SystemAddress],
		time: Duration,
	) -> Result<Option<HashSet<SystemAddress>>> {
		let mut query = QueryBuilder::new("SELECT s.address FROM galaxy.system AS s WHERE ");
		push_addresses(&mut query, addresses);
		let Some(rows) = self.read(query, time).await? else {
			return Ok(None);
		};
		rows.iter()
			.map(|row| system(row.try_get("address")?))
			.collect::<Result<_>>()
			.map(Some)
	}
}

impl Stored<'_> {
	async fn read(
		&mut self,
		query: QueryBuilder<Postgres>,
		time: Duration,
	) -> Result<Option<Vec<PgRow>>> {
		if time < MIN_TIME {
			return Ok(None);
		}
		run(self.0, query, time).await
	}

	/// Looks up the lowest numbers of a boxel, as long as each lookup finds some.
	async fn lowest(&mut self, cube: Cube, time: Duration) -> Result<Option<Vec<Group>>> {
		let end = Instant::now() + time;
		let mut groups = Vec::new();
		for first in (0..LARGE_NUMBERS).step_by(usize::try_from(LOOKUP)?) {
			let addresses: Vec<_> = (first..first + LOOKUP)
				.filter_map(|number| SystemAddress::from_parts(cube, number))
				.collect();
			let mut query = QueryBuilder::new(
				"SELECT s.address, s.region, s.name IS NOT NULL AS own_name,
					s.updated_at IS NULL AS route_only
				FROM galaxy.system AS s WHERE ",
			);
			push_addresses(&mut query, &addresses);
			let left = end.saturating_duration_since(Instant::now());
			let Some(rows) = self.read(query, left).await? else {
				return Ok(None);
			};
			if rows.is_empty() {
				break;
			}
			for row in rows {
				groups.push(Group {
					highest: system(row.try_get("address")?)?,
					region: row.try_get::<Option<i16>, _>("region")?.map(RegionId),
					own_name: row.try_get("own_name")?,
					systems: 1,
					route_only: u64::from(row.try_get::<bool, _>("route_only")?),
				});
			}
		}
		Ok(Some(groups))
	}
}

fn push_addresses(query: &mut QueryBuilder<Postgres>, addresses: &[SystemAddress]) {
	let addresses: Vec<i64> = addresses
		.iter()
		.map(|&address| SystemAddress::to_i64(address))
		.collect();
	query
		.push("s.address = ANY(")
		.push_bind(addresses)
		.push(")");
}

fn system(address: i64) -> Result<SystemAddress> {
	SystemAddress::from_i64(address).context("a stored address is not one of a system")
}

//! What `edd-cache` reads to find the systems that need an import.
//!
//! A [`Neighborhood`] describes the area, and its functions read the systems there. These
//! reads start no transaction, so that the cache can use them inside its own.
use anyhow::{Context, Result, ensure};
use edd_domain::{DetailTier, PositionLy, SystemAddress, SystemId};
use sqlx::{PgConnection, Row};

/// A system of the catalog, as the cache sees it.
#[derive(Debug, Clone)]
pub struct CacheSystem {
	/// The number of the system in the catalog. It is not the game's.
	pub id: SystemId,
	/// The game's number of the system.
	pub address: SystemAddress,
	/// The position of the system. A [`Neighborhood`] finds only systems that have one.
	pub position: Option<PositionLy>,
	/// Whether the details of [`Neighborhood::tier`] are missing.
	///
	/// They are missing if no artifact has at least partial coverage of the tier with a
	/// new enough normalizer revision. Coverage that a newer revision has replaced does
	/// not count.
	pub needs_work: bool,
}
/// An area around a point, and the detail that its systems should have.
#[derive(Debug, Clone, Copy)]
pub struct Neighborhood {
	/// The middle of the area, in the game's galactic coordinates.
	pub center: PositionLy,
	/// The radius in light-years, from 0 to 1,000.
	pub radius_ly: f64,
	/// The detail that a system should have.
	pub tier: DetailTier,
	/// The least normalizer revision that counts, from 1 to 65,535.
	///
	/// Details from an older one count as missing.
	pub minimum_normalizer_revision: u32,
	/// The most systems to return, from 1 to 100,000.
	pub max_systems: u32,
}
/// The systems of a [`Neighborhood`], the nearest first.
#[derive(Debug, Clone)]
pub struct Neighbors {
	/// The systems, at most [`Neighborhood::max_systems`].
	pub systems: Vec<CacheSystem>,
	/// Whether there were more systems than that.
	pub truncated: bool,
}
impl Neighborhood {
	/// Reads all systems in the area, whether they need work or not.
	///
	/// # Errors
	/// Returns an error if a limit is out of range, or the database read fails.
	pub async fn read_systems(self, db: &mut PgConnection) -> Result<Neighbors> {
		self.read(db, false).await
	}
	/// Reads only the systems that [need work](CacheSystem::needs_work).
	///
	/// # Errors
	/// Returns an error if a limit is out of range, or the database read fails.
	pub async fn read_gaps(self, db: &mut PgConnection) -> Result<Neighbors> {
		self.read(db, true).await
	}
	async fn read(self, db: &mut PgConnection, only_gaps: bool) -> Result<Neighbors> {
		let Self {
			center,
			radius_ly: radius,
			tier,
			minimum_normalizer_revision: revision,
			max_systems: limit,
		} = self;
		center.validate()?;
		ensure!(
			radius.is_finite()
				&& (0.0..=1000.0).contains(&radius)
				&& (1..=100_000).contains(&limit)
				&& (1..=65535).contains(&revision),
			"invalid bounded cache read"
		);
		let rows = sqlx::query(
			"SELECT * \
			FROM (SELECT s.id,s.system_address::text AS address,p.x_ly,p.y_ly,p.z_ly,\
			public.cube(ARRAY[p.x_ly,p.y_ly,p.z_ly]) <-> public.cube(ARRAY[$1::float8,\
			$2::float8,$3::float8]) AS distance_ly,NOT EXISTS(SELECT 1 FROM \
			edda_catalog.source_system_coverage c JOIN edda_catalog.source_artifact a \
			USING(artifact_key) LEFT JOIN edda_catalog.source_projection_activation v ON \
			v.provider=a.provider AND v.source_snapshot_key=a.source_snapshot_key AND \
			v.system_id=c.system_id AND v.family=CASE WHEN c.tier='system_coordinates' THEN \
			'system' ELSE 'body' END WHERE c.system_id=s.id AND c.tier=$5 AND c.status IN \
			('partial','complete') AND a.normalizer_revision>=$6 AND (v.active_revision IS \
			NULL OR v.active_revision=a.normalizer_revision)) AS needs_work FROM \
			edda_catalog.system_positions p JOIN edda_catalog.system_catalog s ON \
			s.id=p.system_id WHERE public.cube(ARRAY[p.x_ly,p.y_ly,p.z_ly]) <@ \
			public.cube_enlarge(public.cube(ARRAY[$1::float8,$2::float8,$3::float8]),\
			$4::float8,3) AND public.cube(ARRAY[p.x_ly,p.y_ly,p.z_ly]) <-> \
			public.cube(ARRAY[$1::float8,$2::float8,$3::float8]) <= $4::float8) candidates \
			WHERE (NOT $8 OR needs_work) ORDER BY distance_ly,id \
			LIMIT $7",
		)
		.bind(center.x)
		.bind(center.y)
		.bind(center.z)
		.bind(radius)
		.bind(tier.as_str())
		.bind(i32::try_from(revision).context("invalid bounded cache read")?)
		.bind(i64::from(limit) + 1)
		.bind(only_gaps)
		.fetch_all(db)
		.await?;
		let truncated = rows.len() > limit as usize;
		let systems = rows
			.into_iter()
			.take(limit as usize)
			.map(|r| {
				Ok(CacheSystem {
					id: SystemId::new(r.get("id"))?,
					address: r.get::<String, _>("address").parse()?,
					position: Some(PositionLy {
						x: r.get("x_ly"),
						y: r.get("y_ly"),
						z: r.get("z_ly"),
					}),
					needs_work: r.get("needs_work"),
				})
			})
			.collect::<Result<Vec<_>>>()?;
		Ok(Neighbors { systems, truncated })
	}
}
/// Turns the catalog's numbers of systems into the game's.
///
/// The result is sorted by the catalog's number and not in the order of `ids`.
///
/// # Errors
///
/// Returns an error if an ID is unknown or occurs twice, if there are more than 100,000,
/// or if the database read fails.
pub async fn addresses_for_ids(
	db: &mut PgConnection,
	ids: &[SystemId],
) -> Result<Vec<SystemAddress>> {
	ensure!(ids.len() <= 100_000, "system ID read exceeds bound");
	let values = ids.iter().map(|v| v.get()).collect::<Vec<_>>();
	let addresses: Vec<String> = sqlx::query_scalar(
		"SELECT system_address::text \
		FROM edda_catalog.system_catalog WHERE id=ANY($1) \
		ORDER BY id",
	)
	.bind(values)
	.fetch_all(db)
	.await?;
	ensure!(
		addresses.len() == ids.len(),
		"unknown or duplicate system ID"
	);
	addresses.into_iter().map(|v| v.parse()).collect()
}

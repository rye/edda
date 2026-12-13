//! Bounded public read ports for cache policy. No policy/private SQL lives here.
use crate::import::DetailTier;
use anyhow::{Context, Result, ensure};
use edda_domain::{PositionLy, SystemAddress, SystemId};
use sqlx::{PgConnection, Row};

#[derive(Debug, Clone)]
pub struct CacheSystem {
	pub id: SystemId,
	pub address: SystemAddress,
	pub position: Option<PositionLy>,
	pub needs_work: bool,
}
/// # Errors
///
/// Returns an error if the center, radius, revision, or result limit is invalid, or the
/// database read fails.
pub async fn systems_within(
	db: &mut PgConnection,
	center: PositionLy,
	radius: f64,
	tier: DetailTier,
	revision: u32,
	limit: u32,
) -> Result<(Vec<CacheSystem>, bool)> {
	read_within(db, center, radius, tier, revision, (limit, false)).await
}
/// # Errors
///
/// Returns an error if the center, radius, revision, or result limit is invalid, or the
/// database read fails.
pub async fn gaps_within(
	db: &mut PgConnection,
	center: PositionLy,
	radius: f64,
	tier: DetailTier,
	revision: u32,
	limit: u32,
) -> Result<(Vec<CacheSystem>, bool)> {
	read_within(db, center, radius, tier, revision, (limit, true)).await
}
async fn read_within(
	db: &mut PgConnection,
	center: PositionLy,
	radius: f64,
	tier: DetailTier,
	revision: u32,
	mode: (u32, bool),
) -> Result<(Vec<CacheSystem>, bool)> {
	let (limit, only_gaps) = mode;
	center.validate()?;
	ensure!(
		radius.is_finite()
			&& (0.0..=1000.0).contains(&radius)
			&& (1..=100_000).contains(&limit)
			&& (1..=65535).contains(&revision),
		"invalid bounded cache read"
	);
	let rows=sqlx::query("SELECT * FROM (SELECT s.id,s.system_address::text AS address,p.x_ly,p.y_ly,p.z_ly,public.cube(ARRAY[p.x_ly,p.y_ly,p.z_ly]) <-> public.cube(ARRAY[$1::float8,$2::float8,$3::float8]) AS distance_ly,NOT EXISTS(SELECT 1 FROM edda_catalog.source_system_coverage c JOIN edda_catalog.source_artifact a USING(artifact_key) LEFT JOIN edda_catalog.source_projection_activation v ON v.provider=a.provider AND v.source_snapshot_key=a.source_snapshot_key AND v.system_id=c.system_id AND v.family=CASE WHEN c.tier='system_coordinates' THEN 'system' ELSE 'body' END WHERE c.system_id=s.id AND c.tier=$5 AND c.status IN ('partial','complete') AND a.normalizer_revision>=$6 AND (v.active_revision IS NULL OR v.active_revision=a.normalizer_revision)) AS needs_work FROM edda_catalog.system_positions p JOIN edda_catalog.system_catalog s ON s.id=p.system_id WHERE public.cube(ARRAY[p.x_ly,p.y_ly,p.z_ly]) <@ public.cube_enlarge(public.cube(ARRAY[$1::float8,$2::float8,$3::float8]),$4::float8,3) AND public.cube(ARRAY[p.x_ly,p.y_ly,p.z_ly]) <-> public.cube(ARRAY[$1::float8,$2::float8,$3::float8]) <= $4::float8) candidates WHERE (NOT $8 OR needs_work) ORDER BY distance_ly,id LIMIT $7")
        .bind(center.x).bind(center.y).bind(center.z).bind(radius).bind(tier.as_str()).bind(i32::try_from(revision).context("invalid bounded cache read")?).bind(i64::from(limit)+1).bind(only_gaps).fetch_all(db).await?;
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
	Ok((systems, truncated))
}
/// # Errors
///
/// Returns an error if the ID scope is out of bounds, the query fails, or a returned address
/// is invalid.
pub async fn addresses_for_ids(
	db: &mut PgConnection,
	ids: &[SystemId],
) -> Result<Vec<SystemAddress>> {
	ensure!(ids.len() <= 100_000, "system ID read exceeds bound");
	let values = ids.iter().map(|v| v.get()).collect::<Vec<_>>();
	let addresses: Vec<String> = sqlx::query_scalar(
		"SELECT system_address::text FROM edda_catalog.system_catalog WHERE id=ANY($1) ORDER BY id",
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

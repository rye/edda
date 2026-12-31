//! A fixed copy of what the cache wants, for a scan of a whole data file.
use crate::read_policy;
use anyhow::{Context, Result, ensure};
use edd_domain::{CoarseInterest, PositionLy, SystemAddress, SystemObservation};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Connection, PgConnection, Row};

/// The area of one active demand.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScanSphere {
	/// The middle of the area.
	pub center: PositionLy,
	/// The radius in light-years.
	pub radius_ly: f64,
}
/// The systems whose details the cache wants, as they were at one moment.
///
/// A program that reads through a large file (`edd-importer`) asks [`admits`](Self::admits) for
/// each system in it. The selection does not change during the scan, even if the commander
/// moves. It contains the commander's position, so treat it as private data.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrozenScanSelection {
	/// The version of this format, which is 1.
	pub schema_version: u32,
	/// The [version](crate::Policy::version) of the policy that applied.
	pub policy_version: String,
	/// The revision of the policy that applied.
	pub policy_revision: i64,
	/// The controller's own count of changes of the interest.
	pub interest_revision: i64,
	/// Where the commander was. The position is known in a valid selection.
	pub interest: CoarseInterest,
	/// The radius around the commander in which systems are wanted, in light-years.
	pub protected_radius_ly: f64,
	/// The pinned systems, at most 4096.
	pub pins: Vec<SystemAddress>,
	/// The areas of the demands that were active, at most 256.
	///
	/// The tier of the demands is not kept.
	pub demands: Vec<ScanSphere>,
}
impl FrozenScanSelection {
	/// Checks the frozen interest, pins and demands against their bounds.
	///
	/// # Errors
	/// Returns an error if the frozen selection has unsupported or out-of-bounds values.
	pub fn validate(&self) -> Result<()> {
		self.interest.validate()?;
		ensure!(
			self.schema_version == 1
				&& self.policy_revision > 0
				&& self.interest_revision > 0
				&& self.interest.confirmed_position.is_some(),
			"scan selection requires known frozen interest/revisions"
		);
		ensure!(
			!self.policy_version.is_empty()
				&& self.policy_version.len() <= 128
				&& self
					.policy_version
					.bytes()
					.all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)),
			"invalid scan policy version"
		);
		ensure!(
			self.pins.len() <= 4096
				&& self.demands.len() <= 256
				&& self.protected_radius_ly.is_finite()
				&& (0.0..=1000.0).contains(&self.protected_radius_ly),
			"scan selection exceeds finite bounds"
		);
		for region in &self.demands {
			region.center.validate()?;
			ensure!(
				region.radius_ly.is_finite() && (0.0..=1000.0).contains(&region.radius_ly),
				"invalid frozen demand sphere"
			);
		}
		ensure!(
			serde_json::to_vec(self)?.len() <= 262_144,
			"frozen scan selection exceeds private snapshot bound"
		);
		Ok(())
	}
	/// Whether the scan should keep the details of a system.
	///
	/// It should if the system is pinned, or lies in the protected area around the commander or in
	/// the area of a demand. A system without a known position is kept only if it is pinned.
	#[must_use]
	pub fn admits(&self, system: &SystemObservation) -> bool {
		if system
			.system_address
			.is_some_and(|id| self.pins.contains(&id))
		{
			return true;
		}
		let Some(point) = system.position_ly else {
			return false;
		};
		self.interest
			.confirmed_position
			.is_some_and(|center| point.distance_ly(center) <= self.protected_radius_ly)
			|| self
				.demands
				.iter()
				.any(|sphere| point.distance_ly(sphere.center) <= sphere.radius_ly)
	}
}
/// Reads the policy, the interest, the pins and the active demands at one moment.
///
/// # Errors
/// Returns an error if policy, interests, or pins cannot be read or validated. It also returns
/// one if the commander's position is not known, or if an operator still has to accept a new
/// generation of the interest.
pub async fn freeze_scan_selection(db: &mut PgConnection) -> Result<FrozenScanSelection> {
	edd_pg_session::ensure_typed_or_idle_connection(db).await?;
	let mut tx = db.begin().await?;
	sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ,READ ONLY")
		.execute(&mut *tx)
		.await?;
	sqlx::query("SET LOCAL statement_timeout='5s'")
		.execute(&mut *tx)
		.await?;
	let (policy, policy_revision) = read_policy(&mut tx).await?;
	let row = sqlx::query(
		"SELECT projection,revision,pending_generation IS NOT NULL AS pending \
		FROM edda_cache.interest WHERE commander_id=$1",
	)
	.bind(policy.commander_id.as_str())
	.fetch_optional(&mut *tx)
	.await?
	.context("confirmed interest unavailable for broad scan")?;
	ensure!(
		!row.get::<bool, _>("pending"),
		"interest generation reconciliation required before freezing scan"
	);
	let pins: Vec<String> = sqlx::query_scalar(
		"SELECT s.system_address::text FROM edda_cache.pin p \
		JOIN edda_catalog.system_catalog s ON s.id=p.system_id \
		ORDER BY s.system_address LIMIT 4097",
	)
	.fetch_all(&mut *tx)
	.await?;
	ensure!(
		pins.len() <= policy.max_pins as usize,
		"scan pin snapshot exceeds configured bound"
	);
	let demands: Vec<Value> = sqlx::query_scalar(
		"SELECT request FROM edda_cache.demand WHERE state='active' \
		AND expires_at>clock_timestamp() ORDER BY id LIMIT 257",
	)
	.fetch_all(&mut *tx)
	.await?;
	ensure!(
		demands.len() <= 256,
		"scan demand snapshot exceeds configured bound"
	);
	let snapshot = FrozenScanSelection {
		schema_version: 1,
		policy_version: policy.version,
		policy_revision,
		interest_revision: row.get("revision"),
		interest: serde_json::from_value(row.get("projection"))?,
		protected_radius_ly: policy.protected_radius_ly,
		pins: pins.iter().map(|s| s.parse()).collect::<Result<_>>()?,
		demands: demands
			.into_iter()
			.map(|v| {
				Ok(ScanSphere {
					center: serde_json::from_value(v["center"].clone())?,
					radius_ly: v["radius_ly"]
						.as_f64()
						.context("invalid frozen demand radius")?,
				})
			})
			.collect::<Result<_>>()?,
	};
	snapshot.validate()?;
	tx.commit().await?;
	Ok(snapshot)
}

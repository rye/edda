use crate::{catalog_generation, read};
use anyhow::{Result, ensure};
use edd_domain::{DetailTier, PositionLy};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, Row};

const MAX_SOURCES: usize = 16;
const MAX_SYSTEMS_PER_SOURCE: i64 = 100_000;

/// A region of the galaxy to ask [`coverage_for_region`] about.
#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
pub struct CoverageSphere {
	/// The middle of the region, in the game's galactic coordinates.
	pub center_ly: PositionLy,
	/// The radius of the region in light-years.
	pub radius_ly: f64,
}

impl CoverageSphere {
	fn validate(self) -> Result<()> {
		self.center_ly.validate()?;
		ensure!(
			self.radius_ly.is_finite() && self.radius_ly >= 0.0,
			"coverage radius must be finite and nonnegative"
		);
		Ok(())
	}

	#[expect(
		clippy::float_cmp,
		reason = "only an exact coordinate match has zero displacement"
	)]
	fn contains(self, request: Self) -> bool {
		// Manhattan distance bounds Euclidean distance from above. Round each
		// nontrivial operation outward. Overflow or an uncertain boundary
		// can rule out a proof but cannot silently admit an uncovered point.
		let delta = |a: f64, b: f64| if a == b { 0.0 } else { (a - b).abs().next_up() };
		let add = |a: f64, b: f64| {
			if a == 0.0 || b == 0.0 {
				a + b
			} else {
				(a + b).next_up()
			}
		};
		let dx = delta(self.center_ly.x, request.center_ly.x);
		let dy = delta(self.center_ly.y, request.center_ly.y);
		let dz = delta(self.center_ly.z, request.center_ly.z);
		// Leave room for rounding in the extractor's distance calculation,
		// including when the two spheres share a center.
		add(add(add(dx, dy), dz), request.radius_ly).next_up() < self.radius_ly
	}
}

struct SelectionEvidence {
	sphere: CoverageSphere,
	scanned: i64,
	selected: i64,
}

fn selection_evidence(manifest: &Value, families: &Value) -> Option<SelectionEvidence> {
	// EDSM prepared artifacts contain a single system/body pair, including
	// pairs fetched by regional acquisition. Only the Spansh dump extractor
	// scans the supplied source's entire system population for a sphere.
	if manifest["source"] != "spansh"
		|| manifest["source_scan_complete"] != true
		|| manifest["source_container"]["full_decoded_eof_checked"] != true
		|| manifest["systems_unlocated"] != 0
		|| manifest.get("quarantine").is_some()
		|| manifest.get("quarantined_records").is_some_and(|n| n != 0)
		|| manifest.get("projection_families").is_none()
		|| *families != json!(["body", "system"])
	{
		return None;
	}
	let scanned = manifest["systems_scanned"].as_i64()?;
	let selected = manifest["systems_selected"].as_i64()?;
	if !(0..=scanned).contains(&selected) || manifest["systems_located"].as_i64() != Some(scanned) {
		return None;
	}
	let sphere = CoverageSphere {
		center_ly: serde_json::from_value(manifest["center_ly"].clone()).ok()?,
		radius_ly: manifest["radius_ly"].as_f64()?,
	};
	sphere.validate().ok()?;
	Some(SelectionEvidence {
		sphere,
		scanned,
		selected,
	})
}

pub(crate) async fn record_source_sphere(
	db: &mut PgConnection,
	artifact_key: &str,
	manifest: &Value,
	families: &Value,
) -> Result<()> {
	if let Some(evidence) = selection_evidence(manifest, families) {
		let center = evidence.sphere.center_ly;
		sqlx::query(
			"INSERT INTO edda_catalog.source_sphere
			 (artifact_key,x_ly,y_ly,z_ly,radius_ly,systems_scanned,systems_selected)
			 VALUES($1,$2,$3,$4,$5,$6,$7)",
		)
		.bind(artifact_key)
		.bind(center.x)
		.bind(center.y)
		.bind(center.z)
		.bind(evidence.sphere.radius_ly)
		.bind(evidence.scanned)
		.bind(evidence.selected)
		.execute(db)
		.await?;
	}
	Ok(())
}

struct Candidate {
	sphere: CoverageSphere,
	expected_members: i64,
}

#[derive(Clone, Copy)]
struct RetainedCounts {
	tier: DetailTier,
	members: i64,
	complete: i64,
	active: i64,
	expected_policy: i64,
}

impl Candidate {
	fn can_cover(&self, request: CoverageSphere) -> bool {
		self.expected_members <= MAX_SYSTEMS_PER_SOURCE && self.sphere.contains(request)
	}

	fn proves(&self, request: CoverageSphere, tier: DetailTier, counts: RetainedCounts) -> bool {
		self.can_cover(request)
			&& counts.tier == tier
			&& counts.members == self.expected_members
			&& counts.complete == self.expected_members
			&& counts.active == self.expected_members
			&& counts.expected_policy == self.expected_members
	}
}

#[derive(Debug, PartialEq, Eq)]
enum Verdict {
	Unknown,
	Unproven,
	Incomplete,
	Complete,
}

impl Verdict {
	fn consider(
		self,
		request: CoverageSphere,
		tier: DetailTier,
		candidate: &Candidate,
		counts: Option<RetainedCounts>,
	) -> Self {
		match counts {
			Some(counts) if candidate.proves(request, tier, counts) => Self::Complete,
			Some(_) => Self::Incomplete,
			None if self == Self::Unknown => Self::Unproven,
			None => self,
		}
	}

	fn status_and_reason(
		&self,
		candidates_truncated: bool,
	) -> (&'static str, Option<&'static str>) {
		if candidates_truncated && *self != Self::Complete {
			return ("partial", Some("source_sphere_candidate_limit_reached"));
		}
		match self {
			Self::Unknown => (
				"unknown",
				Some("no_retained_source_sphere_with_radius_margin"),
			),
			Self::Unproven => (
				"partial",
				Some("no_containing_source_sphere_proven_within_limits"),
			),
			Self::Incomplete => (
				"partial",
				Some("source_membership_or_active_tier_coverage_incomplete"),
			),
			Self::Complete => ("complete", None),
		}
	}
}

/// Checks whether the catalog has all of a region that one source had, as JSON.
///
/// That is proved only if a single extract from Spansh covers a larger sphere around the
/// region, was imported with [`load_extract`](crate::load_extract), and still has all its
/// systems with complete coverage of `tier`. The provider's file must have had no faulty
/// or unidentified records, and a position for each system. An extract with more than
/// 100,000 systems proves nothing.
///
/// The `status` is one of these, and `reason` says why it is not complete:
///
/// - `complete`: proved. This is about the source, not about the game.
/// - `partial`: an extract that was imported like that has a larger sphere, but it is not
///   known to contain the region, or some of its data is missing.
/// - `unknown`: no such extract has a larger sphere.
///
/// At most 16 extracts are checked. If there were more, `candidates_truncated` is true.
///
/// The table behind this is not readable for the role of
/// [`configure_material_reader`](crate::configure_material_reader).
///
/// # Errors
///
/// Returns an error if the sphere is invalid or the database fails.
pub async fn coverage_for_region(
	db: &mut PgConnection,
	request: CoverageSphere,
	tier: DetailTier,
) -> Result<Value> {
	request.validate()?;
	let mut tx = read::transaction(db).await?;
	let generation = catalog_generation(&mut tx).await?;
	let rows = sqlx::query(
		"SELECT g.*,a.provider,a.source_sha256,a.normalizer_revision
		 FROM edda_catalog.source_sphere g
		 JOIN edda_catalog.source_artifact a USING(artifact_key)
		 WHERE g.radius_ly > $1
		 ORDER BY g.artifact_key LIMIT $2",
	)
	.bind(request.radius_ly)
	.bind(i64::try_from(MAX_SOURCES)? + 1)
	.fetch_all(&mut *tx)
	.await?;
	let candidates_truncated = rows.len() > MAX_SOURCES;
	let mut proof = None;
	let mut verdict = Verdict::Unknown;
	for row in rows.into_iter().take(MAX_SOURCES) {
		let candidate = Candidate {
			sphere: CoverageSphere {
				center_ly: PositionLy {
					x: row.try_get("x_ly")?,
					y: row.try_get("y_ly")?,
					z: row.try_get("z_ly")?,
				},
				radius_ly: row.try_get("radius_ly")?,
			},
			expected_members: row.try_get("systems_selected")?,
		};
		let artifact_key: &str = row.try_get("artifact_key")?;
		let counts = if candidate.can_cover(request) {
			// Count members of the entire extract, including those outside the
			// request and those with no coverage row. Current positions are mutable
			// and cannot establish artifact membership.
			let (members, complete, active, expected_policy) =
				sqlx::query_as::<_, (i64, i64, i64, i64)>(
					"SELECT count(*),
				count(*) FILTER(WHERE c.status='complete' AND c.completed_at IS NOT NULL),
				count(*) FILTER(WHERE p.active_revision=a.normalizer_revision),
				count(*) FILTER(WHERE c.selection_policy='exact-source-system-fields-v1')
			 FROM (
				SELECT system_id FROM edda_catalog.system_source
				WHERE artifact_key=$1 ORDER BY system_id LIMIT $3
			 ) s
			 JOIN edda_catalog.source_artifact a ON a.artifact_key=$1
			 LEFT JOIN edda_catalog.source_system_coverage c
				ON c.artifact_key=a.artifact_key AND c.system_id=s.system_id AND c.tier=$2
			 LEFT JOIN edda_catalog.source_projection_activation p
				ON p.provider=a.provider AND p.source_snapshot_key=a.source_snapshot_key
				AND p.system_id=s.system_id
				AND p.family=CASE WHEN $2='system_coordinates' THEN 'system' ELSE 'body' END",
				)
				.bind(artifact_key)
				.bind(tier.as_str())
				.bind(candidate.expected_members + 1)
				.fetch_one(&mut *tx)
				.await?;
			Some(RetainedCounts {
				tier,
				members,
				complete,
				active,
				expected_policy,
			})
		} else {
			None
		};
		verdict = verdict.consider(request, tier, &candidate, counts);
		if verdict == Verdict::Complete {
			proof = Some(json!({
				"artifact_key": artifact_key,
				"provider": row.try_get::<&str, _>("provider")?,
				"snapshot": row.try_get::<&str, _>("source_sha256")?,
				"normalizer_revision": row.try_get::<i32, _>("normalizer_revision")?,
			}));
			break;
		}
	}
	tx.commit().await?;
	let (status, reason) = verdict.status_and_reason(candidates_truncated);
	Ok(json!({
		"status": status,
		"reason": reason,
		"scope": {"kind": "sphere", "center_ly": request.center_ly, "radius_ly": request.radius_ly},
		"tier": tier,
		"catalog_generation": generation,
		"source_proof": proof,
		"candidates_truncated": candidates_truncated,
		"interpretation": "Completeness applies only to the declared source scope and requested tier and does not establish galaxy completeness.",
	}))
}

#[cfg(test)]
mod tests {
	use super::*;

	const MATERIALS: DetailTier = DetailTier::BodyMaterials;

	fn sphere(x: f64, radius_ly: f64) -> CoverageSphere {
		CoverageSphere {
			center_ly: PositionLy { x, y: 0.0, z: 0.0 },
			radius_ly,
		}
	}

	fn candidate(x: f64, radius: f64) -> Candidate {
		Candidate {
			sphere: sphere(x, radius),
			expected_members: 2,
		}
	}

	fn retained() -> RetainedCounts {
		RetainedCounts {
			tier: MATERIALS,
			members: 2,
			complete: 2,
			active: 2,
			expected_policy: 2,
		}
	}

	fn verdict_for(request: CoverageSphere, candidates: &[Candidate]) -> Verdict {
		candidates
			.iter()
			.fold(Verdict::Unknown, |verdict, candidate| {
				if verdict == Verdict::Complete {
					return verdict;
				}
				verdict.consider(
					request,
					MATERIALS,
					candidate,
					candidate.can_cover(request).then(retained),
				)
			})
	}

	#[test]
	fn gap_between_source_spheres_stays_partial() {
		assert_eq!(
			verdict_for(
				sphere(0.0, 0.5),
				&[candidate(-2.0, 1.0), candidate(2.0, 1.0)]
			),
			Verdict::Unproven
		);
	}

	#[test]
	fn even_a_covering_union_cannot_prove_completeness() {
		// The two halves of the request have squared distance at most 2
		// from their corresponding source center, but neither covers both.
		assert_eq!(
			verdict_for(
				sphere(0.0, 1.0),
				&[candidate(-1.0, 1.5), candidate(1.0, 1.5)]
			),
			Verdict::Unproven
		);
		assert_eq!(
			verdict_for(sphere(0.0, 1.0), &[candidate(-1.0, 3.0)]),
			Verdict::Complete
		);
	}

	#[test]
	fn concentric_spheres_require_a_radius_margin() {
		let source = sphere(0.0, 1.0);
		assert!(!source.contains(sphere(0.0, 1.0)));
		assert!(!source.contains(sphere(0.0, 1.0_f64.next_down())));
		assert!(source.contains(sphere(0.0, 0.5)));
	}

	#[test]
	fn candidate_limit_is_reported_only_in_the_absence_of_a_proof() {
		for verdict in [Verdict::Unknown, Verdict::Unproven, Verdict::Incomplete] {
			assert_eq!(
				verdict.status_and_reason(true),
				("partial", Some("source_sphere_candidate_limit_reached"))
			);
		}
		assert_eq!(
			Verdict::Complete.status_and_reason(true),
			("complete", None)
		);
		assert_eq!(Verdict::Unknown.status_and_reason(false).0, "unknown");
	}

	#[test]
	fn containment_rounds_outward_at_boundaries() {
		assert!(!sphere(0.0, 1.0).contains(sphere(0.0, 1.0_f64.next_up())));
		assert!(!sphere(0.0, 1.0).contains(sphere(1.0, 0.0)));
		// Rounded subtraction or addition alone would pass these checks.
		assert!(!sphere(-f64::EPSILON / 4.0, 1.0).contains(sphere(1.0, 0.0)));
		assert!(!sphere(0.0, 1.0).contains(sphere(1.0, f64::EPSILON / 4.0)));
		assert!(!sphere(-f64::MAX, f64::MAX).contains(sphere(f64::MAX, 0.0)));
	}

	#[test]
	fn completeness_requires_the_requested_tier() {
		let request = sphere(0.0, 1.0);
		let source = candidate(0.0, 2.0);
		assert!(source.proves(request, MATERIALS, retained()));
		assert!(!source.proves(request, DetailTier::BodyDetails, retained()));
	}

	#[test]
	fn evicted_incomplete_or_missing_members_invalidate_the_proof() {
		let request = sphere(0.0, 1.0);
		let source = candidate(0.0, 2.0);
		for counts in [
			RetainedCounts {
				complete: 1,
				..retained()
			},
			RetainedCounts {
				members: 1,
				complete: 1,
				active: 1,
				expected_policy: 1,
				..retained()
			},
			RetainedCounts {
				members: 3,
				..retained()
			},
			RetainedCounts {
				expected_policy: 1,
				..retained()
			},
		] {
			assert_eq!(
				Verdict::Unknown.consider(request, MATERIALS, &source, Some(counts)),
				Verdict::Incomplete
			);
		}
	}

	#[test]
	fn superseded_projection_does_not_count() {
		assert!(!candidate(0.0, 2.0).proves(
			sphere(0.0, 1.0),
			MATERIALS,
			RetainedCounts {
				active: 1,
				..retained()
			}
		));
	}

	#[test]
	fn no_geometry_for_legacy_artifact_is_unknown() {
		assert_eq!(verdict_for(sphere(0.0, 1.0), &[]), Verdict::Unknown);
	}

	#[test]
	fn invalid_spheres_are_rejected() {
		for invalid in [
			sphere(0.0, f64::NAN),
			sphere(0.0, f64::INFINITY),
			sphere(0.0, -1.0),
			sphere(f64::NAN, 1.0),
			sphere(f64::NEG_INFINITY, 1.0),
		] {
			assert!(invalid.validate().is_err());
		}
		sphere(-1.0, 0.0).validate().unwrap();
	}

	#[test]
	fn geometry_requires_a_complete_sphere_selection() {
		let families = json!(["body", "system"]);
		let verified = json!({
			"source": "spansh", "source_scan_complete": true,
			"source_container": {"full_decoded_eof_checked": true},
			"projection_families": families, "systems_scanned": 2,
			"systems_unlocated": 0, "systems_located": 2, "systems_selected": 0,
			"center_ly": {"x": 1.0, "y": 2.0, "z": 3.0}, "radius_ly": 1.0
		});
		assert_eq!(
			selection_evidence(&verified, &families).unwrap().selected,
			0
		);
		for (field, value) in [
			("source", json!("edsm")),
			("source_scan_complete", json!(false)),
			("systems_unlocated", json!(1)),
			("systems_unlocated", Value::Null),
			("systems_located", json!(1)),
			("quarantined_records", json!(1)),
			("systems_selected", json!(3)),
		] {
			let mut unverified = verified.clone();
			unverified[field] = value;
			assert!(
				selection_evidence(&unverified, &families).is_none(),
				"{field}"
			);
		}
		assert!(selection_evidence(&verified, &json!(["body"])).is_none());
	}
}

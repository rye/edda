//! Evidence about a whole system, separate from filters on individual bodies.
use crate::body::FOOTFALL_DAYS;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Postgres, QueryBuilder};

/// How far systems without known inhabitants were surveyed. Each needs at least one planet
/// with a complete scan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Survey {
	/// All such systems, whatever else was reported.
	Overview,
	/// Every body was scanned, and reports say that nobody had mapped any planet or walked
	/// on a landable one.
	ScannedOnly,
	/// Nobody reported a map, an organism sample or a footfall. The scans can be
	/// incomplete, and somebody can have been there without a report.
	NoActivityReported,
	/// At least one landable planet of which a scan of the last 180 days said that nobody
	/// had walked there. Other planets can be mapped.
	Footfall,
}

/// SQL for a planet `b` that nobody has mapped according to its claims `c`.
pub(super) const UNMAPPED: &str = "b.kind = 3 AND c.mapped IS FALSE AND b.genera_at IS NULL";

/// SQL for a body `b` with claims `c` on which nobody had walked at a recent scan.
pub(super) fn footfall_lead() -> String {
	format!(
		"b.kind = 3 AND b.landable AND c.footfall IS FALSE
					AND c.observed_at BETWEEN now() - interval '{FOOTFALL_DAYS} days' AND now()
					AND NOT EXISTS (SELECT FROM galaxy.body_organism o
						WHERE o.system_address = b.system_address AND o.body_id = b.body_id)"
	)
}

pub(super) fn push(query: &mut QueryBuilder<Postgres>, survey: Survey) {
	// Keep the tests correlated by address. An organism or claim can be
	// present without its body, so check those independently for whole systems.
	let lead = footfall_lead();
	query.push(format!(
		" JOIN LATERAL (
			SELECT count(*) FILTER (WHERE b.kind IN (2,3) AND b.scanned_at IS NOT NULL AND b.class IS NOT NULL) AS classified,
				count(*) FILTER (WHERE b.kind = 3 AND b.class IS NOT NULL AND b.scanned_at IS NOT NULL) AS planets,
				count(*) FILTER (WHERE b.kind = 3 AND b.class = 102) AS high_metal_content,
				count(*) FILTER (WHERE b.kind = 3 AND b.class = 103 AND b.landable) AS rocky,
				(array_agg(coalesce(b.name, b.designation, 'Body ' || b.body_id) ORDER BY b.arrival_ls, b.body_id)
					FILTER (WHERE b.kind = 3 AND b.class = 103 AND b.landable))[1] AS nearest_rocky,
				min(b.arrival_ls) FILTER (WHERE b.kind = 3 AND b.class = 103 AND b.landable) AS nearest_rocky_ls,
				count(*) FILTER (WHERE {UNMAPPED}) AS unmapped,
				count(*) FILTER (WHERE {lead}) AS footfalls,
				count(*) FILTER (WHERE b.kind = 3 AND (c.mapped IS NULL OR b.landable IS NULL
					OR (b.landable AND c.footfall IS NULL))) AS unknown_claims,
				min(c.observed_at) FILTER (WHERE b.kind = 3) AS oldest_claim,
				sum(v.value_cr) FILTER (WHERE b.kind = 3) AS value_cr,
				bool_or(b.genera_at IS NOT NULL) AS surface_scanned
			FROM galaxy.body b
			LEFT JOIN galaxy.body_claim c USING (system_address, body_id)
			LEFT JOIN galaxy.body_value v USING (system_address, body_id)
			WHERE b.system_address = s.address
		) report ON report.planets > 0 AND (s.population > 0) IS NOT TRUE "
	));
	if survey == Survey::Overview {
		return;
	}
	if survey == Survey::Footfall {
		query.push(" AND report.footfalls > 0 ");
		return;
	}
	query.push(
		" AND NOT report.surface_scanned
		AND NOT EXISTS (SELECT FROM galaxy.body_claim c WHERE c.system_address = s.address AND (c.mapped OR c.footfall))
		AND NOT EXISTS (SELECT FROM galaxy.body_organism o WHERE o.system_address = s.address) "
	);
	if survey == Survey::ScannedOnly {
		query.push(" AND s.population = 0 AND report.classified = s.body_count
			AND report.unknown_claims = 0 AND report.unmapped = report.planets
			AND NOT EXISTS (SELECT FROM galaxy.body b WHERE b.system_address = s.address
				AND (b.kind IS NULL OR (b.kind IN (2,3) AND (b.class IS NULL OR b.scanned_at IS NULL)))) ");
	}
}

/// At most 100 results. Neighborhoods overlap and include the anchor.
/// Count only the returned systems, never extrapolate outside the search.
pub(super) fn count_neighbors(rows: &mut [Value]) {
	let positions: Vec<_> = rows
		.iter()
		.filter_map(|row| {
			let p = &row["position_ly"];
			Some((
				[p[0].as_f64()?, p[1].as_f64()?, p[2].as_f64()?],
				row["survey"]["footfalls"].as_u64()?,
			))
		})
		.collect();
	if rows.len() != positions.len() {
		return;
	}
	for (row, (p, _)) in rows.iter_mut().zip(&positions) {
		let mut systems = 0;
		let mut leads = 0;
		for (q, count) in &positions {
			if (0..3).map(|axis| (p[axis] - q[axis]).powi(2)).sum::<f64>() <= 30.0 * 30.0 {
				systems += 1;
				leads += count;
			}
		}
		row["survey"]["systems_within_30_ly"] = json!(systems);
		row["survey"]["footfalls_within_30_ly"] = json!(leads);
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn pockets_include_the_anchor_and_only_returned_neighbors_in_three_dimensions() {
		let mut rows = [(0, 0, 0, 3), (18, 24, 0, 5), (18, 24, 10, 2)].map(|(x, y, z, n)| {
			json!({
				"position_ly":[x,y,z], "survey":{"footfalls":n}
			})
		});
		count_neighbors(&mut rows);
		assert_eq!(rows[0]["survey"]["footfalls_within_30_ly"], 8);
		assert_eq!(rows[1]["survey"]["footfalls_within_30_ly"], 10);
		assert_eq!(rows[1]["survey"]["systems_within_30_ly"], 3);
		assert_eq!(rows[2]["survey"]["footfalls_within_30_ly"], 7);
	}
}

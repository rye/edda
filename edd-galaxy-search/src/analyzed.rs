//! Genera that this commander analyzed on bodies, from their own `ScanOrganic`
//! journal events, so that a body search can leave out bodies they finished.
//!
//! The server adds them to a search; a request cannot. Only the keys and genus
//! codes reach PostgreSQL, as bound arrays, and nothing is written.
use serde_json::Value;
use sqlx::{Postgres, QueryBuilder};
use std::collections::{BTreeMap, BTreeSet};

/// Bodies kept. Each needs an analysis of its own, so this is far more than a
/// journal has. A search binds at most this many keys.
pub const MAX_ANALYZED_BODIES: usize = 50_000;

/// The genera analyzed on each body, and how far the journal that says so goes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AnalyzedGenera {
	/// The codes in `BODY_SIGNAL` of the genera analyzed on a body, by the system
	/// address as stored in `galaxy` and the body ID.
	pub bodies: BTreeMap<(i64, i16), BTreeSet<i16>>,
	/// Said in the answer: the journal records read, gaps and omissions.
	pub coverage: Value,
}

impl AnalyzedGenera {
	/// Adds the condition that a body `b` is not finished: it lists no genus, or a
	/// genus that this commander did not analyze there.
	pub(crate) fn push_unfinished(&self, query: &mut QueryBuilder<Postgres>, genus: &str) {
		if self.bodies.is_empty() {
			return;
		}
		let mut systems = Vec::with_capacity(self.bodies.len());
		let mut bodies = Vec::with_capacity(self.bodies.len());
		let (mut pair_systems, mut pair_bodies, mut genera) = (Vec::new(), Vec::new(), Vec::new());
		for (&(system, body), analyzed) in &self.bodies {
			systems.push(system);
			bodies.push(body);
			for &code in analyzed {
				pair_systems.push(system);
				pair_bodies.push(body);
				genera.push(code);
			}
		}
		// Most bodies were never analyzed, and the first test leaves them in. A body
		// without a listed genus is never finished.
		query.push(" AND NOT ((b.system_address, b.body_id) IN (SELECT * FROM unnest(");
		query.push_bind(systems).push("::int8[], ");
		query.push_bind(bodies).push("::int2[]))");
		query.push(format!(
			" AND EXISTS (SELECT FROM galaxy.body_signal AS g
				WHERE g.system_address = b.system_address AND g.body_id = b.body_id AND {genus})
			AND NOT EXISTS (SELECT FROM galaxy.body_signal AS g
				WHERE g.system_address = b.system_address AND g.body_id = b.body_id AND {genus}
					AND (g.system_address, g.body_id, g.signal) NOT IN (SELECT * FROM unnest("
		));
		query.push_bind(pair_systems).push("::int8[], ");
		query.push_bind(pair_bodies).push("::int2[], ");
		query.push_bind(genera).push("::int2[]))))");
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn nothing_analyzed_adds_no_condition() {
		let mut query = QueryBuilder::<Postgres>::new("SELECT");
		AnalyzedGenera::default().push_unfinished(&mut query, "true");
		assert_eq!(query.sql().as_str(), "SELECT");
	}

	#[test]
	fn analyzed_bodies_are_bound_and_never_written_into_the_text() {
		let analyzed = AnalyzedGenera {
			bodies: BTreeMap::from([
				((i64::MIN, 12), BTreeSet::from([120, 122])),
				((7, 3), BTreeSet::from([104])),
			]),
			coverage: Value::Null,
		};
		let mut query = QueryBuilder::<Postgres>::new("SELECT");
		analyzed.push_unfinished(&mut query, "g.ring = 0 AND g.count IS NULL");
		let sql = query.sql();
		let sql = sql.as_str();
		for private in ["120", "122", "104", &i64::MIN.to_string()] {
			assert!(!sql.contains(private), "{sql}");
		}
		assert_eq!(sql.matches('$').count(), 5, "{sql}");
		assert!(sql.contains("NOT IN"), "{sql}");
		assert!(
			sql.contains("AND EXISTS"),
			"a body needs a listed genus: {sql}"
		);
	}
}

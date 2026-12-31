//! Validate an available public system batch without inventing missing parents.
use crate::{BodyObservation, GameBodyId};
use anyhow::{Result, ensure};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// One entry of a body's list of parents.
#[derive(Debug, Clone, Serialize)]
pub struct ParentReference {
	/// The body whose list it is.
	pub child: GameBodyId,
	/// A body that the child orbits, directly or through the parents before it.
	pub parent: GameBodyId,
	/// What the list calls the parent, for example `Planet`, `Star` or `Null`.
	///
	/// It is copied from [`BodyObservation::parents`], where the kinds are explained.
	pub kind: String,
	/// The place in the list. 0 is the nearest parent.
	pub depth: usize,
	/// Whether the parent is among the bodies that were checked.
	///
	/// If not, it may still exist: sources often leave out barycenters, and may lack
	/// bodies.
	pub resolved_in_batch: bool,
}
/// What [`validate_body_tree`] found in a system whose lists of parents are consistent.
#[derive(Debug, Serialize)]
pub struct BodyTreeValidation {
	/// All entries of all lists, ordered by the child's number and then by depth.
	pub references: Vec<ParentReference>,
	/// How many of the [`references`](Self::references) name a parent that is not among
	/// the bodies.
	///
	/// It counts entries. A missing parent that five bodies name counts five times.
	pub unresolved_parents: usize,
	/// How many bodies came without a list of parents.
	pub unknown_parent_lists: usize,
}

/// Checks who orbits whom among the bodies of one system, and returns the relations.
///
/// Pass all known bodies of the system together. A parent that is not among them is no
/// error: it is reported as unresolved. The kinds of the parents are not compared with
/// the bodies that they name. The lists of different bodies may contradict each other, as
/// long as they form no circle.
///
/// # Errors
///
/// Returns an error if a body has no [`game_body_id`](BodyObservation::game_body_id) or
/// shares it with another one, if an entry does not have exactly one kind and number, if
/// a body names itself or the same parent twice, or if bodies orbit each other in a
/// circle.
pub fn validate_body_tree(bodies: &[BodyObservation]) -> Result<BodyTreeValidation> {
	let mut by_id = BTreeMap::new();
	for body in bodies {
		let id = body.game_body_id.ok_or_else(|| {
			anyhow::anyhow!("public body has no game body ID; unresolved provider-only identity")
		})?;
		ensure!(
			by_id.insert(id, body).is_none(),
			"duplicate game body ID in a system batch"
		);
	}
	let mut references = vec![];
	let mut unknown_parent_lists = 0;
	let mut graph: BTreeMap<GameBodyId, BTreeSet<GameBodyId>> = BTreeMap::new();
	for (&child, body) in &by_id {
		let Some(parents) = &body.parents else {
			unknown_parent_lists += 1;
			continue;
		};
		let mut seen = BTreeSet::new();
		for (depth, entry) in parents.iter().enumerate() {
			let mut kinds = entry.iter();
			let (Some((kind, &raw)), None) = (kinds.next(), kinds.next()) else {
				anyhow::bail!("parent entry must have exactly one kind/ID");
			};
			let parent = GameBodyId(raw);
			ensure!(parent != child, "body cannot be its own ancestor");
			ensure!(
				seen.insert(parent),
				"duplicate ancestor in body parent chain"
			);
			// Null identifies an omitted barycentric anchor, not a known root.
			// Preserve it as unresolved if not represented by a source body.
			let resolved = by_id.contains_key(&parent);
			if resolved {
				graph.entry(child).or_default().insert(parent);
			}
			references.push(ParentReference {
				child,
				parent,
				kind: kind.clone(),
				depth,
				resolved_in_batch: resolved,
			});
		}
	}
	// Iterative DFS bounds stack memory by the supplied batch, not ancestry depth.
	let mut finished = BTreeSet::new();
	for &start in by_id.keys() {
		if finished.contains(&start) {
			continue;
		}
		let mut visiting = BTreeSet::new();
		let mut work = vec![(start, false)];
		while let Some((node, exit)) = work.pop() {
			if exit {
				visiting.remove(&node);
				finished.insert(node);
				continue;
			}
			if finished.contains(&node) {
				continue;
			}
			ensure!(
				visiting.insert(node),
				"cycle in public body parent relationships"
			);
			work.push((node, true));
			for &parent in graph.get(&node).into_iter().flatten().rev() {
				ensure!(
					!visiting.contains(&parent),
					"cycle in public body parent relationships"
				);
				if !finished.contains(&parent) {
					work.push((parent, false));
				}
			}
		}
	}
	let unresolved_parents = references.iter().filter(|r| !r.resolved_in_batch).count();
	Ok(BodyTreeValidation {
		references,
		unresolved_parents,
		unknown_parent_lists,
	})
}

#[cfg(test)]
mod tests {
	use super::*;
	fn body(id: u64, parents: Option<Vec<(&str, u64)>>) -> BodyObservation {
		BodyObservation {
			provider_id: None,
			game_body_id: Some(GameBodyId(id)),
			body_address: None,
			name: format!("Body {id}"),
			body_type: None,
			sub_type: None,
			landable: None,
			arrival_distance_ls: None,
			surface_temperature_k: None,
			parents: parents.map(|p| {
				p.into_iter()
					.map(|(k, v)| BTreeMap::from([(k.to_owned(), v)]))
					.collect()
			}),
			material_percent: None,
			observed_at: None,
		}
	}
	#[test]
	fn cycle_duplicate_and_self_parent_are_rejected() {
		validate_body_tree(&[
			body(1, Some(vec![("Planet", 2)])),
			body(2, Some(vec![("Planet", 1)])),
		])
		.unwrap_err();
		validate_body_tree(&[body(1, None), body(1, None)]).unwrap_err();
		validate_body_tree(&[body(1, Some(vec![("Planet", 1)]))]).unwrap_err();
	}
	#[test]
	fn omitted_barycenters_and_unknown_parent_lists_remain_unknown() {
		let tree =
			validate_body_tree(&[body(1, None), body(2, Some(vec![("Star", 1), ("Null", 0)]))])
				.unwrap();
		assert_eq!(tree.unresolved_parents, 1);
		assert_eq!(tree.unknown_parent_lists, 1);
		assert!(tree.references[0].resolved_in_batch);
		assert!(!tree.references[1].resolved_in_batch);
	}
	#[test]
	fn shared_ancestors_are_not_a_cycle() {
		validate_body_tree(&[
			body(1, Some(vec![])),
			body(2, Some(vec![("Star", 1)])),
			body(3, Some(vec![("Planet", 2), ("Star", 1)])),
		])
		.unwrap();
	}
}

//! Validate an available public system batch without inventing missing parents.
use crate::{BodyObservation, GameBodyId};
use anyhow::{Result, ensure};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize)]
pub struct ParentReference {
    pub child: GameBodyId,
    pub parent: GameBodyId,
    pub kind: String,
    pub depth: usize,
    pub resolved_in_batch: bool,
}
#[derive(Debug, Serialize)]
pub struct BodyTreeValidation {
    pub references: Vec<ParentReference>,
    pub unresolved_parents: usize,
    pub unknown_parent_lists: usize,
}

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
            ensure!(
                entry.len() == 1,
                "parent entry must have exactly one kind/ID"
            );
            let (kind, &raw) = entry.first_key_value().unwrap();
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
        assert!(
            validate_body_tree(&[
                body(1, Some(vec![("Planet", 2)])),
                body(2, Some(vec![("Planet", 1)]))
            ])
            .is_err()
        );
        assert!(validate_body_tree(&[body(1, None), body(1, None)]).is_err());
        assert!(validate_body_tree(&[body(1, Some(vec![("Planet", 1)]))]).is_err());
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

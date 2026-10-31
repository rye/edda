use edda_commander_state::{Projection, ReconciliationStatus as Status};
use serde_json::json;
use std::collections::BTreeMap;
fn state() -> Projection {
    Projection {
        parser_version: 3,
        material_inventory: BTreeMap::from([(
            "Raw".into(),
            BTreeMap::from([("iron".into(), 10), ("polonium".into(), 0)]),
        )]),
        inventory_complete: BTreeMap::from([("Raw".into(), true)]),
        ..Default::default()
    }
}
#[test]
fn reconciliation_compares_complete_categories_without_mutating_projection() {
    let p = state();
    let before = serde_json::to_vec(&p).unwrap();
    let report = p.reconcile_materials(
        &json!({"event":"Materials","Raw":[{"Name":"IRON","Count":10}],"Encoded":[]}),
    );
    assert_eq!(report.len(), 2);
    assert_eq!(report[0].status, Status::Match);
    assert_eq!(report[1].status, Status::Unverifiable);
    let report =
        p.reconcile_materials(&json!({"event":"Materials","Raw":[{"Name":"polonium","Count":3}]}));
    assert_eq!(report[0].status, Status::Mismatch);
    let changes = &report[0].differences;
    assert_eq!(
        (
            changes[0].name.as_str(),
            changes[0].calculated,
            changes[0].reported
        ),
        ("iron", 10, 0)
    );
    assert_eq!(
        (
            changes[1].name.as_str(),
            changes[1].calculated,
            changes[1].reported
        ),
        ("polonium", 0, 3)
    );
    assert_eq!(serde_json::to_vec(&p).unwrap(), before);
}
#[test]
fn missing_incomplete_and_invalid_snapshots_are_never_verified() {
    let mut p = state();
    for raw in [
        json!(null),
        json!(-1),
        json!([{"Name":"iron","Count":-1}]),
        json!([{"Name":"iron","Count":1},{"Name":"IRON","Count":2}]),
        json!([{"Name":"","Count":0}]),
        json!([{"Name":"x".repeat(257),"Count":0}]),
        json!(vec![json!({"Name":"iron","Count":0}); 1025]),
    ] {
        assert_eq!(
            p.reconcile_materials(&json!({"event":"Materials","Raw":raw}))[0].status,
            Status::InvalidSnapshot
        );
    }
    assert!(
        p.reconcile_materials(&json!({"event":"Music","Raw":[]}))
            .is_empty()
    );
    assert!(
        p.reconcile_materials(&json!({"event":"Materials"}))
            .is_empty()
    );
    p.inventory_complete.insert("Raw".into(), false);
    let report =
        p.reconcile_materials(&json!({"event":"Materials","Raw":[{"Name":"iron","Count":10}]}));
    assert_eq!(report[0].status, Status::Unverifiable);
    assert!(report[0].differences.is_empty());
}

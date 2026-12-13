use anyhow::Result;
use edda_galaxy_contract::*;
use serde_json::{Value, json};

fn fixtures() -> Value {
	serde_json::from_str(include_str!("fixtures/rules.json")).unwrap()
}
fn position(v: &Value) -> PositionLy {
	PositionLy {
		x: v[0].as_f64().unwrap(),
		y: v[1].as_f64().unwrap(),
		z: v[2].as_f64().unwrap(),
	}
}

#[test]
fn shared_identity_and_world_vectors() -> Result<()> {
	for id in fixtures()["identities"].as_array().unwrap() {
		let address: SystemAddress = serde_json::from_value(id.clone())?;
		assert_eq!(serde_json::to_value(address)?, *id);
		let live = SystemKey {
			world: World::Live,
			address,
		};
		let legacy = SystemKey {
			world: World::Legacy,
			address,
		};
		assert_ne!(live, legacy);
	}
	for bad in [
		json!(18_446_744_073_709_551_615_u64),
		json!("-1"),
		json!("18446744073709551616"),
		json!("00"),
		json!("0001"),
	] {
		assert!(serde_json::from_value::<SystemAddress>(bad).is_err());
	}
	Ok(())
}

#[test]
fn directory_is_narrow_and_positions_are_validated() -> Result<()> {
	let mut row = json!({"key":{"world":"live","address":"18446744073709551615"},
		"name":"Synthetic", "position_ly":{"x":0,"y":0,"z":0}});
	serde_json::from_value::<DirectoryEntry>(row.clone())?.validate()?;
	row["star_class"] = json!("G");
	assert!(serde_json::from_value::<DirectoryEntry>(row.clone()).is_err());
	row.as_object_mut().unwrap().remove("star_class");
	row["position_ly"]["x"] = json!(10_000_001);
	assert!(serde_json::from_value::<DirectoryEntry>(row.clone()).is_err());
	row["position_ly"]["x"] = json!(0);
	row["position_ly"]["extra"] = json!(42);
	assert!(serde_json::from_value::<DirectoryEntry>(row).is_err());
	Ok(())
}

#[test]
fn ticks_half_open_edges_and_negative_roots() -> Result<()> {
	for row in fixtures()["positions"].as_array().unwrap() {
		let p = position(&row["xyz"]);
		assert_eq!(serde_json::to_value(ticks(p)?)?, row["ticks"]);
		let cell = Cell::root_for(p)?;
		assert_eq!(cell.readable(), row["root"].as_str().unwrap());
		assert!(cell.contains(p)?);
		assert_eq!(
			serde_json::from_value::<Cell>(serde_json::to_value(cell)?)?,
			cell
		);
	}
	let root = Cell::root_for(PositionLy {
		x: 0.,
		y: 0.,
		z: 0.,
	})?;
	assert_eq!(
		root.child(7)?.bounds_ticks(),
		([524_288; 3], [1_048_576; 3])
	);
	assert_eq!(
		root.child(1)?.bounds_ticks(),
		([524_288, 0, 0], [1_048_576, 524_288, 524_288])
	);
	let mut cell = root;
	for _ in 0..MAX_DEPTH {
		cell = cell.child(0)?;
	}
	assert_eq!(cell.bounds_ticks(), ([0; 3], [1; 3]));
	assert!(cell.child(0).is_err());
	assert!(root.child(8).is_err());
	assert!(serde_json::from_value::<Cell>(json!({"root":[0,0,0],"path":2})).is_err());
	assert_eq!(root.compact()[12..], 1u64.to_be_bytes());
	let multilevel = Cell::root_for(PositionLy {
		x: -1.,
		y: 1024.,
		z: 0.,
	})?
	.child(1)?
	.child(6)?;
	assert_eq!(multilevel.readable(), "v1/-1/1/0/16");
	assert_eq!(
		multilevel.bounds_ticks(),
		(
			[-524_288, 1_310_720, 262_144],
			[-262_144, 1_572_864, 524_288]
		)
	);
	assert_eq!(
		multilevel.compact(),
		[
			255, 255, 255, 255, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 78
		]
	);
	let boundary = PositionLy {
		x: 512.,
		y: 0.,
		z: 0.,
	};
	assert!(root.child(1)?.contains(boundary)?);
	assert!(!root.child(0)?.contains(boundary)?);
	assert!(root.child(0)?.contains(PositionLy {
		x: 511.999_023_437_5,
		..boundary
	})?);
	assert!(!root.child(1)?.contains(PositionLy {
		x: 1024.,
		..boundary
	})?);
	Ok(())
}

#[test]
fn impossible_coverage_receipts_fail_closed() {
	let contradictory = Accounting {
		scanned_records: 2,
		selected_records: 2,
		index_committed_records: 2,
		details_committed_records: 2,
		unique_index_systems: 2,
		unique_detail_systems: 1,
		duplicate_records: 1,
		parser_eof: true,
		decompressor_eof: true,
		..Accounting::default()
	};
	assert!(contradictory.completed().is_err());
	let good = Accounting {
		scanned_records: 1,
		selected_records: 1,
		index_committed_records: 1,
		details_committed_records: 1,
		unique_index_systems: 1,
		unique_detail_systems: 1,
		parser_eof: true,
		decompressor_eof: true,
		..Accounting::default()
	};
	assert!(good.completed().unwrap());
	let mut bad = good.clone();
	bad.unique_index_systems = 0;
	assert!(bad.completed().is_err());
	bad = good.clone();
	bad.unique_detail_systems = 0;
	assert!(bad.completed().is_err());
	bad = good.clone();
	bad.index_committed_records = 0;
	assert!(bad.completed().is_err());
	bad = good;
	bad.scanned_records = 2;
	bad.selected_records = 2;
	bad.index_committed_records = 2;
	assert!(bad.completed().is_err());
}

#[test]
fn region_vectors_and_pinned_run_boundaries() {
	for row in fixtures()["regions"].as_array().unwrap() {
		assert_eq!(
			serde_json::to_value(region(position(&row["xyz"]))).unwrap(),
			row["region"],
			"{row}"
		);
	}
	let map: Value = serde_json::from_str(include_str!(
		"../../assets/elite-dangerous-region-map/RegionMapData.json"
	))
	.unwrap();
	let mut region_cells = 0;
	let mut runs = 0;
	for (z, row) in map["regionmap"].as_array().unwrap().iter().enumerate() {
		let mut x = 0;
		for run in row.as_array().unwrap() {
			let width = usize::try_from(run[0].as_u64().unwrap()).expect("bounded fixture value");
			let id = run[1].as_u64().unwrap();
			if id == 18 {
				region_cells += width;
				runs += 1;
				for px in [x, x + width - 1] {
					let p = PositionLy {
						x: -49985.
							+ (f64::from(u32::try_from(px).expect("bounded fixture value")) + 0.5)
								* 4096.
								/ 83.,
						y: 0.,
						z: -24105.
							+ (f64::from(u32::try_from(z).expect("bounded fixture value")) + 0.5)
								* 4096.
								/ 83.,
					};
					assert_eq!(region(p), Some(18));
				}
			}
			x += width;
		}
		assert_eq!(x, 2048);
	}
	assert_eq!((runs, region_cells), (237, 46302));
	assert_eq!(
		region(PositionLy {
			x: 0.,
			y: f64::NAN,
			z: 0.
		}),
		None
	);
}

#[test]
fn progress_requires_eof_and_separate_commits() -> Result<()> {
	let mut a = Accounting {
		scanned_records: 4,
		selected_records: 1,
		outside_records: 2,
		invalid_unlocated_records: 1,
		duplicate_records: 1,
		index_committed_records: 3,
		details_committed_records: 1,
		unique_index_systems: 2,
		unique_detail_systems: 1,
		..Accounting::default()
	};
	assert!(!a.completed()?);
	a.parser_eof = true;
	assert!(!a.completed()?);
	a.decompressor_eof = true;
	assert!(!a.completed()?);
	a.invalid_unlocated_records = 0;
	a.scanned_records = 3;
	assert!(a.completed()?);
	a.details_committed_records = 0;
	a.unique_detail_systems = 0;
	assert!(!a.completed()?);
	assert!(a.index_completed()?);
	assert!(!a.details_completed()?);
	a.scanned_records = 2;
	assert!(a.validate().is_err());
	Ok(())
}

#[test]
fn completion_cannot_hide_duplicate_or_failed_records() -> Result<()> {
	let complete = Accounting {
		scanned_records: 2,
		selected_records: 2,
		index_committed_records: 2,
		details_committed_records: 2,
		unique_index_systems: 2,
		unique_detail_systems: 2,
		parser_eof: true,
		decompressor_eof: true,
		..Accounting::default()
	};
	assert!(complete.completed()?);
	let mut bad = complete.clone();
	bad.unique_detail_systems = 1;
	bad.duplicate_records = 1;
	assert!(bad.completed().is_err());
	bad = complete.clone();
	bad.duplicate_records = 1;
	assert!(bad.completed().is_err());
	bad = complete;
	bad.failed_deferred_records = 1;
	assert!(bad.completed().is_err());
	Ok(())
}

#[test]
fn incompatible_checkpoints_cannot_resume() -> Result<()> {
	let binding = ImportBinding {
		artifact_sha256: "a".repeat(64),
		contract: VERSION.into(),
		contract_fingerprint: contract_fingerprint()?,
		parser: "strict-array-v1".into(),
		classifier: CLASSIFIER.into(),
		transformation: "spansh-v1".into(),
		world: World::Live,
		index_scope: Scope::DumpWide,
		detail_scope: Scope::Region18,
	};
	binding.can_resume(&binding)?;
	let mut other = binding.clone();
	other.transformation.push_str("-changed");
	assert!(binding.can_resume(&other).is_err());
	other = binding.clone();
	other.index_scope = Scope::Region18;
	assert!(other.validate().is_err());
	let accounting = Accounting {
		scanned_records: 1,
		selected_records: 1,
		index_committed_records: 1,
		unique_index_systems: 1,
		parser_eof: true,
		decompressor_eof: true,
		..Accounting::default()
	};
	let (index, detail) = import_coverage(&binding, &accounting, true)?;
	assert_eq!(index.status, CoverageStatus::CompleteForArtifact);
	assert_eq!(detail.status, CoverageStatus::Partial);
	assert!(detail.includes_retained_legacy_islands);
	Ok(())
}

#[test]
fn all_market_structures_consume_explicit_budget() -> Result<()> {
	let f = fixtures();
	let a: MarketAllocation = serde_json::from_value(f["market_allocation"].clone())?;
	assert_eq!(a.bytes()?, f["market_total"].as_u64().unwrap());
	assert!(a.fits(45)?);
	assert!(!a.fits(44)?);
	assert!(a.fits(0).is_err());
	let overflow = MarketAllocation {
		payloads: u64::MAX,
		provenance: 1,
		..MarketAllocation::default()
	};
	assert!(overflow.bytes().is_err());
	Ok(())
}

#[test]
fn staging_address_bits_and_root_locks_are_world_scoped() -> Result<()> {
	for value in [0, i64::MAX as u64, 1 << 63, u64::MAX] {
		let address = SystemAddress::new(value);
		assert_eq!(address_from_bits(address_bits(address)), address);
	}
	assert_eq!(address_bits(SystemAddress::new(u64::MAX)), -1);
	let root = Cell::root_for(PositionLy {
		x: -1.,
		y: 0.,
		z: 0.,
	})?;
	assert_eq!(root.root_coordinates(), [-1, 0, 0]);
	assert_eq!(
		root.root_lock(World::Live)?,
		root.child(7)?.root_lock(World::Live)?
	);
	assert_ne!(root.root_lock(World::Live)?, root.root_lock(World::Legacy)?);
	Ok(())
}

#[test]
fn pinned_fingerprints_match_dda5901() -> anyhow::Result<()> {
	assert_eq!(
		contract_fingerprint()?,
		"dbbae1aca0254da56cdb7225e8abff48776e4158304cd8fa140a73bf85967a31"
	);
	Ok(())
}

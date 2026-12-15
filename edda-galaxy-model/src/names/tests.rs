use super::*;
use std::collections::HashSet;

/// Public systems: address, name and position. One per size class that occurs
/// in each kind of region.
const GENERATED: [(u64, &str, [f64; 3]); 11] = [
	(
		752_903,
		"Eephonth AA-A h0",
		[-35_713.781_25, -135.031_25, 17_712.156_25],
	),
	(
		4_850_510,
		"Tosia EG-Y g0",
		[-38_092.843_75, 10.0, 43_453.656_25],
	),
	(
		47_707_805,
		"Qoefoe HH-V f2-0",
		[-35_559.468_75, -290.375, 43_462.656_25],
	),
	(
		249_555_916,
		"Phraa Groa TO-Z e0",
		[-40_450.531_25, -36.437_5, 36_325.031_25],
	),
	(
		2_654_335,
		"Col 107 Sector CL-Y h0",
		[2_431.593_75, 407.5, -4_814.0],
	),
	(
		2_719_895,
		"NGC 2546 Sector DL-Y h0",
		[2_766.343_75, 380.125, -481.093_75],
	),
	(
		17_690_886,
		"NGC 7789 Sector FG-Y g0",
		[-6_804.187_5, -715.593_75, -3_211.156_25],
	),
	(
		141_029_901,
		"NGC 7789 Sector DB-X f1-0",
		[-7_036.718_75, -292.5, -3_004.562_5],
	),
	(
		142_074_373,
		"NGC 7789 Sector CQ-Y f0",
		[-6_740.375, -420.25, -3_330.5],
	),
	(
		1_067_402_332,
		"IC 5217 Sector AA-A e0",
		[-9_254.5, -923.187_5, -1_722.5],
	),
	(
		1_075_848_276,
		"NGC 7235 Sector DL-Y e0",
		[-9_017.437_5, 155.625, -2_008.937_5],
	),
];

fn address(value: u64) -> SystemAddress {
	SystemAddress::new(value).unwrap()
}

#[test]
fn generated_names_and_addresses_give_each_other() {
	for (value, name, position) in GENERATED {
		let address = address(value);
		assert!(address.cube().contains(position), "{name}");
		assert_eq!(address_of(name), Some(address), "{name}");
		assert_eq!(address_of(&name.to_lowercase()), Some(address), "{name}");
		let region = match naming(address, name) {
			Naming::Sector => None,
			Naming::Region(id) => Some(id),
			Naming::Own => panic!("{name} should follow from its address"),
		};
		assert_eq!(region.is_some(), name.contains(" Sector "));
		assert_eq!(generated_name(address, region).as_deref(), Some(name));
	}
}

#[test]
fn other_names_are_kept_as_they_are() {
	let sol = address(10_477_373_803);
	for name in [
		"Sol",
		// The address of another system.
		"Eephonth AA-A h0",
		// Not the spelling that the address gives.
		"EEPHONTH AA-A h0",
		"Unknown Sector AA-A h0",
		"",
	] {
		assert_eq!(naming(sol, name), Naming::Own, "{name}");
	}
	assert_eq!(naming(address(752_903), "eephonth AA-A h0"), Naming::Own);
	for name in [
		"Sol",
		"AA-A h0",
		"Eephonth AA-A",
		"Eephonth AA-A i0",
		"Eephonth AA-A h",
		"Eephonth AA-A h+1",
		"Eephonth AA-A h-1",
		"Eephonth A1-A h0",
		"Eephonth AA-A h128-0",
		"Eephonth AA-A hé",
		"Eephonth ÀA-A h0",
		"Eephonth AA-A h99999999999999999999",
		// Past the last cube of the sector would be another sector's name.
		"Nowhere At All AA-A h0",
	] {
		assert_eq!(address_of(name), None, "{name}");
	}
}

#[test]
fn every_cell_of_a_sector_round_trips() {
	let (sector, name) = sectors().min().unwrap();
	for size in 0..=7 {
		let first = sector.first_cube(size);
		let last = (1 << (7 - size)) - 1;
		for cell in [
			[0, 0, 0],
			[last, 0, 0],
			[0, last, 0],
			[0, 0, last],
			[last; 3],
		] {
			let cube =
				Cube::new(size, std::array::from_fn(|axis| first[axis] + cell[axis])).unwrap();
			let address = SystemAddress::from_parts(cube, 7).unwrap();
			let generated = generated_name(address, None).unwrap();
			assert!(generated.starts_with(name));
			assert_eq!(address_of(&generated), Some(address), "{generated}");
			assert_eq!(naming(address, &generated), Naming::Sector);
		}
	}
}

#[test]
fn tables_are_complete_and_unambiguous() {
	let names: HashSet<_> = sectors()
		.map(|(_, name)| name)
		.chain(regions().map(|(_, name, ..)| name))
		.map(str::to_ascii_lowercase)
		.collect();
	let lines = |table: &str| table.lines().skip(1).count();
	assert_eq!(sectors().count(), lines(SECTORS));
	assert_eq!(regions().count(), lines(REGIONS));
	assert_eq!(names.len(), lines(SECTORS) + lines(REGIONS));
	for (index, (id, name, size, corner)) in regions().enumerate() {
		assert_eq!(usize::try_from(id.0).unwrap(), index + 1, "{name}");
		assert!(Cube::new(size, corner).is_some(), "{name}");
	}
}

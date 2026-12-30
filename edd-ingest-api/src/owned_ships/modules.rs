//! What a slot name and the module catalog say about a module in the journal.
use edd_commander_state::owned_ships::{FittedModule, StoredModule};
use edd_galaxy_model::catalog::{MODULES, Module};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::LazyLock;

/// A module as the catalog names it.
#[derive(Debug, PartialEq, Eq, Serialize)]
struct Known {
	name: Option<&'static str>,
	category: Option<&'static str>,
	class: Option<i16>,
	rating: Option<&'static str>,
	mount: Option<&'static str>,
}

#[derive(Serialize)]
pub(super) struct Fitted<'a> {
	#[serde(flatten)]
	stated: &'a FittedModule,
	slot_kind: &'static str,
	slot_size: Option<u8>,
	module: Option<Known>,
}

#[derive(Serialize)]
pub(super) struct Stored {
	#[serde(flatten)]
	stated: StoredModule,
	module: Option<Known>,
}

pub(super) fn fitted(stated: &FittedModule) -> Fitted<'_> {
	let (slot_kind, slot_size) = slot(&stated.slot);
	Fitted {
		stated,
		slot_kind,
		slot_size,
		module: known(&stated.item),
	}
}

pub(super) fn stored(stated: StoredModule) -> Stored {
	Stored {
		module: known(&stated.item),
		stated,
	}
}

/// The kind of a slot, and its size where the name gives it.
fn slot(name: &str) -> (&'static str, Option<u8>) {
	if let Some((size, _)) = name.split_once("Hardpoint") {
		// The Type-11 has slots such as `LargeMiningHardpoint1`.
		match size.strip_suffix("Mining").unwrap_or(size) {
			"Tiny" => return ("utility", Some(0)),
			"Small" => return ("hardpoint", Some(1)),
			"Medium" => return ("hardpoint", Some(2)),
			"Large" => return ("hardpoint", Some(3)),
			"Huge" => return ("hardpoint", Some(4)),
			_ => {}
		}
	}
	match name {
		"Armour" | "PowerPlant" | "MainEngines" | "FrameShiftDrive" | "LifeSupport"
		| "PowerDistributor" | "Radar" | "FuelTank" => ("core", None),
		_ if name.starts_with("Military") => ("military", None),
		_ if name.starts_with("Slot") => {
			let size = name.split_once("_Size").map(|(_, size)| size.parse().ok());
			("optional", size.flatten())
		}
		// Slots for some modules alone, such as `Cargo01`. `CargoHatch` is not one.
		_ if ["Cargo0", "Passenger0", "LimpetController0", "FighterBay0"]
			.iter()
			.any(|start| name.starts_with(start)) =>
		{
			("optional", None)
		}
		// Paint, decals and the parts that every ship has.
		_ => ("other", None),
	}
}

fn known(item: &str) -> Option<Known> {
	static BY_SYMBOL: LazyLock<HashMap<String, &'static Module>> = LazyLock::new(|| {
		MODULES
			.iter()
			.map(|module| (module.symbol.to_ascii_lowercase(), module))
			.collect()
	});
	let item = item.to_ascii_lowercase();
	// `StoredModules` writes `$int_engine_size6_class5_name;`.
	let symbol = item
		.strip_prefix('$')
		.and_then(|item| item.strip_suffix("_name;"))
		.unwrap_or(&item);
	let module = BY_SYMBOL.get(symbol)?;
	let mount = symbol.split('_').find_map(|part| match part {
		"fixed" => Some("fixed"),
		"gimbal" => Some("gimballed"),
		"turret" => Some("turreted"),
		_ => None,
	});
	let (name, category) = if module.category == Some(SPECIAL) {
		ordinary(symbol).unzip()
	} else {
		(module.name, module.category)
	};
	Some(Known {
		name,
		category,
		class: module.class,
		rating: module.rating,
		mount: mount.filter(|_| symbol.starts_with("hpt_")),
	})
}

/// The catalog's category for special versions. Such a version has the symbol of
/// the ordinary module, whose name the catalog then lacks.
const SPECIAL: &str = "mercgear";

/// The name and category that every other size of an ordinary module has.
fn ordinary(symbol: &str) -> Option<(&'static str, &'static str)> {
	let family = family(symbol);
	let mut names = MODULES
		.iter()
		.filter(|module| module.category != Some(SPECIAL))
		.filter(|module| self::family(&module.symbol.to_ascii_lowercase()) == family)
		.filter_map(|module| module.name.zip(module.category));
	let first = names.next()?;
	names.all(|other| other == first).then_some(first)
}

/// A symbol without its mount, size and class.
fn family(symbol: &str) -> Vec<String> {
	let measure = |part: &str| {
		let number = part
			.strip_prefix("size")
			.or_else(|| part.strip_prefix("class"));
		number.is_some_and(|number| number.parse::<u8>().is_ok())
			|| matches!(
				part,
				"fixed" | "gimbal" | "turret" | "tiny" | "small" | "medium" | "large" | "huge"
			)
	};
	symbol
		.split('_')
		.filter(|part| !measure(part))
		.map(str::to_owned)
		.collect()
}

#[cfg(test)]
mod tests {
	use super::{MODULES, SPECIAL, known, slot};

	#[test]
	fn a_symbol_shared_with_a_special_version_gets_the_ordinary_name() {
		let rack = known("int_cargorack_size5_class1").unwrap();
		assert_eq!(
			(rack.name, rack.category),
			(Some("Cargo Rack"), Some("internal"))
		);
		assert_eq!((rack.class, rack.rating), (Some(5), Some("E")));
		let laser = known("hpt_beamlaser_fixed_huge").unwrap();
		assert_eq!(
			(laser.name, laser.mount),
			(Some("Beam Laser"), Some("fixed"))
		);
		for module in MODULES
			.iter()
			.filter(|module| module.category == Some(SPECIAL))
		{
			assert_ne!(known(module.symbol).unwrap().name, module.name);
		}
	}

	#[test]
	fn a_slot_name_gives_its_kind_and_sometimes_its_size() {
		for (name, expected) in [
			("Slot01_Size7", ("optional", Some(7))),
			("Slot09", ("optional", None)),
			("Military01", ("military", None)),
			("HugeHardpoint1", ("hardpoint", Some(4))),
			("TinyHardpoint4", ("utility", Some(0))),
			("MediumMiningHardpoint2", ("hardpoint", Some(2))),
			("Cargo01", ("optional", None)),
			("Passenger03", ("optional", None)),
			("LimpetController01", ("optional", None)),
			("FighterBay01", ("optional", None)),
			("CargoHatch", ("other", None)),
			("FrameShiftDrive", ("core", None)),
			("PlanetaryApproachSuite", ("other", None)),
			("PaintJob", ("other", None)),
		] {
			assert_eq!(slot(name), expected, "{name}");
		}
	}

	#[test]
	fn the_catalog_names_both_spellings_of_a_module() {
		let engine = known("$int_engine_size6_class5_name;").unwrap();
		assert_eq!(Some(&engine), known("Int_Engine_Size6_Class5").as_ref());
		assert_eq!((engine.class, engine.rating), (Some(6), Some("A")));
		assert_eq!(engine.mount, None);
		let laser = known("hpt_beamlaser_gimbal_medium").unwrap();
		assert_eq!(
			(laser.name, laser.class, laser.mount),
			(Some("Beam Laser"), Some(2), Some("gimballed"))
		);
		assert_eq!(known("synthetic_unknown_module"), None);
	}
}

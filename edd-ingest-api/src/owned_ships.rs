//! The private read of the commander's ships and modules.
use crate::read_models::Position;
use crate::unsold_data::{page_json, rows};
use edd_commander_state::owned_ships::{LIMITS, OwnedShips, ShipRow};
use edd_domain::query::{OwnedShipsQuery as Query, OwnedShipsView as View};
use serde_json::{Value, json};

mod modules;

/// `None` when the page size or the ship ID is not usable.
pub(crate) fn view(data: &OwnedShips, query: &Query, position: Position) -> Option<Value> {
	let limit = query.rows()?;
	let offset = query.offset;
	let active = data.active();
	let ship_id = match &query.ship_id {
		Some(_) if query.view != View::Modules => return None,
		Some(id) => Some(crate::body_scans::decimal(id)?),
		None => active.map(|active| active.ship_id),
	};
	let page = match query.view {
		View::Ships => rows(
			data.ships()
				.into_iter()
				.map(|row| with_gap(row, position.transport_gap)),
			offset,
			limit,
		),
		View::Modules => {
			let fitted = ship_id.map_or(&[][..], |id| data.fitted_modules(id));
			rows(fitted.iter().map(modules::fitted), offset, limit)
		}
		View::StoredModules => rows(data.stored_modules().map(modules::stored), offset, limit),
		View::FormerShips => rows(data.former_ships(), offset, limit),
	};
	let omissions = data.omissions();
	let mut view = json!({
		"schema_version": 1,
		"ships": {
			"total": data.ship_count(),
			"active_ship_id": active.map(|active| active.ship_id.to_string()),
			"active_source": active.map(|active| &active.source),
			"last_listed": data.ships_listed(),
			"former_total": data.former_ships().len(),
		},
		"stored_modules": {
			"total": data.stored_modules().len(),
			"last_listed": data.modules_listed(),
			"changed_since": data.modules_changed_since(),
		},
		"page": page_json(query.view, offset, limit, page),
		"coverage": {
			"processed_through": position.processed_through.to_string(),
			"received_through": position.received_through.to_string(),
			"transport_gap": position.transport_gap,
			"truncated": omissions.truncated(),
			"ships_may_be_outdated": position.transport_gap || data.ships_may_be_outdated(),
			"stored_modules_may_be_outdated": position.transport_gap || data.modules_may_be_outdated(),
			"omitted": omissions,
		},
		"limits": {
			"page_rows": Query::MAX_ROWS,
			"ships": LIMITS.ships,
			"modules_per_ship": LIMITS.modules_per_ship,
			"stored_modules": LIMITS.stored_modules,
			"former_ships": LIMITS.former_ships,
		},
		"caveat": "Every fact is as old as its source event. Transfer prices and times apply only to the station in last_listed. A total of 0 with last_listed null means that no list was captured. A Loadout lists fitted modules only, so an empty slot is not in the list. slot_kind and slot_size are read from the slot name; slot_size is null where the name leaves it out, as for core and military slots. module is what the catalog knows about item, or null for an item it lacks; class is the size of the module, not of its slot. A special version shares its symbol with the ordinary module, so module.name is the ordinary name.",
	});
	if query.view == View::Modules {
		let ship = ship_id.and_then(|id| data.ship(id));
		view["ship"] = json!(ship.map(|row| with_gap(row, position.transport_gap)));
	}
	Some(view)
}

/// Records after a gap wait, and any of them can change a loadout.
fn with_gap(mut row: ShipRow, gap: bool) -> ShipRow {
	if let Some(loadout) = &mut row.loadout {
		loadout.may_be_outdated |= gap;
	}
	row
}

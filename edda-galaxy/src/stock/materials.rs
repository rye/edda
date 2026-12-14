//! The two forms in which EDDN reports the offers of a fleet carrier's bartender.
//!
//! `fcmaterials_journal/1` has one array. Each entry has a stock and a demand,
//! and both are zero for an order that is sold out or complete.
//! `fcmaterials_capi/1` has an array of purchases and an object of sales keyed by
//! item ID, which is an empty array if there are none.
use super::symbol;
use crate::plausible::{Implausible, check_list_length, check_symbol};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The fields of an entry that hold its name, price and quantity.
type Fields = [&'static str; 3];

/// Price and quantity by symbol of what the carrier sells, or of what it buys.
/// An order with nothing left is no offer: the journal form does not tell which
/// side it was on. A missing side is unknown.
pub(super) fn offers(
	items: &Value,
	sale: bool,
) -> Result<Option<BTreeMap<String, Value>>, Implausible> {
	let (list, fields): (_, Fields) = match (items, sale) {
		(Value::Object(sides), true) => (sides.get("sales"), ["name", "price", "stock"]),
		(Value::Object(sides), false) => (sides.get("purchases"), ["name", "price", "outstanding"]),
		(_, true) => (Some(items), ["Name", "Price", "Stock"]),
		(_, false) => (Some(items), ["Name", "Price", "Demand"]),
	};
	let entries: Vec<&Value> = match list {
		None | Some(Value::Null) => return Ok(None),
		Some(Value::Array(list)) => list.iter().collect(),
		Some(Value::Object(list)) => list.values().collect(),
		Some(_) => return Err(Implausible("material list")),
	};
	check_list_length(entries.len())?;
	let mut offers = BTreeMap::new();
	for entry in entries {
		let [name, price, quantity] = fields.map(|field| &entry[field]);
		let symbol = symbol(name.as_str().ok_or(Implausible("material name"))?);
		if symbol.is_empty() {
			return Err(Implausible("material name"));
		}
		check_symbol(&symbol)?;
		let (Some(price), Some(quantity)) = (price.as_u64(), quantity.as_u64()) else {
			return Err(Implausible("material offer"));
		};
		let offer = json!({"price": price, "quantity": quantity});
		if quantity > 0 && offers.insert(symbol, offer).is_some() {
			return Err(Implausible("repeated material"));
		}
	}
	Ok(Some(offers))
}

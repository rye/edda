//! What each event does to the counts, by parser version.
use super::neutral::is_neutral;
use super::{Change, Direction, MaterialCategory, MaterialEventKind, Materials};
use crate::event::Event;
use crate::{
	CORRECTED_PARSER_VERSION, Disposition, EXPANDED_PARSER_VERSION,
	MATERIAL_NEUTRAL_PARSER_VERSION, MATERIAL_SPEND_PARSER_VERSION, Progress,
};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

impl Materials {
	/// `None` when this parser version has no rule about materials for the kind.
	pub(crate) fn apply(
		&mut self,
		event: &Event<'_>,
		progress: &mut Progress,
	) -> Option<Disposition> {
		if matches!(
			progress.parser_version,
			EXPANDED_PARSER_VERSION
				| MATERIAL_NEUTRAL_PARSER_VERSION
				| MATERIAL_SPEND_PARSER_VERSION
		) && let Some(disposition) = self.apply_expanded(event, progress)
		{
			return Some(disposition);
		}
		Some(match event.kind {
			"Materials" => self.apply_snapshot(event, progress),
			"MaterialCollected" => self.apply_single(
				event,
				Direction::Gained,
				MaterialEventKind::MaterialCollected,
				progress,
			),
			"MaterialDiscarded" => self.apply_single(
				event,
				Direction::Spent,
				MaterialEventKind::MaterialDiscarded,
				progress,
			),
			"MaterialTrade" => self.apply_trade(event, progress),
			_ => return None,
		})
	}

	fn apply_snapshot(&mut self, event: &Event<'_>, progress: &mut Progress) -> Disposition {
		for category in MaterialCategory::ALL {
			let Some(reported) = event.fields.get(category.as_str()) else {
				continue;
			};
			if let Some(items) = reported.as_array() {
				let mut counts = BTreeMap::new();
				let mut complete = true;
				for item in items {
					match (
						item.get("Name").and_then(Value::as_str),
						item.get("Count").and_then(Value::as_u64),
					) {
						(Some(name), Some(count)) => {
							if counts.insert(name.to_ascii_lowercase(), count).is_some() {
								complete = false;
							}
						}
						_ => complete = false,
					}
				}
				self.counts.insert(category, counts);
				self.complete.insert(category, complete);
			} else if progress.parser_version >= CORRECTED_PARSER_VERSION {
				self.complete.insert(category, false);
				progress.warn("INVALID_MATERIAL_SNAPSHOT");
			} else {
				continue;
			}
			self.observe(category, event, MaterialEventKind::Materials);
		}
		self.observed_at = event.timestamp().map(str::to_owned);
		Disposition::InventorySnapshot
	}

	fn apply_single(
		&mut self,
		event: &Event<'_>,
		direction: Direction,
		kind: MaterialEventKind,
		progress: &mut Progress,
	) -> Disposition {
		let Some(change) = Change::named(event.fields, "Name", "Count") else {
			self.invalidate("INVALID_MATERIAL_DELTA", progress);
			return Disposition::InvalidInventoryDelta;
		};
		self.change(&change, direction, event, kind, progress);
		self.observed_at = event.timestamp().map(str::to_owned);
		Disposition::InventoryDelta
	}

	/// The journal reports what was paid and what was received separately.
	fn apply_trade(&mut self, event: &Event<'_>, progress: &mut Progress) -> Disposition {
		let part = |field| Change::named(event.fields.get(field)?, "Material", "Quantity");
		let (Some(paid), Some(received)) = (part("Paid"), part("Received")) else {
			self.invalidate("INVALID_MATERIAL_TRADE", progress);
			return Disposition::InvalidInventoryTrade;
		};
		let kind = MaterialEventKind::MaterialTrade;
		self.change(&paid, Direction::Spent, event, kind, progress);
		self.change(&received, Direction::Gained, event, kind, progress);
		self.observed_at = event.timestamp().map(str::to_owned);
		Disposition::InventoryTrade
	}

	/// Parsers 3 to 5.
	fn apply_expanded(
		&mut self,
		event: &Event<'_>,
		progress: &mut Progress,
	) -> Option<Disposition> {
		if progress.parser_version == MATERIAL_SPEND_PARSER_VERSION
			&& let Some(disposition) = self.apply_spending(event, progress)
		{
			return Some(disposition);
		}
		let (field, kind) = match event.kind {
			"EngineerCraft" => ("Ingredients", MaterialEventKind::EngineerCraft),
			"Synthesis" => ("Materials", MaterialEventKind::Synthesis),
			// Rewards are optional, unlike the lists of what was spent.
			"MissionCompleted" if event.fields.get("MaterialsReward").is_none() => {
				return Some(Disposition::MissionCompleted);
			}
			"MissionCompleted" => ("MaterialsReward", MaterialEventKind::MissionCompleted),
			kind if is_neutral(kind, progress.parser_version) => {
				return Some(Disposition::IgnoredKnownEvent);
			}
			_ => return None,
		};
		Some(self.apply_listed(event, field, kind, progress))
	}

	/// Parser 5 only. Each kind's fields follow the EDCD journal documentation;
	/// commodities, credits, bonds and bounties never change a material count.
	fn apply_spending(
		&mut self,
		event: &Event<'_>,
		progress: &mut Progress,
	) -> Option<Disposition> {
		match event.kind {
			// One material per event: `Material` and `Quantity`, without a
			// category. The other documented types name no material; an
			// unknown type is not assumed to be neutral.
			"EngineerContribution" => {
				let contributed = event.fields.get("Type").and_then(Value::as_str);
				if contributed.is_some_and(|name| is_one_of(name, NON_MATERIAL_CONTRIBUTIONS)) {
					return Some(Disposition::IgnoredKnownEvent);
				}
				if !contributed.is_some_and(|name| name.eq_ignore_ascii_case("Materials")) {
					return Some(self.refuse("INVALID_MATERIAL_TRANSACTION", progress));
				}
				let item = single_item(event.fields, "Material", "Quantity");
				let kind = MaterialEventKind::EngineerContribution;
				Some(self.apply_list(&[item], event, kind, progress))
			}
			// One material per event: `Name`, `Category` and `Count`.
			"ScientificResearch" => {
				let item = single_item(event.fields, "Name", "Count");
				let kind = MaterialEventKind::ScientificResearch;
				Some(self.apply_list(&[item], event, kind, progress))
			}
			// `Materials` lists what the unlock took; `Commodities` is cargo.
			"TechnologyBroker" => Some(self.apply_listed(
				event,
				"Materials",
				MaterialEventKind::TechnologyBroker,
				progress,
			)),
			// The documented categories include Raw, Manufactured and Encoded
			// besides the Odyssey ones, so only a purchase whose every item has
			// an Odyssey category is neutral.
			"BuyMicroResources" => Some(if buys_only_microresources(event.fields) {
				Disposition::IgnoredKnownEvent
			} else {
				self.refuse("UNRESOLVED_MICRORESOURCE_CATEGORY", progress)
			}),
			_ => None,
		}
	}

	fn apply_listed(
		&mut self,
		event: &Event<'_>,
		field: &str,
		kind: MaterialEventKind,
		progress: &mut Progress,
	) -> Disposition {
		match event.fields.get(field).and_then(Value::as_array) {
			Some(items) => self.apply_list(items, event, kind, progress),
			None => self.refuse("INVALID_MATERIAL_TRANSACTION", progress),
		}
	}

	/// Reads the whole list before changing anything.
	fn apply_list(
		&mut self,
		items: &[Value],
		event: &Event<'_>,
		kind: MaterialEventKind,
		progress: &mut Progress,
	) -> Disposition {
		let mut seen = BTreeSet::new();
		let changes: Option<Vec<Change>> = items
			.iter()
			.map(|item| {
				self.listed_change(item)
					.filter(|change| seen.insert((change.category, change.name.clone())))
			})
			.collect();
		let Some(changes) = changes else {
			return self.refuse("UNRESOLVED_MATERIAL_TRANSACTION", progress);
		};
		let (direction, disposition) = match kind {
			MaterialEventKind::MissionCompleted => {
				(Direction::Gained, Disposition::InventoryReward)
			}
			_ => (Direction::Spent, Disposition::InventoryConsumption),
		};
		for change in &changes {
			self.change(change, direction, event, kind, progress);
		}
		if !changes.is_empty() {
			self.observed_at = event.timestamp().map(str::to_owned);
		}
		disposition
	}

	fn listed_change(&self, item: &Value) -> Option<Change> {
		let name = item.get("Name")?.as_str()?;
		if name.is_empty() || name.len() > 256 {
			return None;
		}
		let name = name.to_ascii_lowercase();
		Some(Change {
			count: item.get("Count")?.as_u64()?,
			category: match item.get("Category") {
				Some(category) => MaterialCategory::parse(category.as_str()?)?,
				None => self.only_category_of(&name)?,
			},
			name,
		})
	}

	/// Events that spend materials may leave out the category. Only a name that
	/// was seen in exactly one category settles it; anything else is unknown
	/// and not guessed.
	fn only_category_of(&self, name: &str) -> Option<MaterialCategory> {
		let mut categories = self
			.counts
			.iter()
			.filter(|(_, counts)| counts.contains_key(name))
			.map(|(category, _)| *category);
		let category = categories.next()?;
		categories.next().is_none().then_some(category)
	}

	fn refuse(&mut self, code: &str, progress: &mut Progress) -> Disposition {
		self.invalidate(code, progress);
		Disposition::InvalidInventoryTransaction
	}
}

impl Change {
	/// An item that names its own category.
	fn named(item: &Value, name: &str, count: &str) -> Option<Self> {
		Some(Self {
			category: MaterialCategory::parse(item.get("Category")?.as_str()?)?,
			name: item.get(name)?.as_str()?.to_ascii_lowercase(),
			count: item.get(count)?.as_u64()?,
		})
	}
}

/// Rebuilds one `{Name, Category, Count}` item from an event that reports a
/// single material in top-level fields. Absent fields stay absent, so the
/// shared validation rejects them.
fn single_item(fields: &Value, name: &str, count: &str) -> Value {
	let mut item = Map::new();
	for (from, to) in [(name, "Name"), ("Category", "Category"), (count, "Count")] {
		if let Some(value) = fields.get(from) {
			item.insert(to.into(), value.clone());
		}
	}
	Value::Object(item)
}

fn buys_only_microresources(fields: &Value) -> bool {
	let items = match fields.get("MicroResources") {
		Some(list) => list.as_array().map(Vec::as_slice),
		None => Some(std::slice::from_ref(fields)),
	};
	items.is_some_and(|items| {
		!items.is_empty()
			&& items.iter().all(|item| {
				item.get("Category")
					.and_then(Value::as_str)
					.is_some_and(|name| is_one_of(name, MICRORESOURCE_CATEGORIES))
			})
	})
}

fn is_one_of(name: &str, known: &[&str]) -> bool {
	known.iter().any(|known| known.eq_ignore_ascii_case(name))
}

/// `EngineerContribution` types that the EDCD documentation lists besides
/// `Materials`.
const NON_MATERIAL_CONTRIBUTIONS: &[&str] = &["Bond", "Bounty", "Commodity", "Credits"];

/// Odyssey microresource categories that `BuyMicroResources` documents
/// besides Raw, Manufactured and Encoded.
const MICRORESOURCE_CATEGORIES: &[&str] = &["Component", "Consumable", "Data", "Item"];

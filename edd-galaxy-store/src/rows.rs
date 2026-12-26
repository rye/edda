//! Turning reports into rows. The names of columns here are in the order in
//! which [`Batch::add`] writes them.
use crate::{
	copy::{Json, Rows},
	names::Names,
};
use edd_galaxy_model::{
	names::Naming,
	report::{
		BodyKind, BodyName, BodyReport, GASES, MATERIALS, MaterialOffers, Scan, Signals,
		StationReport, SystemReport, Unmapped,
	},
	vocabulary::Code,
};
use std::sync::LazyLock;

/// Tables that reports are written to, and two lists that only help to merge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Table {
	System,
	SystemFaction,
	SystemConflict,
	SystemPower,
	SystemSignal,
	Body,
	Ring,
	BodySignal,
	BodyClaim,
	BodyOrganism,
	CodexEntry,
	CodexSighting,
	Station,
	Market,
	CarrierMaterial,
	UnmappedFact,
	/// Groups that a report states as a whole, so that what it leaves out is gone.
	Group,
	/// Carriers that somebody noticed.
	Sighting,
}

impl Table {
	pub(crate) const ALL: [Self; 18] = [
		Self::System,
		Self::SystemFaction,
		Self::SystemConflict,
		Self::SystemPower,
		Self::SystemSignal,
		Self::Body,
		Self::Ring,
		Self::BodySignal,
		Self::BodyClaim,
		Self::BodyOrganism,
		Self::CodexEntry,
		Self::CodexSighting,
		Self::Station,
		Self::Market,
		Self::CarrierMaterial,
		Self::UnmappedFact,
		Self::Group,
		Self::Sighting,
	];

	pub(crate) fn name(self) -> &'static str {
		match self {
			Self::System => "system",
			Self::SystemFaction => "system_faction",
			Self::SystemConflict => "system_conflict",
			Self::SystemPower => "system_power",
			Self::SystemSignal => "system_signal",
			Self::Body => "body",
			Self::Ring => "ring",
			Self::BodySignal => "body_signal",
			Self::BodyClaim => "body_claim",
			Self::BodyOrganism => "body_organism",
			Self::CodexEntry => "codex_entry",
			Self::CodexSighting => "codex_sighting",
			Self::Station => "station",
			Self::Market => "market",
			Self::CarrierMaterial => "carrier_material",
			Self::UnmappedFact => "unmapped_fact",
			Self::Group => "group",
			Self::Sighting => "sighting",
		}
	}

	/// Whether the schema has the table, and not only a merge.
	pub(crate) fn is_stored(self) -> bool {
		!matches!(self, Self::Group | Self::Sighting)
	}

	#[expect(clippy::too_many_lines, reason = "a list")]
	pub(crate) fn columns(self) -> &'static [&'static str] {
		match self {
			Self::System => &[
				"address",
				"updated_at",
				"society_at",
				"factions_at",
				"power_at",
				"population",
				"x",
				"y",
				"z",
				"controlling_faction",
				"power_progress",
				"power_reinforcement",
				"power_undermining",
				"region",
				"body_count",
				"non_body_count",
				"star_class",
				"society_source",
				"allegiance",
				"government",
				"economy",
				"second_economy",
				"security",
				"power",
				"power_state",
				"powers",
				"name",
			],
			Self::SystemFaction => &[
				"system_address",
				"faction_id",
				"influence",
				"state",
				"happiness",
				"active_states",
				"pending_states",
				"recovering_states",
			],
			Self::SystemConflict => &[
				"system_address",
				"first_faction",
				"second_faction",
				"first_days_won",
				"second_days_won",
				"kind",
				"status",
				"first_stake",
				"second_stake",
			],
			Self::SystemPower => &["system_address", "progress", "power"],
			Self::SystemSignal => &["system_address", "seen_at", "kind", "count", "name"],
			Self::Body => &BODY_COLUMNS,
			Self::Ring => &[
				"system_address",
				"signals_at",
				"mass_mt",
				"inner_radius_km",
				"outer_radius_km",
				"body_id",
				"ordinal",
				"class",
				"ring_body_id",
				"name",
			],
			Self::BodySignal => &["system_address", "body_id", "ring", "signal", "count"],
			Self::BodyClaim => &[
				"system_address",
				"observed_at",
				"body_id",
				"discovered",
				"mapped",
				"footfall",
			],
			Self::BodyOrganism => &[
				"system_address",
				"first_observed_at",
				"last_observed_at",
				"body_id",
				"genus",
				"species",
				"variant",
			],
			Self::Station => &[
				"id",
				"system_address",
				"updated_at",
				"docked_at",
				"market_at",
				"modules_at",
				"ships_at",
				"market_system",
				"x",
				"y",
				"z",
				"arrival_ls",
				"latitude_deg",
				"longitude_deg",
				"faction_id",
				"body_id",
				"kind",
				"source",
				"allegiance",
				"government",
				"economy",
				"state",
				"docking_access",
				"small_pads",
				"medium_pads",
				"large_pads",
				"economies",
				"economy_shares",
				"services",
				"prohibited",
				"modules",
				"ships",
				"name",
				"given_name",
			],
			Self::Market => &[
				"station_id",
				"buy_price",
				"sell_price",
				"supply",
				"demand",
				"commodity_id",
			],
			Self::CarrierMaterial => &[
				"station_id",
				"observed_at",
				"is_sale",
				"materials",
				"prices",
				"quantities",
			],
			Self::CodexEntry => &["id", "name", "category", "subcategory"],
			Self::CodexSighting => &[
				"system_address",
				"entry_id",
				"first_seen_at",
				"last_seen_at",
				"body_id",
				"region",
			],
			Self::UnmappedFact => &["source", "observed_at", "subject", "path", "value"],
			Self::Group => &["kind", "id", "body_id", "ring", "at"],
			Self::Sighting => &["system_address", "seen_at", "call_sign", "given_name"],
		}
	}
}

static BODY_COLUMNS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
	let share = |kind: &str, name: &&str| &*format!("{kind}_{name}_pct").leak();
	let mut columns = vec![
		"system_address",
		"scanned_at",
		"signals_at",
		"genera_at",
		"arrival_ls",
		"mass_suns",
		"mass_earths",
		"radius_km",
		"gravity_g",
		"temperature_k",
		"pressure_atm",
		"absolute_magnitude",
		"age_my",
		"orbital_period_days",
		"semi_major_axis_au",
		"eccentricity",
		"inclination_deg",
		"periapsis_deg",
		"ascending_node_deg",
		"mean_anomaly_deg",
		"rotation_days",
		"axial_tilt_deg",
		"rock_pct",
		"metal_pct",
		"ice_pct",
	];
	columns.extend(GASES.iter().map(|gas| share("gas", gas)));
	columns.extend(MATERIALS.iter().map(|material| share("material", material)));
	columns.extend([
		"body_id",
		"parent_id",
		"kind",
		"class",
		"subclass",
		"luminosity",
		"terraforming",
		"volcanism",
		"atmosphere",
		"reserve",
		"scan_source",
		"main_star",
		"landable",
		"tidally_locked",
		"designation",
		"name",
	]);
	columns
});

static NO_SCAN: LazyLock<Scan> = LazyLock::new(|| Scan::new(chrono::DateTime::UNIX_EPOCH));

/// A group that a report states as a whole.
#[derive(Clone, Copy, Debug)]
#[repr(i16)]
pub(crate) enum Group {
	Factions = 1,
	Conflicts = 2,
	Power = 3,
	Signals = 4,
	Genera = 5,
	Market = 6,
}

/// Rows for every table, from any number of reports.
pub(crate) struct Batch {
	tables: [Rows; Table::ALL.len()],
}

impl Batch {
	pub(crate) fn new() -> Self {
		Self {
			tables: Table::ALL.map(|table| Rows::new(table.columns().len())),
		}
	}

	pub(crate) fn rows(&mut self, table: Table) -> &mut Rows {
		&mut self.tables[table as usize]
	}

	pub(crate) fn count(&self, table: Table) -> u64 {
		self.tables[table as usize].count
	}

	/// Adds a report in which `names` has resolved every new value.
	pub(crate) fn add(&mut self, report: &SystemReport, names: &Names) {
		let address = report.address.to_i64();
		self.system(report, names);
		self.factions(report, names);
		for signal in &report.signals {
			self.rows(Table::SystemSignal)
				.row()
				.put(address)
				.put(signal.seen_at)
				.put(signal.kind.known())
				.put(signal.count)
				.put(signal.name.as_deref());
		}
		for (&id, body) in &report.bodies {
			self.body(report, id, body);
		}
		for organism in &report.organisms {
			self.rows(Table::BodyOrganism)
				.row()
				.put(address)
				.put(organism.observed_at)
				.put(organism.observed_at)
				.put(organism.body_id)
				.put(code(organism.genus.as_ref()))
				.put(&*organism.species)
				.put(organism.variant.as_deref());
		}
		for sighting in &report.codex {
			self.rows(Table::CodexEntry)
				.row()
				.put(sighting.entry_id)
				.put(sighting.name.as_deref())
				.put(sighting.category.as_deref())
				.put(sighting.subcategory.as_deref());
			self.rows(Table::CodexSighting)
				.row()
				.put(address)
				.put(sighting.entry_id)
				.put(sighting.observed_at)
				.put(sighting.observed_at)
				.put(sighting.body_id)
				.put(code(sighting.region.as_ref()));
		}
		for station in &report.stations {
			self.station(report, station, names);
		}
		for carrier in &report.carriers {
			self.rows(Table::Sighting)
				.row()
				.put(address)
				.put(carrier.seen_at)
				.put(&*carrier.call_sign)
				.put(carrier.name.as_deref());
		}
		self.unmapped(report);
	}

	fn factions(&mut self, report: &SystemReport, names: &Names) {
		let address = report.address.to_i64();
		if let Some(factions) = &report.factions {
			self.group(Group::Factions, address, 0, 0, factions.observed_at);
			let mut seen = Vec::new();
			for faction in &factions.present {
				let Some(id) = names.faction(&faction.name) else {
					continue;
				};
				// Two entries with one name would be two rows with one key.
				if seen.contains(&id) {
					continue;
				}
				seen.push(id);
				self.rows(Table::SystemFaction)
					.row()
					.put(address)
					.put(id)
					.put(faction.influence)
					.put(code(faction.state.as_ref()))
					.put(code(faction.happiness.as_ref()))
					.put(some_codes(&faction.active_states))
					.put(some_codes(&faction.pending_states))
					.put(some_codes(&faction.recovering_states));
			}
			if let Some(conflicts) = &factions.conflicts {
				self.group(Group::Conflicts, address, 0, 0, factions.observed_at);
				let mut seen = Vec::new();
				for conflict in conflicts {
					let [first, second] = &conflict.sides;
					let sides = (
						names.faction(&first.faction),
						names.faction(&second.faction),
					);
					let (Some(first_id), Some(second_id)) = sides else {
						continue;
					};
					if seen.contains(&sides) {
						continue;
					}
					seen.push(sides);
					self.rows(Table::SystemConflict)
						.row()
						.put(address)
						.put(first_id)
						.put(second_id)
						.put(first.days_won)
						.put(second.days_won)
						.put(code(conflict.kind.as_ref()))
						.put(code(conflict.status.as_ref()))
						.put(first.stake.as_deref())
						.put(second.stake.as_deref());
				}
			}
		}
		if let Some(power) = &report.power {
			self.group(Group::Power, address, 0, 0, power.observed_at);
			let mut seen = Vec::new();
			for (power, progress) in &power.contenders {
				if !seen.contains(&power) {
					seen.push(power);
					self.rows(Table::SystemPower)
						.row()
						.put(address)
						.put(progress)
						.put(power.known());
				}
			}
		}
	}

	fn group(
		&mut self,
		group: Group,
		id: i64,
		body_id: i16,
		ring: i16,
		at: edd_galaxy_model::report::Time,
	) {
		self.rows(Table::Group)
			.row()
			.put(group as i16)
			.put(id)
			.put(body_id)
			.put(ring)
			.put(at);
	}

	fn system(&mut self, report: &SystemReport, names: &Names) {
		let place = (!report.place_is_hearsay)
			.then_some(report.position)
			.flatten();
		let name = (!report.place_is_hearsay)
			.then_some(report.name.as_ref())
			.flatten();
		let (region, name) = match name {
			Some((_, Naming::Region(id))) => (Some(id.0), None),
			Some((name, Naming::Own)) => (None, Some(&**name)),
			_ => (None, None),
		};
		let (society, factions, power) = (&report.society, &report.factions, &report.power);
		// An incomplete group fills blanks, and has no time of its own.
		let complete = society.as_ref().filter(|society| society.complete);
		let society = society.as_ref();
		let power = power.as_ref();
		self.rows(Table::System)
			.row()
			.put(report.address.to_i64())
			.put(report.seen_at())
			.put(complete.map(|society| society.observed_at))
			.put(factions.as_ref().map(|factions| factions.observed_at))
			.put(power.map(|power| power.observed_at))
			.put(society.and_then(|society| society.population))
			.put(place.map(|[x, _, _]| x))
			.put(place.map(|[_, y, _]| y))
			.put(place.map(|[_, _, z]| z))
			.put(
				factions
					.as_ref()
					.and_then(|factions| names.faction(factions.controlling.as_ref()?)),
			)
			.put(power.and_then(|power| power.progress))
			.put(power.and_then(|power| power.reinforcement))
			.put(power.and_then(|power| power.undermining))
			.put(region)
			.put(report.body_count)
			.put(report.non_body_count)
			.put(code(report.star_class.as_ref()))
			.put(complete.map(|_| report.source as i16))
			.put(society.and_then(|society| code(society.allegiance.as_ref())))
			.put(society.and_then(|society| code(society.government.as_ref())))
			.put(society.and_then(|society| code(society.economy.as_ref())))
			.put(society.and_then(|society| code(society.second_economy.as_ref())))
			.put(society.and_then(|society| code(society.security.as_ref())))
			.put(power.and_then(|power| code(power.controlling.as_ref())))
			.put(power.and_then(|power| code(power.state.as_ref())))
			.put(power.and_then(|power| some_codes(&power.present)))
			.put(name);
	}

	fn body(&mut self, report: &SystemReport, id: i16, body: &BodyReport) {
		let address = report.address.to_i64();
		let scan = body.scan.as_ref().unwrap_or(&NO_SCAN);
		let signals = body.signals.as_ref();
		let (designation, name) = match &body.name {
			Some(BodyName::Designation(rest)) => (Some(&**rest), None),
			Some(BodyName::Own(name)) => (None, Some(&**name)),
			None => (None, None),
		};
		let row = self.rows(Table::Body).row();
		row.put(address)
			.put(scan.complete.then_some(scan.observed_at))
			.put(signals.map(|signals| signals.observed_at))
			.put(signals.and_then(|signals| signals.genera.as_ref().map(|_| signals.observed_at)))
			.put(scan.arrival_ls)
			.put(scan.mass_suns)
			.put(scan.mass_earths)
			.put(scan.radius_km)
			.put(scan.gravity_g)
			.put(scan.temperature_k)
			.put(scan.pressure_atm)
			.put(scan.absolute_magnitude)
			.put(scan.age_my)
			.put(scan.orbit.period_days)
			.put(scan.orbit.semi_major_axis_au)
			.put(scan.orbit.eccentricity)
			.put(scan.orbit.inclination_deg)
			.put(scan.orbit.periapsis_deg)
			.put(scan.orbit.ascending_node_deg)
			.put(scan.orbit.mean_anomaly_deg)
			.put(scan.rotation_days)
			.put(scan.axial_tilt_deg)
			.put(scan.composition.map(|solid| solid.rock))
			.put(scan.composition.map(|solid| solid.metal))
			.put(scan.composition.map(|solid| solid.ice));
		for share in scan.gases.iter().chain(&scan.materials) {
			row.put(share);
		}
		row.put(id)
			.put(body.parent)
			.put(body.kind.map(|kind: BodyKind| kind as i16))
			.put(code(scan.class.as_ref()))
			.put(scan.subclass)
			.put(code(scan.luminosity.as_ref()))
			.put(code(scan.terraforming.as_ref()))
			.put(code(scan.volcanism.as_ref()))
			.put(code(scan.atmosphere.as_ref()))
			.put(code(scan.reserve.as_ref()))
			.put(scan.complete.then_some(report.source as i16))
			.put(scan.main_star)
			.put(scan.landable)
			.put(scan.tidally_locked)
			.put(designation)
			.put(name);
		if let Some(signals) = signals {
			self.signals(address, id, 0, signals);
		}
		for ring in body.rings.iter().flatten() {
			self.rows(Table::Ring)
				.row()
				.put(address)
				.put(ring.signals.as_ref().map(|signals| signals.observed_at))
				.put(ring.mass_mt)
				.put(ring.inner_radius_km)
				.put(ring.outer_radius_km)
				.put(id)
				.put(ring.ordinal)
				.put(code(ring.class.as_ref()))
				.put(ring.body_id)
				.put(ring.name.as_deref());
			if let Some(signals) = &ring.signals {
				self.signals(address, id, ring.ordinal, signals);
			}
		}
		if let Some(claims) = body.claims {
			self.rows(Table::BodyClaim)
				.row()
				.put(address)
				.put(claims.observed_at)
				.put(id)
				.put(claims.discovered)
				.put(claims.mapped)
				.put(claims.footfall);
		}
	}

	fn signals(&mut self, address: i64, body: i16, ring: i16, signals: &Signals) {
		self.group(Group::Signals, address, body, ring, signals.observed_at);
		if signals.genera.is_some() {
			self.group(Group::Genera, address, body, ring, signals.observed_at);
		}
		let counts = signals
			.counts
			.iter()
			.map(|(kind, count)| (kind, Some(*count)));
		let genera = signals.genera.iter().flatten().map(|genus| (genus, None));
		let mut seen = Vec::new();
		for (kind, count) in counts.chain(genera) {
			let kind = kind.known();
			if !seen.contains(&kind) {
				seen.push(kind);
				self.rows(Table::BodySignal)
					.row()
					.put(address)
					.put(body)
					.put(ring)
					.put(kind)
					.put(count);
			}
		}
	}

	fn station(&mut self, system: &SystemReport, station: &StationReport, names: &Names) {
		let place = system.position;
		let market = station.market.as_ref();
		self.rows(Table::Station)
			.row()
			.put(station.id)
			.put(place.map(|_| system.address.to_i64()))
			.put(station.observed_at)
			.put(station.is_complete().then_some(station.observed_at))
			.put(market.map(|market| market.observed_at))
			.put(station.modules.as_ref().map(|modules| modules.observed_at))
			.put(station.ships.as_ref().map(|ships| ships.observed_at))
			.put(market.map(|_| system.address.to_i64()))
			.put(place.map(|[x, _, _]| x))
			.put(place.map(|[_, y, _]| y))
			.put(place.map(|[_, _, z]| z))
			.put(station.arrival_ls)
			.put(station.latitude_deg)
			.put(station.longitude_deg)
			.put(
				station
					.faction
					.as_ref()
					.and_then(|faction| names.faction(faction)),
			)
			.put(station.body_id)
			.put(code(station.kind.as_ref()))
			.put(system.source as i16)
			.put(code(station.allegiance.as_ref()))
			.put(code(station.government.as_ref()))
			.put(code(station.economy.as_ref()))
			.put(code(station.state.as_ref()))
			.put(code(station.docking_access.as_ref()))
			.put(station.pads.map(|pads| pads.small))
			.put(station.pads.map(|pads| pads.medium))
			.put(station.pads.map(|pads| pads.large))
			.put(station.economies.as_ref().map(|economies| {
				economies
					.iter()
					.filter_map(|(economy, _)| economy.known())
					.collect::<Vec<_>>()
			}))
			.put(station.economies.as_ref().map(|economies| {
				economies
					.iter()
					.map(|&(_, share)| share)
					.collect::<Vec<_>>()
			}))
			.put(station.services.as_deref().map(codes))
			.put(market.and_then(|market| market.prohibited.as_deref().map(codes)))
			.put(
				station
					.modules
					.as_ref()
					.map(|modules| codes(&modules.items)),
			)
			.put(station.ships.as_ref().map(|ships| codes(&ships.items)))
			.put(station.name.as_deref())
			.put(station.given_name.as_deref());
		self.materials(station.id, true, station.material_sales.as_ref());
		self.materials(station.id, false, station.material_purchases.as_ref());
		let Some(market) = market else { return };
		self.group(Group::Market, station.id, 0, 0, market.observed_at);
		let mut items: Vec<_> = market.items.iter().collect();
		items.sort_by_key(|item| item.commodity.known());
		items.dedup_by_key(|item| item.commodity.known());
		for item in items {
			self.rows(Table::Market)
				.row()
				.put(station.id)
				.put(item.buy_price)
				.put(item.sell_price)
				.put(item.supply)
				.put(item.demand)
				.put(item.commodity.known());
		}
	}

	fn materials(&mut self, station: i64, is_sale: bool, offers: Option<&MaterialOffers>) {
		let Some(offers) = offers else { return };
		let mut items: Vec<_> = offers.items.iter().collect();
		items.sort_by_key(|item| item.material.known());
		items.dedup_by_key(|item| item.material.known());
		self.rows(Table::CarrierMaterial)
			.row()
			.put(station)
			.put(offers.observed_at)
			.put(is_sale)
			.put(
				items
					.iter()
					.filter_map(|item| item.material.known())
					.collect::<Vec<_>>(),
			)
			.put(items.iter().map(|item| item.price).collect::<Vec<_>>())
			.put(items.iter().map(|item| item.quantity).collect::<Vec<_>>());
	}

	fn unmapped(&mut self, report: &SystemReport) {
		let mut seen = Vec::new();
		for fact in &report.unmapped {
			let Unmapped {
				subject,
				path,
				value,
			} = fact;
			if seen.contains(&(subject, path)) {
				continue;
			}
			seen.push((subject, path));
			let mut about = format!("system {}", report.address);
			if !subject.is_empty() {
				about = format!("{about} {subject}");
			}
			self.rows(Table::UnmappedFact)
				.row()
				.put(report.source as i16)
				.put(report.observed_at)
				.put(&*about)
				.put(&**path)
				.put(Json(value));
		}
	}
}

fn code(code: Option<&Code>) -> Option<i16> {
	code?.known()
}

fn codes(codes: &[Code]) -> Vec<i16> {
	codes.iter().filter_map(Code::known).collect()
}

/// Lists that are empty for most rows take no space as `NULL`. These are only
/// ever read together with the time of their group, which tells the two apart.
fn some_codes(list: &[Code]) -> Option<Vec<i16>> {
	(!list.is_empty()).then(|| codes(list))
}

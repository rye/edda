//! Reads the systems of Spansh's galaxy dumps.
//!
//! A dump is one JSON array with a record for each system. The caller splits it and gives
//! [`read`] one record at a time. That is easy because each record is on a line of its
//! own.
//!
//! A record sums up what many players reported, so its parts can have different times:
//! see [`report`](crate::report#groups-of-facts-and-which-one-wins). The report counts as
//! one from somebody who was in the system: see
//! [`Witness::InSystem`](crate::report::Witness::InSystem).
use crate::{
	address::SystemAddress,
	names::naming,
	report::{
		BodyKind, BodyName, BodyReport, Composition, EARLIEST, FactionPresence, Factions, Market,
		MarketItem, Orbit, Pads, PowerReport, Ring, Scan, Signals, Society, Source, StationReport,
		Stock, SystemReport, Time, Unmapped, is_plausible_time, parse_time, ring_ordinal,
	},
	source::{Pairs, Text, source},
	units::{METERS_PER_SUN_RADIUS, SECONDS_PER_DAY, on_grid, real},
	vocabulary::{
		ALLEGIANCE, ATMOSPHERE, BODY_CLASS, BODY_SIGNAL, COMMODITY, Code, DOCKING_ACCESS, ECONOMY,
		FACTION_STATE, GAS, GOVERNMENT, LUMINOSITY, MATERIAL, MODULE, POWER, POWER_STATE, RESERVE,
		RING_CLASS, SECURITY, SHIP, STATION_SERVICE, STATION_STATE, STATION_TYPE, TERRAFORMING,
		VOLCANISM, Vocabulary,
	},
};
use anyhow::{Context, Result, ensure};

source! {
	struct System {
		"id64" => address: u64,
		"name" => name: Text<'a>,
		"coords" => position: Position<'a>,
		"date" => observed_at: Text<'a>,
		"allegiance" => allegiance: Text<'a>,
		"government" => government: Text<'a>,
		"primaryEconomy" => economy: Text<'a>,
		"secondaryEconomy" => second_economy: Text<'a>,
		"security" => security: Text<'a>,
		"population" => population: i64,
		"bodyCount" => body_count: i16,
		"controllingFaction" => controlling_faction: Faction<'a>,
		"factions" => factions: Vec<Faction<'a>>,
		"controllingPower" => controlling_power: Text<'a>,
		"powers" => powers: Vec<Text<'a>>,
		"powerState" => power_state: Text<'a>,
		"powerStateControlProgress" => power_progress: f64,
		"powerStateReinforcement" => reinforcement: i32,
		"powerStateUndermining" => undermining: i32,
		"powerConflictProgress" => contenders: Vec<Contender<'a>>,
		"timestamps" => times: Pairs<'a, Text<'a>>,
		"bodies" => bodies: Vec<Body<'a>>,
		"stations" => stations: Vec<Station<'a>>,
	}

	struct Position { "x" => x: f64, "y" => y: f64, "z" => z: f64, }

	struct Faction {
		"name" => name: Text<'a>,
		"allegiance" => allegiance: Text<'a>,
		"government" => government: Text<'a>,
		"influence" => influence: f64,
		"state" => state: Text<'a>,
		"activeStates" => active: Vec<FactionState<'a>>,
		"pendingStates" => pending: Vec<FactionState<'a>>,
		"recoveringStates" => recovering: Vec<FactionState<'a>>,
	}

	// The trend is always zero.
	struct FactionState { "state" => state: Text<'a>, }
	ignore "trend";

	struct Contender { "power" => power: Text<'a>, "progress" => progress: f64, }

	struct Body {
		"id64" => address: u64,
		"bodyId" => id: i16,
		"name" => name: Text<'a>,
		"type" => kind: Text<'a>,
		"subType" => class: Text<'a>,
		"spectralClass" => spectral_class: Text<'a>,
		"luminosity" => luminosity: Text<'a>,
		"mainStar" => main_star: bool,
		"age" => age: i32,
		"absoluteMagnitude" => absolute_magnitude: f64,
		"solarMasses" => mass_suns: f64,
		"solarRadius" => radius_suns: f64,
		"earthMasses" => mass_earths: f64,
		"radius" => radius_km: f64,
		"gravity" => gravity: f64,
		"surfaceTemperature" => temperature: f64,
		"surfacePressure" => pressure: f64,
		"distanceToArrival" => arrival: f64,
		"orbitalPeriod" => period: f64,
		"semiMajorAxis" => semi_major_axis: f64,
		"orbitalEccentricity" => eccentricity: f64,
		"orbitalInclination" => inclination: f64,
		"argOfPeriapsis" => periapsis: f64,
		"ascendingNode" => ascending_node: f64,
		"meanAnomaly" => mean_anomaly: f64,
		"rotationalPeriod" => rotation: f64,
		"rotationalPeriodTidallyLocked" => tidally_locked: bool,
		"axialTilt" => axial_tilt: f64,
		"isLandable" => landable: bool,
		"terraformingState" => terraforming: Text<'a>,
		"volcanismType" => volcanism: Text<'a>,
		"atmosphereType" => atmosphere: Text<'a>,
		"atmosphereComposition" => gases: Pairs<'a, f64>,
		"solidComposition" => composition: Solid<'a>,
		"materials" => materials: Pairs<'a, f64>,
		"reserveLevel" => reserve: Text<'a>,
		"parents" => parents: Vec<Pairs<'a, i16>>,
		"rings" => rings: Vec<RawRing<'a>>,
		"belts" => belts: Vec<RawRing<'a>>,
		"signals" => signals: RawSignals<'a>,
		"stations" => stations: Vec<Station<'a>>,
		"updateTime" => observed_at: Text<'a>,
		"timestamps" => times: Pairs<'a, Text<'a>>,
	}

	struct Solid { "Rock" => rock: f64, "Metal" => metal: f64, "Ice" => ice: f64, }

	struct RawRing {
		"id64" => address: u64,
		"name" => name: Text<'a>,
		"type" => class: Text<'a>,
		"mass" => mass: f64,
		"innerRadius" => inner_radius_m: f64,
		"outerRadius" => outer_radius_m: f64,
		"signals" => signals: RawSignals<'a>,
	}

	struct RawSignals {
		"signals" => counts: Pairs<'a, i16>,
		"genuses" => genera: Vec<Text<'a>>,
		"updateTime" => observed_at: Text<'a>,
	}

	// The state of the controlling faction is part of the system's factions.
	struct Station {
		"id" => id: i64,
		"name" => name: Text<'a>,
		"realName" => real_name: Text<'a>,
		"carrierName" => carrier_name: Text<'a>,
		"type" => kind: Text<'a>,
		"updateTime" => observed_at: Text<'a>,
		"latitude" => latitude: f64,
		"longitude" => longitude: f64,
		"distanceToArrival" => arrival: f64,
		"controllingFaction" => faction: Text<'a>,
		"allegiance" => allegiance: Text<'a>,
		"government" => government: Text<'a>,
		"primaryEconomy" => economy: Text<'a>,
		"economies" => economies: Pairs<'a, f64>,
		"services" => services: Vec<Text<'a>>,
		"landingPads" => pads: RawPads<'a>,
		"carrierDockingAccess" => docking_access: Text<'a>,
		"state" => state: Text<'a>,
		"market" => market: RawMarket<'a>,
		"outfitting" => outfitting: Outfitting<'a>,
		"shipyard" => shipyard: Shipyard<'a>,
	}
	ignore "controllingFactionState";

	struct RawPads { "small" => small: i16, "medium" => medium: i16, "large" => large: i16, }

	struct RawMarket {
		"updateTime" => observed_at: Text<'a>,
		"commodities" => items: Vec<RawCommodity<'a>>,
		"prohibitedCommodities" => prohibited: Vec<Text<'a>>,
	}

	// The catalog has the names, categories and IDs.
	struct RawCommodity {
		"symbol" => symbol: Text<'a>,
		"buyPrice" => buy_price: i32,
		"sellPrice" => sell_price: i32,
		"supply" => supply: i32,
		"demand" => demand: i32,
	}
	ignore "name", "category", "commodityId";

	struct Outfitting { "updateTime" => observed_at: Text<'a>, "modules" => items: Vec<RawModule<'a>>, }

	struct RawModule { "symbol" => symbol: Text<'a>, }
	ignore "name", "category", "class", "rating", "ship", "moduleId";

	struct Shipyard { "updateTime" => observed_at: Text<'a>, "ships" => items: Vec<RawShip<'a>>, }

	struct RawShip { "symbol" => symbol: Text<'a>, }
	ignore "name", "shipId";
}

/// Reads one system of a Spansh dump, given as the JSON object alone without a comma
/// after it.
///
/// The name and the position are `None` if the record lacks them. Fields without a place
/// in the model are in [`SystemReport::unmapped`]. What happens to a time that can't be
/// right is in [`report`](crate::report#groups-of-facts-and-which-one-wins).
///
/// # Errors
///
/// Returns an error if the record is not valid JSON or has a value of the wrong type. It
/// also does if something can't be identified or dated, for example:
///
/// - the system has no `id64` or no `date`
/// - a body has no `bodyId`, or its `id64` doesn't belong to it
/// - a station has no `id`, or a ring no name
/// - a time is not in the format of RFC 3339. A space instead of the `T` is allowed, but
///   there must be an offset with minutes, such as `Z` or `+00:00`.
pub fn read(record: &[u8]) -> Result<SystemReport> {
	let raw: System<'_> = serde_json::from_slice(record)?;
	let address = raw.address.context("the system has no address")?;
	let address = SystemAddress::new(address)
		.with_context(|| format!("{address} is not a system address"))?;
	system(address, raw).with_context(|| format!("system {address}"))
}

/// `None` if there is no time, or one that cannot be right.
fn time(text: Option<&Text<'_>>) -> Result<Option<Time>> {
	let time = text
		.map(|text| parse_time(text).with_context(|| format!("invalid time {:?}", &**text)))
		.transpose()?;
	Ok(time.filter(|&time| is_plausible_time(time)))
}

fn code(vocabulary: &Vocabulary, text: Option<&Text<'_>>) -> Option<Code> {
	vocabulary.read(text?)
}

fn codes(vocabulary: &Vocabulary, texts: &[Text<'_>]) -> Vec<Code> {
	let mut codes: Vec<_> = texts
		.iter()
		.filter_map(|text| vocabulary.read(text))
		.collect();
	codes.sort_unstable();
	codes.dedup();
	codes
}

/// The time that a record gives for some of its fields, or that of the record.
fn field_time(times: Option<&Pairs<'_, Text<'_>>>, fields: &[&str], record: Time) -> Result<Time> {
	let newest = times
		.iter()
		.flat_map(|times| &times.0)
		.filter(|(field, _)| fields.contains(&&**field))
		.map(|(_, at)| time(Some(at)))
		.collect::<Result<Vec<_>>>()?
		.into_iter()
		.flatten()
		.max();
	Ok(newest.unwrap_or(record))
}

/// Collects fields without a place in the model.
struct Leftovers<'r> {
	found: &'r mut Vec<Unmapped>,
	subject: Box<str>,
}

impl Leftovers<'_> {
	fn keep(&mut self, path: &str, fields: Vec<(Box<str>, serde_json::Value)>) {
		self.found
			.extend(fields.into_iter().map(|(field, value)| Unmapped {
				subject: self.subject.clone(),
				path: format!("{path}{field}").into(),
				value,
			}));
	}
}

fn system(address: SystemAddress, mut raw: System<'_>) -> Result<SystemReport> {
	ensure!(raw.observed_at.is_some(), "the system has no date");
	let observed_at = time(raw.observed_at.as_ref())?.unwrap_or(EARLIEST);
	let mut report = SystemReport::new(address, Source::Spansh, observed_at);
	let mut unmapped = Vec::new();
	let mut left = Leftovers {
		found: &mut unmapped,
		subject: "".into(),
	};
	left.keep("", std::mem::take(&mut raw.unmapped));
	if let Some(position) = raw.position.take() {
		left.keep("coords.", position.unmapped);
		if let (Some(x), Some(y), Some(z)) = (position.x, position.y, position.z) {
			report.position = Some([x, y, z].map(on_grid));
		}
	}
	let name = raw.name.take();
	let name = name.as_ref().map_or("", |name| &**name);
	if !name.is_empty() {
		report.name = Some((name.into(), naming(address, name)));
	}
	report.body_count = raw.body_count;
	report.society = society(&raw, observed_at);
	report.factions = factions(&mut raw, observed_at, &mut left)?;
	report.power = power(&mut raw, observed_at, &mut left)?;
	for raw in raw.bodies.take().unwrap_or_default() {
		body(&mut report, name, raw, &mut left)?;
	}
	for raw in raw.stations.take().unwrap_or_default() {
		report
			.stations
			.push(station(raw, None, observed_at, &mut left)?);
	}
	report.star_class = report
		.bodies
		.values()
		.filter_map(|body| body.scan.as_ref())
		.find(|scan| scan.main_star == Some(true))
		.and_then(|scan| scan.class.clone());
	report.unmapped = unmapped;
	Ok(report)
}

fn society(raw: &System<'_>, observed_at: Time) -> Option<Society> {
	let government = code(&GOVERNMENT, raw.government.as_ref());
	let economy = code(&ECONOMY, raw.economy.as_ref());
	let security = code(&SECURITY, raw.security.as_ref());
	let complete =
		government.is_some() && economy.is_some() && security.is_some() && raw.population.is_some();
	(government.is_some() || raw.population.is_some()).then(|| Society {
		observed_at,
		complete,
		population: raw.population,
		// Records with a government leave the allegiance out if there is none.
		allegiance: code(&ALLEGIANCE, raw.allegiance.as_ref())
			.or_else(|| government.is_some().then_some(Code::Known(0))),
		government,
		economy,
		second_economy: code(&ECONOMY, raw.second_economy.as_ref()),
		security,
	})
}

fn factions(
	raw: &mut System<'_>,
	observed_at: Time,
	left: &mut Leftovers<'_>,
) -> Result<Option<Factions>> {
	let controlling = raw.controlling_faction.take().and_then(|mut faction| {
		left.keep("controllingFaction.", std::mem::take(&mut faction.unmapped));
		faction.name.map(|name| (&*name).into())
	});
	let Some(present) = raw.factions.take() else {
		return Ok(None);
	};
	let mut states = |states: Option<Vec<FactionState<'_>>>| {
		states
			.into_iter()
			.flatten()
			.filter_map(|state| {
				left.keep("factions.states.", state.unmapped);
				code(&FACTION_STATE, state.state.as_ref())
			})
			.collect()
	};
	let mut list = Vec::with_capacity(present.len());
	let mut others = Vec::new();
	for faction in present {
		others.extend(faction.unmapped);
		let Some(name) = faction.name else { continue };
		list.push(FactionPresence {
			name: (&*name).into(),
			allegiance: code(&ALLEGIANCE, faction.allegiance.as_ref()),
			government: code(&GOVERNMENT, faction.government.as_ref()),
			influence: faction.influence.map(real),
			state: code(&FACTION_STATE, faction.state.as_ref()),
			happiness: None,
			active_states: states(faction.active),
			pending_states: states(faction.pending),
			recovering_states: states(faction.recovering),
		});
	}
	left.keep("factions.", others);
	Ok(Some(Factions {
		observed_at: field_time(raw.times.as_ref(), &["factions"], observed_at)?,
		controlling,
		present: list,
		conflicts: None,
	}))
}

fn power(
	raw: &mut System<'_>,
	observed_at: Time,
	left: &mut Leftovers<'_>,
) -> Result<Option<PowerReport>> {
	if raw.power_state.is_none() && raw.powers.is_none() && raw.controlling_power.is_none() {
		return Ok(None);
	}
	Ok(Some(PowerReport {
		observed_at: field_time(
			raw.times.as_ref(),
			&["powers", "powerState", "controllingPower"],
			observed_at,
		)?,
		controlling: code(&POWER, raw.controlling_power.as_ref()),
		state: code(&POWER_STATE, raw.power_state.as_ref()),
		present: codes(&POWER, raw.powers.as_deref().unwrap_or_default()),
		progress: raw.power_progress.map(real),
		reinforcement: raw.reinforcement,
		undermining: raw.undermining,
		contenders: raw
			.contenders
			.take()
			.into_iter()
			.flatten()
			.filter_map(|contender| {
				left.keep("powerConflictProgress.", contender.unmapped);
				Some((
					code(&POWER, contender.power.as_ref())?,
					real(contender.progress?),
				))
			})
			.collect(),
	}))
}

fn body(
	report: &mut SystemReport,
	system_name: &str,
	mut raw: Body<'_>,
	left: &mut Leftovers<'_>,
) -> Result<()> {
	let id = raw.id.context("a body has no ID")?;
	let context = || format!("body {id}");
	let expected = u16::try_from(id)
		.ok()
		.and_then(|id| report.address.body(id));
	ensure!(
		expected.is_some() && raw.address == expected,
		"body {id} has another address"
	);
	left.subject = context().into();
	left.keep("", std::mem::take(&mut raw.unmapped));
	let observed_at = time(raw.observed_at.as_ref())
		.with_context(context)?
		.unwrap_or(report.observed_at);
	let kind = match raw.kind.as_deref() {
		Some("Barycentre") => Some(BodyKind::Barycenter),
		Some("Star") => Some(BodyKind::Star),
		Some("Planet") => Some(BodyKind::Planet),
		Some(other) => {
			left.keep("", vec![("type".into(), other.into())]);
			None
		}
		None => None,
	};
	let mut chain = Vec::new();
	for (kind, parent) in raw
		.parents
		.take()
		.into_iter()
		.flatten()
		.flat_map(|pairs| pairs.0)
	{
		let kind = match &*kind {
			"Null" => BodyKind::Barycenter,
			"Star" => BodyKind::Star,
			"Planet" => BodyKind::Planet,
			// Only clusters of a belt orbit in a ring, and they are not bodies here.
			_ => continue,
		};
		if parent != id {
			chain.push((kind, parent));
		}
	}
	let parent = report.add_ancestors(&chain);
	for raw in raw.stations.take().unwrap_or_default() {
		let station = station(raw, Some(id), observed_at, left)?;
		report.stations.push(station);
		left.subject = context().into();
	}
	let name = raw.name.take();
	let body_name = name.as_ref().map_or("", |name| &**name);
	let mut rings = Vec::new();
	for raw in [raw.rings.take(), raw.belts.take()]
		.into_iter()
		.flatten()
		.flatten()
	{
		ring(&mut rings, body_name, raw, observed_at, left).with_context(context)?;
	}
	let signals = raw
		.signals
		.take()
		.map(|signals| read_signals(signals, "signals.", observed_at, left))
		.transpose()
		.with_context(context)?;
	let scan = scan(raw, kind, observed_at, left).with_context(context)?;
	let found = report.bodies.entry(id).or_default();
	*found = BodyReport {
		kind: kind.or(found.kind),
		// The names of barycenters are made up.
		name: (kind != Some(BodyKind::Barycenter) && !body_name.is_empty())
			.then(|| BodyName::new(system_name, body_name)),
		parent: parent.or(found.parent),
		scan: Some(scan),
		rings: (!rings.is_empty()).then_some(rings),
		signals,
		claims: None,
	};
	left.subject = "".into();
	Ok(())
}

fn scan(
	raw: Body<'_>,
	kind: Option<BodyKind>,
	observed_at: Time,
	left: &mut Leftovers<'_>,
) -> Result<Scan> {
	let mut scan = Scan::new(observed_at);
	let mean_anomaly = mean_anomaly(&raw, observed_at)?;
	// Spansh writes `null` both for no atmosphere and for one whose name it does
	// not know, and then it still lists the gases.
	let airless = raw.gases.is_none() && raw.nulls.contains(&"atmosphereType");
	scan.arrival_ls = raw.arrival.map(real);
	scan.class = code(&BODY_CLASS, raw.class.as_ref());
	scan.subclass = raw
		.spectral_class
		.as_ref()
		.and_then(|class| class.chars().next_back()?.to_digit(10))
		.and_then(|digit| i16::try_from(digit).ok());
	scan.luminosity = code(&LUMINOSITY, raw.luminosity.as_ref());
	scan.main_star = raw.main_star;
	scan.age_my = raw.age;
	scan.absolute_magnitude = raw.absolute_magnitude.map(real);
	scan.mass_suns = raw.mass_suns.map(real);
	scan.mass_earths = raw.mass_earths.map(real);
	scan.radius_km = raw
		.radius_km
		.or_else(|| Some(raw.radius_suns? * METERS_PER_SUN_RADIUS / 1_000.0))
		.map(real);
	scan.gravity_g = raw.gravity.map(real);
	scan.temperature_k = raw.temperature.map(real);
	scan.pressure_atm = raw.pressure.map(real);
	scan.orbit = Orbit {
		period_days: raw.period.map(real),
		semi_major_axis_au: raw.semi_major_axis.map(real),
		eccentricity: raw.eccentricity.map(real),
		inclination_deg: raw.inclination.map(real),
		periapsis_deg: raw.periapsis.map(real),
		ascending_node_deg: raw.ascending_node.map(real),
		mean_anomaly_deg: mean_anomaly.map(real),
	};
	scan.rotation_days = raw.rotation.map(real);
	scan.axial_tilt_deg = raw.axial_tilt.map(|tilt| real(tilt.to_degrees()));
	// The game does not tell this of stars, and Spansh then writes `false`.
	scan.tidally_locked = raw
		.tidally_locked
		.filter(|&locked| locked || kind != Some(BodyKind::Star));
	scan.landable = raw.landable;
	scan.terraforming = code(&TERRAFORMING, raw.terraforming.as_ref());
	scan.volcanism = code(&VOLCANISM, raw.volcanism.as_ref());
	scan.atmosphere =
		code(&ATMOSPHERE, raw.atmosphere.as_ref()).or(airless.then_some(Code::Known(0)));
	scan.reserve = code(&RESERVE, raw.reserve.as_ref());
	if let Some(solid) = raw.composition {
		left.keep("solidComposition.", solid.unmapped);
		if let (Some(rock), Some(metal), Some(ice)) = (solid.rock, solid.metal, solid.ice) {
			scan.composition = Some(Composition {
				rock: real(rock),
				metal: real(metal),
				ice: real(ice),
			});
		}
	}
	shares(
		&mut scan.gases,
		&GAS,
		raw.gases,
		"atmosphereComposition.",
		left,
	);
	shares(
		&mut scan.materials,
		&MATERIAL,
		raw.materials,
		"materials.",
		left,
	);
	scan.complete = scan.defines(kind);
	// A complete scan reports volcanism wherever there is any.
	if scan.complete && kind == Some(BodyKind::Planet) {
		scan.volcanism.get_or_insert(Code::Known(0));
	}
	Ok(scan)
}

/// The mean anomaly at the time of the scan. Spansh can know it from an earlier
/// time than the other facts, and the body has moved on since then.
fn mean_anomaly(raw: &Body<'_>, observed_at: Time) -> Result<Option<f64>> {
	let Some(then) = raw.mean_anomaly else {
		return Ok(None);
	};
	let known_at = field_time(raw.times.as_ref(), &["meanAnomaly"], observed_at)?;
	if known_at == observed_at {
		return Ok(Some(then));
	}
	// Without a period nobody can say where the body went.
	Ok(raw.period.filter(|&period| period != 0.0).map(|period| {
		let days = (observed_at - known_at).as_seconds_f64() / SECONDS_PER_DAY;
		(then + 360.0 * (days / period).fract()).rem_euclid(360.0)
	}))
}

/// Sorts percentages by name into their columns.
fn shares<const N: usize>(
	shares: &mut [Option<f32>; N],
	columns: &Vocabulary,
	raw: Option<Pairs<'_, f64>>,
	path: &str,
	left: &mut Leftovers<'_>,
) {
	for (name, percent) in raw.into_iter().flat_map(|pairs| pairs.0) {
		let column = columns.code(&name).and_then(|at| usize::try_from(at).ok());
		match column {
			Some(column) => shares[column] = Some(real(percent)),
			None => left.keep(path, vec![((&*name).into(), percent.into())]),
		}
	}
}

fn ring(
	rings: &mut Vec<Ring>,
	body_name: &str,
	raw: RawRing<'_>,
	observed_at: Time,
	left: &mut Leftovers<'_>,
) -> Result<()> {
	left.keep("rings.", raw.unmapped);
	let name = raw.name.context("a ring has no name")?;
	let signals = raw
		.signals
		.map(|signals| read_signals(signals, "rings.signals.", observed_at, left))
		.transpose()?;
	let (ordinal, regular) = ring_ordinal(body_name, &name).unwrap_or((1, false));
	let taken = |ordinal| rings.iter().any(|ring: &Ring| ring.ordinal == ordinal);
	let free = (ordinal..i16::MAX)
		.find(|&ordinal| !taken(ordinal))
		.unwrap_or(ordinal);
	rings.push(Ring {
		ordinal: free,
		name: (!regular || free != ordinal).then(|| (&*name).into()),
		class: code(&RING_CLASS, raw.class.as_ref()),
		mass_mt: raw.mass.map(real),
		inner_radius_km: raw.inner_radius_m.map(|radius| real(radius / 1_000.0)),
		outer_radius_km: raw.outer_radius_m.map(|radius| real(radius / 1_000.0)),
		body_id: raw
			.address
			.and_then(|address| i16::try_from(SystemAddress::split_body(address).1).ok()),
		signals,
	});
	Ok(())
}

fn read_signals(
	raw: RawSignals<'_>,
	path: &str,
	observed_at: Time,
	left: &mut Leftovers<'_>,
) -> Result<Signals> {
	left.keep(path, raw.unmapped);
	Ok(Signals {
		observed_at: time(raw.observed_at.as_ref())?.unwrap_or(observed_at),
		counts: raw
			.counts
			.into_iter()
			.flat_map(|pairs| pairs.0)
			.filter_map(|(kind, count)| Some((BODY_SIGNAL.read(&kind)?, count)))
			.collect(),
		genera: raw.genera.map(|genera| codes(&BODY_SIGNAL, &genera)),
	})
}

fn station(
	raw: Station<'_>,
	body_id: Option<i16>,
	observed_at: Time,
	left: &mut Leftovers<'_>,
) -> Result<StationReport> {
	let id = raw.id.context("a station has no ID")?;
	let context = || format!("station {id}");
	left.subject = context().into();
	left.keep("", raw.unmapped);
	let observed_at = time(raw.observed_at.as_ref())
		.with_context(context)?
		.unwrap_or(observed_at);
	let mut station = StationReport::new(id, observed_at);
	station.name = raw.name.as_ref().map(|name| (&**name).into());
	station.given_name = raw
		.carrier_name
		.or(raw.real_name)
		.map(|name| (&*name).into());
	station.kind = code(&STATION_TYPE, raw.kind.as_ref());
	station.body_id = body_id;
	station.latitude_deg = raw.latitude.map(real);
	station.longitude_deg = raw.longitude.map(real);
	station.arrival_ls = raw.arrival.map(real);
	station.faction = raw.faction.map(|name| (&*name).into());
	station.allegiance = code(&ALLEGIANCE, raw.allegiance.as_ref());
	station.government = code(&GOVERNMENT, raw.government.as_ref());
	station.economy = code(&ECONOMY, raw.economy.as_ref());
	station.economies = raw.economies.map(|economies| {
		economies
			.0
			.into_iter()
			.filter_map(|(name, percent)| Some((ECONOMY.read(&name)?, real(percent / 100.0))))
			.collect()
	});
	station.services = raw
		.services
		.map(|services| codes(&STATION_SERVICE, &services));
	if let Some(pads) = raw.pads {
		left.keep("landingPads.", pads.unmapped);
		station.pads = Some(Pads {
			small: pads.small.unwrap_or_default(),
			medium: pads.medium.unwrap_or_default(),
			large: pads.large.unwrap_or_default(),
		});
	}
	station.docking_access = code(&DOCKING_ACCESS, raw.docking_access.as_ref());
	station.state = code(&STATION_STATE, raw.state.as_ref());
	station.market = raw
		.market
		.map(|market| read_market(market, observed_at, left))
		.transpose()
		.with_context(context)?;
	station.modules = raw
		.outfitting
		.map(|stock| {
			left.keep("outfitting.", stock.unmapped);
			let items = stock.items.unwrap_or_default();
			let symbols = items.into_iter().filter_map(|item| {
				left.keep("outfitting.modules.", item.unmapped);
				item.symbol
			});
			read_stock(&MODULE, stock.observed_at.as_ref(), observed_at, symbols)
		})
		.transpose()
		.with_context(context)?;
	station.ships = raw
		.shipyard
		.map(|stock| {
			left.keep("shipyard.", stock.unmapped);
			let items = stock.items.unwrap_or_default();
			let symbols = items.into_iter().filter_map(|item| {
				left.keep("shipyard.ships.", item.unmapped);
				item.symbol
			});
			read_stock(&SHIP, stock.observed_at.as_ref(), observed_at, symbols)
		})
		.transpose()
		.with_context(context)?;
	left.subject = "".into();
	Ok(station)
}

fn read_stock<'a>(
	vocabulary: &Vocabulary,
	at: Option<&Text<'_>>,
	observed_at: Time,
	symbols: impl Iterator<Item = Text<'a>>,
) -> Result<Stock> {
	Ok(Stock {
		observed_at: time(at)?.unwrap_or(observed_at),
		items: codes(vocabulary, &symbols.collect::<Vec<_>>()),
	})
}

fn read_market(raw: RawMarket<'_>, observed_at: Time, left: &mut Leftovers<'_>) -> Result<Market> {
	left.keep("market.", raw.unmapped);
	Ok(Market {
		observed_at: time(raw.observed_at.as_ref())?.unwrap_or(observed_at),
		items: raw
			.items
			.into_iter()
			.flatten()
			.filter_map(|item| {
				left.keep("market.commodities.", item.unmapped);
				Some(MarketItem {
					commodity: COMMODITY.read(item.symbol.as_ref()?)?,
					buy_price: item.buy_price.unwrap_or_default(),
					sell_price: item.sell_price.unwrap_or_default(),
					supply: item.supply.unwrap_or_default(),
					demand: item.demand.unwrap_or_default(),
				})
			})
			.collect(),
		prohibited: raw.prohibited.map(|names| codes(&COMMODITY, &names)),
	})
}

#[cfg(test)]
mod tests;

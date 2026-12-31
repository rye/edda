//! Visiting every coded value of a report.
use super::{Signals, StationReport, SystemReport};
use crate::vocabulary::{
	ALLEGIANCE, ATMOSPHERE, BODY_CLASS, BODY_SIGNAL, CODEX_REGION, COMMODITY, CONFLICT_STATUS,
	CONFLICT_TYPE, Code, DOCKING_ACCESS, ECONOMY, FACTION_STATE, GOVERNMENT, HAPPINESS, LUMINOSITY,
	MODULE, ONFOOT_MATERIAL, POWER, POWER_STATE, RESERVE, RING_CLASS, SECURITY, SHIP,
	STATION_SERVICE, STATION_STATE, STATION_TYPE, SYSTEM_SIGNAL, TERRAFORMING, VOLCANISM,
	Vocabulary,
};

/// A function that gets each code with its vocabulary, and can change the code.
///
/// It is implemented for every closure with these parameters, so there is no need to
/// implement it.
pub trait Visit: FnMut(&'static Vocabulary, &mut Code) {}
impl<F: FnMut(&'static Vocabulary, &mut Code)> Visit for F {}

fn each<'a>(
	visit: &mut impl Visit,
	vocabulary: &'static Vocabulary,
	codes: impl IntoIterator<Item = &'a mut Code>,
) {
	for code in codes {
		visit(vocabulary, code);
	}
}

impl SystemReport {
	/// Calls a function for each coded value in the report, with the vocabulary of the
	/// value.
	///
	/// A store uses it to replace each [`Code::New`] by a [`Code::Known`] with a code of
	/// its own. The same value can come more than once. What is in
	/// [`unmapped`](Self::unmapped) has no codes.
	///
	/// ```
	/// use edd_galaxy_model::{
	///     address::SystemAddress,
	///     report::{Source, StationReport, SystemReport, Time},
	///     vocabulary::{Code, FIRST_NEW_CODE, STATION_TYPE, Vocabulary},
	/// };
	/// use std::collections::HashMap;
	///
	/// let address = SystemAddress::new(2_557_351_138_058).expect("fits an address");
	/// let mut station = StationReport::new(1, Time::UNIX_EPOCH);
	/// station.kind = STATION_TYPE.read("Moon Base");
	/// let mut report = SystemReport::new(address, Source::Spansh, Time::UNIX_EPOCH);
	/// report.stations.push(station);
	///
	/// // A store keeps these in the database.
	/// let mut added = HashMap::<(&str, Box<str>), i16>::new();
	/// report.visit_codes(&mut |vocabulary: &'static Vocabulary, code: &mut Code| {
	///     if let Code::New(spelling) = code {
	///         let next = FIRST_NEW_CODE + i16::try_from(added.len()).expect("few new values");
	///         let assigned = *added.entry((vocabulary.name, spelling.clone())).or_insert(next);
	///         *code = Code::Known(assigned);
	///     }
	/// });
	/// assert_eq!(report.stations[0].kind, Some(Code::Known(FIRST_NEW_CODE)));
	/// ```
	pub fn visit_codes(&mut self, visit: &mut impl Visit) {
		each(visit, &BODY_CLASS, &mut self.star_class);
		if let Some(society) = &mut self.society {
			each(visit, &ALLEGIANCE, &mut society.allegiance);
			each(visit, &GOVERNMENT, &mut society.government);
			each(visit, &ECONOMY, &mut society.economy);
			each(visit, &ECONOMY, &mut society.second_economy);
			each(visit, &SECURITY, &mut society.security);
		}
		if let Some(factions) = &mut self.factions {
			for faction in &mut factions.present {
				each(visit, &ALLEGIANCE, &mut faction.allegiance);
				each(visit, &GOVERNMENT, &mut faction.government);
				each(visit, &HAPPINESS, &mut faction.happiness);
				each(visit, &FACTION_STATE, &mut faction.state);
				each(visit, &FACTION_STATE, &mut faction.active_states);
				each(visit, &FACTION_STATE, &mut faction.pending_states);
				each(visit, &FACTION_STATE, &mut faction.recovering_states);
			}
			for conflict in factions.conflicts.iter_mut().flatten() {
				each(visit, &CONFLICT_TYPE, &mut conflict.kind);
				each(visit, &CONFLICT_STATUS, &mut conflict.status);
			}
		}
		if let Some(power) = &mut self.power {
			each(visit, &POWER, &mut power.controlling);
			each(visit, &POWER_STATE, &mut power.state);
			each(visit, &POWER, &mut power.present);
			each(
				visit,
				&POWER,
				power.contenders.iter_mut().map(|(power, _)| power),
			);
		}
		for body in self.bodies.values_mut() {
			if let Some(scan) = &mut body.scan {
				each(visit, &BODY_CLASS, &mut scan.class);
				each(visit, &LUMINOSITY, &mut scan.luminosity);
				each(visit, &TERRAFORMING, &mut scan.terraforming);
				each(visit, &VOLCANISM, &mut scan.volcanism);
				each(visit, &ATMOSPHERE, &mut scan.atmosphere);
				each(visit, &RESERVE, &mut scan.reserve);
			}
			signal_codes(&mut body.signals, visit);
			for ring in body.rings.iter_mut().flatten() {
				each(visit, &RING_CLASS, &mut ring.class);
				signal_codes(&mut ring.signals, visit);
			}
		}
		for ring in &mut self.ring_signals {
			visit_signals(&mut ring.signals, visit);
		}
		for organism in &mut self.organisms {
			each(visit, &BODY_SIGNAL, &mut organism.genus);
		}
		for sighting in &mut self.codex {
			each(visit, &CODEX_REGION, &mut sighting.region);
		}
		for signal in &mut self.signals {
			visit(&SYSTEM_SIGNAL, &mut signal.kind);
		}
		for station in &mut self.stations {
			station.visit_codes(visit);
		}
	}
}

fn signal_codes(signals: &mut Option<Signals>, visit: &mut impl Visit) {
	if let Some(signals) = signals {
		visit_signals(signals, visit);
	}
}

fn visit_signals(signals: &mut Signals, visit: &mut impl Visit) {
	each(
		visit,
		&BODY_SIGNAL,
		signals.counts.iter_mut().map(|(kind, _)| kind),
	);
	each(visit, &BODY_SIGNAL, signals.genera.iter_mut().flatten());
}

impl StationReport {
	fn visit_codes(&mut self, visit: &mut impl Visit) {
		each(visit, &STATION_TYPE, &mut self.kind);
		each(visit, &ALLEGIANCE, &mut self.allegiance);
		each(visit, &GOVERNMENT, &mut self.government);
		each(visit, &ECONOMY, &mut self.economy);
		each(
			visit,
			&ECONOMY,
			self.economies
				.iter_mut()
				.flatten()
				.map(|(economy, _)| economy),
		);
		each(visit, &STATION_SERVICE, self.services.iter_mut().flatten());
		each(visit, &DOCKING_ACCESS, &mut self.docking_access);
		each(visit, &STATION_STATE, &mut self.state);
		if let Some(market) = &mut self.market {
			each(
				visit,
				&COMMODITY,
				market.items.iter_mut().map(|item| &mut item.commodity),
			);
			each(visit, &COMMODITY, market.prohibited.iter_mut().flatten());
		}
		for offers in [&mut self.material_sales, &mut self.material_purchases]
			.into_iter()
			.flatten()
		{
			each(
				visit,
				&ONFOOT_MATERIAL,
				offers.items.iter_mut().map(|offer| &mut offer.material),
			);
		}
		for (vocabulary, stock) in [(&MODULE, &mut self.modules), (&SHIP, &mut self.ships)] {
			if let Some(stock) = stock {
				each(visit, vocabulary, &mut stock.items);
			}
		}
	}
}

use crate::analyzed_organics::AnalyzedOrganics;
use crate::body_scans::BodyScans;
use crate::commander_profile::Profile;
use crate::community_goals::CommunityGoals;
use crate::construction::Construction;
use crate::crime_debts::CrimeDebts;
use crate::engineers::Engineers;
use crate::faction_reputation::FactionReputation;
use crate::missions::Missions;
use crate::owned_ships::OwnedShips;
use crate::powerplay::Powerplay;
use crate::ranks::Ranks;
use crate::route_journal::RouteJournal;
use crate::technology_brokers::TechnologyBrokers;
use crate::trades::Trades;
use crate::unsold_data::UnsoldData;
use crate::vouchers::Vouchers;
use crate::{Disposition, Progress, Situation, StoredRecord};
use serde_json::Value;

/// Everything that journal events say of one commander.
///
/// Events are the only thing that changes it. It doesn't know which journal
/// they come from or how far that was read; a [`Journal`](crate::Journal) does.
#[derive(Clone, Debug, Default)]
pub struct Commander {
	situation: Situation,
	profile: Profile,
	construction: Construction,
	routes: RouteJournal,
	unsold_data: UnsoldData,
	ships: OwnedShips,
	missions: Missions,
	vouchers: Vouchers,
	crime_debts: CrimeDebts,
	trades: Trades,
	ranks: Ranks,
	faction_reputation: FactionReputation,
	engineers: Engineers,
	community_goals: CommunityGoals,
	powerplay: Powerplay,
	technology_brokers: TechnologyBrokers,
	analyzed_organics: AnalyzedOrganics,
	body_scans: BodyScans,
}

impl Commander {
	/// Updates every part from the event in a record. `None` means the record is
	/// not JSON, so it may have been any event.
	pub(crate) fn read(
		&mut self,
		event: Option<&Value>,
		stored: &StoredRecord,
		progress: &mut Progress,
	) -> Disposition {
		let sequence = stored.record.sequence;
		if let Some(event) = event {
			self.profile.apply(event, sequence);
			self.construction.apply(event, stored);
			self.routes.apply(event, sequence);
			self.unsold_data.apply(event, sequence);
			self.ships.apply(event, sequence);
			self.missions.apply(event, sequence);
			self.vouchers.apply(event, sequence);
			self.crime_debts.apply(event, sequence);
			self.trades.apply(event, sequence);
			self.ranks.apply(event, sequence);
			self.faction_reputation.apply(event, sequence);
			self.engineers.apply(event, sequence);
			self.community_goals.apply(event, sequence);
			self.powerplay.apply(event, sequence);
			self.technology_brokers.apply(event, sequence);
			self.analyzed_organics.apply(event, sequence);
			self.body_scans.apply(event, sequence);
		} else {
			self.profile.unreadable_line(sequence);
			self.unsold_data.unreadable_line();
			self.ships.unreadable_line(sequence);
			self.missions.unreadable_line(sequence);
			self.vouchers.unreadable_line();
			self.crime_debts.unreadable_line();
			self.trades.unreadable_line();
			self.ranks.unreadable_line(sequence);
			self.faction_reputation.unreadable_line();
			self.engineers.unreadable_line(sequence);
			self.community_goals.unreadable_line(sequence);
			self.powerplay.unreadable_line(sequence);
			self.technology_brokers.unreadable_line(sequence);
			self.analyzed_organics.unreadable_line(sequence);
			self.body_scans.unreadable_line(sequence);
		}
		self.situation.read(event, stored, progress)
	}

	/// Where they are, what is around them, and the materials they hold.
	#[must_use]
	pub fn situation(&self) -> &Situation {
		&self.situation
	}

	/// Their name, and their credits and lifetime totals at a game start.
	#[must_use]
	pub fn profile(&self) -> &Profile {
		&self.profile
	}

	/// Construction depots they docked at.
	#[must_use]
	pub fn construction(&self) -> &Construction {
		&self.construction
	}

	/// Routes they plotted and cleared.
	#[must_use]
	pub fn routes(&self) -> &RouteJournal {
		&self.routes
	}

	/// Exploration and exobiology data they hold but did not sell.
	#[must_use]
	pub fn unsold_data(&self) -> &UnsoldData {
		&self.unsold_data
	}

	/// Their ships and stored modules.
	#[must_use]
	pub fn ships(&self) -> &OwnedShips {
		&self.ships
	}

	#[must_use]
	pub fn missions(&self) -> &Missions {
		&self.missions
	}

	/// Bounty vouchers and combat bonds they hold or lost.
	#[must_use]
	pub fn vouchers(&self) -> &Vouchers {
		&self.vouchers
	}

	/// Fines and bounties they owe, never the vouchers they earned.
	#[must_use]
	pub fn crime_debts(&self) -> &CrimeDebts {
		&self.crime_debts
	}

	/// What they traded, and what the cargo aboard cost.
	#[must_use]
	pub fn trades(&self) -> &Trades {
		&self.trades
	}

	/// Their ranks and their reputation with each superpower.
	#[must_use]
	pub fn ranks(&self) -> &Ranks {
		&self.ranks
	}

	/// Their reputation with each minor faction that a system listed.
	#[must_use]
	pub fn faction_reputation(&self) -> &FactionReputation {
		&self.faction_reputation
	}

	#[must_use]
	pub fn engineers(&self) -> &Engineers {
		&self.engineers
	}

	#[must_use]
	pub fn community_goals(&self) -> &CommunityGoals {
		&self.community_goals
	}

	#[must_use]
	pub fn powerplay(&self) -> &Powerplay {
		&self.powerplay
	}

	/// Technology brokers where they unlocked something.
	#[must_use]
	pub fn technology_brokers(&self) -> &TechnologyBrokers {
		&self.technology_brokers
	}

	/// Genera they analyzed, by body.
	#[must_use]
	pub fn analyzed_organics(&self) -> &AnalyzedOrganics {
		&self.analyzed_organics
	}

	/// Bodies they scanned, and the survey of the current system.
	#[must_use]
	pub fn body_scans(&self) -> &BodyScans {
		&self.body_scans
	}
}

#[cfg(test)]
mod tests {
	use super::Commander;

	/// Fails to compile when a part is added. Read events into it, give it an
	/// `event_support::Reader` and add it to the tests there, so that the
	/// published event table names it. Then list it here.
	#[test]
	#[expect(
		clippy::unneeded_field_pattern,
		reason = "naming every field is what makes a new part fail to compile"
	)]
	fn every_part_is_a_registered_reader() {
		let Commander {
			situation: _,
			profile: _,
			construction: _,
			routes: _,
			unsold_data: _,
			ships: _,
			missions: _,
			vouchers: _,
			crime_debts: _,
			trades: _,
			ranks: _,
			faction_reputation: _,
			engineers: _,
			community_goals: _,
			powerplay: _,
			technology_brokers: _,
			analyzed_organics: _,
			body_scans: _,
		} = Commander::default();
	}
}

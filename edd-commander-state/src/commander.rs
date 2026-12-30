use crate::{
	Disposition, Progress, Situation, analyzed_organics::AnalyzedOrganics, body_scans::BodyScans,
	commander_profile::Profile, community_goals::CommunityGoals, construction::Construction,
	crime_debts::CrimeDebts, engineers::Engineers, faction_reputation::FactionReputation,
	missions::Missions, owned_ships::OwnedShips, powerplay::Powerplay, ranks::Ranks,
	route_journal::RouteJournal, technology_brokers::TechnologyBrokers, trades::Trades,
	unsold_data::UnsoldData, vouchers::Vouchers,
};
use edd_journal_archive::StoredRecord;
use serde_json::Value;

/// All that a journal says about its commander, in parts.
///
/// Only [`Journal::read`](crate::Journal::read) changes it. The [`Default`] is a
/// commander of whom nothing is known. It does not know how far the journal was read; the
/// [`Journal`](crate::Journal) does.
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

	/// Their name, and the credits and lifetime totals that the game stated when it
	/// started.
	#[must_use]
	pub fn profile(&self) -> &Profile {
		&self.profile
	}

	/// The construction sites whose needs they have seen.
	#[must_use]
	pub fn construction(&self) -> &Construction {
		&self.construction
	}

	/// When they plotted a route or cleared it.
	#[must_use]
	pub fn routes(&self) -> &RouteJournal {
		&self.routes
	}

	/// Exploration and exobiology data that they hold and have not sold, and what earlier
	/// sales and deaths did to it.
	#[must_use]
	pub fn unsold_data(&self) -> &UnsoldData {
		&self.unsold_data
	}

	/// Their ships and stored modules.
	#[must_use]
	pub fn ships(&self) -> &OwnedShips {
		&self.ships
	}

	/// Their open missions, and those that ended recently.
	#[must_use]
	pub fn missions(&self) -> &Missions {
		&self.missions
	}

	/// Bounty vouchers and combat bonds that they earned and have not redeemed, and those
	/// that they may have lost.
	#[must_use]
	pub fn vouchers(&self) -> &Vouchers {
		&self.vouchers
	}

	/// Fines and bounties that they owe. What they earned is in
	/// [`vouchers`](Self::vouchers).
	#[must_use]
	pub fn crime_debts(&self) -> &CrimeDebts {
		&self.crime_debts
	}

	/// What they bought and sold on markets, and what the cargo aboard cost.
	#[must_use]
	pub fn trades(&self) -> &Trades {
		&self.trades
	}

	/// Their ranks, and their reputation with each superpower.
	#[must_use]
	pub fn ranks(&self) -> &Ranks {
		&self.ranks
	}

	/// Their reputation with minor factions, as of the last visit to a system with them.
	#[must_use]
	pub fn faction_reputation(&self) -> &FactionReputation {
		&self.faction_reputation
	}

	/// How far they are with each engineer.
	#[must_use]
	pub fn engineers(&self) -> &Engineers {
		&self.engineers
	}

	/// The community goals that they joined, and the rewards.
	#[must_use]
	pub fn community_goals(&self) -> &CommunityGoals {
		&self.community_goals
	}

	/// The power they are pledged to, with rank and merits.
	#[must_use]
	pub fn powerplay(&self) -> &Powerplay {
		&self.powerplay
	}

	/// Stations with a technology broker, known because they unlocked something there.
	#[must_use]
	pub fn technology_brokers(&self) -> &TechnologyBrokers {
		&self.technology_brokers
	}

	/// The genera of which they completed a sample, by body, sold or not.
	#[must_use]
	pub fn analyzed_organics(&self) -> &AnalyzedOrganics {
		&self.analyzed_organics
	}

	/// The bodies they scanned, how much of the current system they surveyed, and what
	/// they did on a trip.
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

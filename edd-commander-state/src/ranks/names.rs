//! Journal rank numbers, indexed from zero in each table.
//! <https://elite-journal.readthedocs.io/en/latest/Appendix.html#ranks>
//! The journal fields Explore and Soldier use the Exploration and Military
//! tables. Trade 1 uses the game's spelling of Penniless.

const COMBAT: [&str; 9] = [
	"Harmless",
	"Mostly Harmless",
	"Novice",
	"Competent",
	"Expert",
	"Master",
	"Dangerous",
	"Deadly",
	"Elite",
];
const TRADE: [&str; 9] = [
	"Penniless",
	"Mostly Penniless",
	"Peddler",
	"Dealer",
	"Merchant",
	"Broker",
	"Entrepreneur",
	"Tycoon",
	"Elite",
];
const EXPLORE: [&str; 9] = [
	"Aimless",
	"Mostly Aimless",
	"Scout",
	"Surveyor",
	"Explorer",
	"Pathfinder",
	"Ranger",
	"Pioneer",
	"Elite",
];
const FEDERATION: [&str; 15] = [
	"None",
	"Recruit",
	"Cadet",
	"Midshipman",
	"Petty Officer",
	"Chief Petty Officer",
	"Warrant Officer",
	"Ensign",
	"Lieutenant",
	"Lt. Commander",
	"Post Commander",
	"Post Captain",
	"Rear Admiral",
	"Vice Admiral",
	"Admiral",
];
const EMPIRE: [&str; 15] = [
	"None", "Outsider", "Serf", "Master", "Squire", "Knight", "Lord", "Baron", "Viscount", "Count",
	"Earl", "Marquis", "Duke", "Prince", "King",
];
const CQC: [&str; 9] = [
	"Helpless",
	"Mostly Helpless",
	"Amateur",
	"Semi Professional",
	"Professional",
	"Champion",
	"Hero",
	"Legend",
	"Elite",
];
const SOLDIER: [&str; 9] = [
	"Defenceless",
	"Mostly Defenceless",
	"Rookie",
	"Soldier",
	"Gunslinger",
	"Warrior",
	"Gladiator",
	"Deadeye",
	"Elite",
];
const EXOBIOLOGIST: [&str; 9] = [
	"Directionless",
	"Mostly Directionless",
	"Compiler",
	"Collector",
	"Cataloguer",
	"Taxonomist",
	"Ecologist",
	"Geneticist",
	"Elite",
];

pub(super) fn name(kind: &str, number: u64) -> Option<&'static str> {
	let names: &[&str] = match kind {
		"Combat" => &COMBAT,
		"Trade" => &TRADE,
		"Explore" => &EXPLORE,
		"Federation" => &FEDERATION,
		"Empire" => &EMPIRE,
		"CQC" => &CQC,
		"Soldier" => &SOLDIER,
		"Exobiologist" => &EXOBIOLOGIST,
		_ => return None,
	};
	names.get(usize::try_from(number).ok()?).copied()
}

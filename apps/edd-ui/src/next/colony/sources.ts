/**
 * Where the rules and numbers come from. What isn't in Frontier's notes was measured by players.
 */
export interface Source {
	name: string;
	url: string;
	/** The day of the version that was read, or on which it was published. */
	date: string;
	/** The license of the source, as it says itself. */
	license: string;
	gives: string;
}
export const sources: readonly Source[] = [
	{
		name: "Frontier: Trailblazers Update 3", url: "https://store.steampowered.com/news/app/359320", date: "2025-04-25", license: "Patch notes, only cited",
		gives: "Which links there are, which port takes them, what makes them stronger or weaker, and the economies a body gives.",
	},
	{
		name: "Frontier: later updates", url: "https://store.steampowered.com/news/app/359320", date: "2026-12-17", license: "Patch notes, only cited",
		gives: "A single large port counts as technology 35 at least, which opens its shipyard and outfitting (May 2025), the two strongest economies no longer lose goods (August 2025), and the weight of the first port (November 2025). Later notes changed no link.",
	},
	{
		name: "Raven Colonial", url: "https://github.com/njthomson/RavenColonialWeb", date: "2026-12-23", license: "GPL-3.0",
		gives: "How much each link and boost counts, compared with real stations, and what buildings cost in points and do for a system.",
	},
	{
		name: "ED Colonisation Planner", url: "https://github.com/gaborauth/ed-colonisation-planner", date: "2026-08-31", license: "GPL-3.0",
		gives: "A second set of numbers with readings from the game.",
	},
	{
		name: "DaftMav's Colonization Construction, version 3.4", url: "https://forums.frontier.co.uk/threads/v3-of-the-colonization-construction-spreadsheet-is-now-available.635762/", date: "2026-08-31", license: "Not stated, only cited",
		gives: "What construction sites usually ask for. Raven Colonial, BGS-Tally and ED Colonisation Planner have the same list. Also points, effects and who sells what.",
	},
	{
		name: "EDColonisation wiki by herzbube", url: "https://wiki.herzbube.ch/wiki/EDColonisation", date: "2026-10-12", license: "CC BY-SA 4.0",
		gives: "A check on which economy sells which goods.",
	},
];

/** What stays uncertain, for the player to read. Each is the careful reading where sources disagree. */
export const doubts: readonly string[] = [
	"Players measured how much links and boosts count. Frontier publishes only which there are, and patches can change them.",
	"Three sources count all large ports together for the price of the next one. From the sixth after the first port on, a Coriolis or Asteroid Base costs 12 points or 11. The plan uses 12. ED Colonisation Planner counts tier 2 and tier 3 separately, so a second Coriolis would cost 5 points there instead of 3.",
	"Frontier's notes say that agriculture is weaker where the star always shines on the same side. A measurement in the game found no difference, but one for rock and ice, which the notes don't name. The forecast makes both weaker.",
	"That water worlds are good for agriculture was measured by players. Frontier's notes name them only for tourism.",
	"Some economies sell combat stabilizers and battle weapons only under certain governments. Sources disagree about biowaste and a few others. The forecast never calls these likely.",
	"The effects on the system are scaled for the first port and for everything after it, losses included. Frontier's notes don't say whether losses are.",
	"Small and medium research settlements cost a tier 2 point here. Older lists say that they give one.",
	"The amounts on the shopping list come from one list that several community tools share. Real construction sites ask for a few percent more or less. Once you dock at a site, its own list counts.",
	"How much a market has in stock depends on its population and grows over weeks. The plan doesn't estimate it.",
];

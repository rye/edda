// The search for a system to colonize, and the card that shows one.
import { Link } from "@tanstack/react-router";
import type { ReactNode } from "react";
import { systemPlace } from "./bookmarks/api";
import { BookmarkButton } from "./bookmarks/button";
import { toColonies } from "./commander/colonies/data";
import { classWords, count, people, powerName, stationName } from "./places/names";
import { StationLink } from "./places/stations";
import { aspectNames, aspects, best, checks, ly, reasonText, scanText, tenth, totalText, warningText, type Colony, type Nearby, type Reason } from "./search-colony";
import { explorerSearch, inSystem, type Column, type Row } from "./search-columns";
import type { Field, Values } from "./search-fields";
import type { Mode } from "./search-modes";
import { colonyPresets } from "./search-presets";
import { allegiances, limit, nearRequest, radius, rowsOf } from "./search-shared";
import styles from "./search-colonies.module.css";
import { Ago, Badge, ButtonLink, Meter, SystemName, type IconName } from "./ui";
import { words } from "./words";

// Each has to be a name in POWER in edd-galaxy-model/src/vocabulary/lists.rs; a test compares them.
export const powers = [
	"aisling_duval", "archon_delaine", "arissa_lavigny_duval", "denton_patreus", "edmund_mahon", "felicia_winters", "jerome_archer",
	"li_yong_rui", "nakato_kaine", "pranav_antal", "yuri_grom", "zachary_hudson", "zemina_torval",
] as const;
/** Those of them that the game no longer has, with who came after. */
export const formerPowers: Readonly<Record<string, string>> = { zachary_hudson: "jerome_archer" };
// Each has to be a name of MustHave in edd-galaxy-search/src/colony.rs; a test compares them.
export const mustHaves: Readonly<Record<string, { label: string; icon?: IconName; popular?: boolean }>> = {
	landable_rocky: { label: "Landable rocky world", popular: true },
	landable_metal: { label: "Landable world rich in metal", popular: true },
	earth_like: { label: "Earth-like world", popular: true },
	water_world: { label: "Water world", popular: true },
	pristine_rings: { label: "Pristine rings", popular: true },
	terraformable: { label: "Terraformable world" },
	life: { label: "World with life" },
	black_hole_or_neutron_star: { label: "Black hole or neutron star" },
	full_scan: { label: "Every body scanned" },
};

const slider = (key: typeof aspects[number], hint: string): Field => ({ key, label: aspectNames[key], hint, main: true, kind: "number", min: 0, max: 10, integer: true, initial: "5", slider: true });
const powerOptions = [["", "Any"], ...powers.map(name => [name, powerName(name)] as const)] as const;

/** Buttons for one system. Whoever may search may also open the Commander page, and a plan needs no commander. */
const Actions = ({ colony, row }: { colony: Colony; row: Row }) => <div className={styles.actions}>
	<ButtonLink {...toColonies({ system: colony.address })} icon="hard-hat">Plan this colony</ButtonLink>
	<BookmarkButton place={systemPlace(inSystem(row))} />
	<ButtonLink to="/system/$address" params={{ address: colony.address }} icon="orbit">Open system</ButtonLink>
	<ButtonLink to="/explorer" search={explorerSearch(row) as never} icon="map-pin">On the map</ButtonLink>
</div>;

const economies = ({ economy, second_economy: second }: Pick<Nearby, "economy" | "second_economy">) =>
	[economy, second].filter(name => name && name !== "none").map(name => words(name!)).join(" and ");
const system = ({ name, address }: Pick<Nearby, "name" | "address">) => <SystemName name={name ?? "Unnamed system"} address={address} />;

type Facts = [label: string, value: ReactNode][];
/** What is known about the place and its bodies, as labels and values. An empty value was not read, and is left out. */
function facts(colony: Colony): Facts {
	const { claim_station: claim, bodies, rings = [], port_economies: ports = [], details_missing: isShort } = colony;
	const spots = rings.flatMap(ring => ring.hotspots);
	const pristine = rings.filter(({ reserve }) => reserve === "pristine").length;
	return [
		["Claim from", claim ? <>
			<StationLink station={claim}>{stationName(claim)}</StationLink> in {system(claim.system)}
			<small>{ly(claim.distance_ly)} away. {claim.faction ? `Owned by ${claim.faction}. ` : "Nobody reported its owner. "}{claim.docked_at ? <>Contact seen <Ago time={claim.docked_at} />.</> : "Nobody reported when."}</small>
		</> : !isShort && <>No contact known<small>No station within 15 ly is known to have a colonization contact.</small></>],
		["Bodies", bodies && bodies.stars + bodies.planets > 0 && <>{count(bodies.landable, "landable world")}
			<small>{bodies.kinds.map(({ class: name, count }) => `${count} × ${classWords({ class: name }) ?? name}`).join(", ")}</small></>],
		["Rings", rings.length > 0 && <>{count(rings.length, "ring")}{pristine > 0 && `, ${pristine} pristine`}
			<small>{[...new Set(rings.map(ring => ring.class).filter(Boolean))].map(name => words(name!)).join(", ")}{spots.length > 0 && `. Hotspots: ${[...new Set(spots.map(({ name }) => words(name)))].join(", ")}`}</small></>],
		["Ports would lean to", ports.length > 0 && <>{ports.slice(0, 3).map(({ economy }) => words(economy)).join(", ")}
			<small>From the kinds of bodies. What you build changes it.</small></>],
	];
}
/** Who lives nearby. */
function neighbors({ nearest_inhabited: nearest, supply_hub: hub, power_support: support, inhabited_within_15_ly: within }: Colony): Facts {
	return [
		["Nearest people", nearest && <>{system(nearest)}
			<small>{ly(nearest.distance_ly)} away{nearest.population ? `, ${people(nearest.population)} people` : ""}. {within > 1 && `${within} inhabited systems within 15 ly.`}</small></>],
		["Supplies from", hub ? <>{system(hub)}<small>{ly(hub.distance_ly)} away. {economies(hub) && `${economies(hub)}.`}</small></> : <>None close by<small>No system with a million people that makes building materials is known within 30 ly.</small></>],
		["Power", support ? <>{support.power ? powerName(support.power) : "Unknown"}<small>{support.power_state && `${words(support.power_state)} in `}{support.name ?? "a system"}, {ly(support.distance_ly)} away.</small></> : <>None in reach<small>No power is known to hold a Fortified system within 20 ly or a Stronghold within 30 ly.</small></>],
	];
}
const Facts = ({ facts }: { facts: Facts }) => <dl className={styles.facts}>{facts.filter(([, value]) => value).map(([label, value]) => <div key={label}><dt>{label}</dt><dd>{value}</dd></div>)}</dl>;

function ColonyCard({ colony, row, values }: { colony: Colony; row: Row; values: Values }) {
	const reason = (one: Reason) => reasonText(colony, one, values.home_system !== undefined);
	const scan = scanText(colony);
	const star = colony.star_class && classWords({ kind: "star", class: colony.star_class });
	return <article className="search-card">
		<header>
			<div><h3><SystemName name={colony.name ?? "Unnamed system"} address={colony.address} /></h3>
				<p className={styles.place}>{ly(colony.distance_ly)} away{star && `, ${star}`}</p></div>
			<p className={styles.total}><strong>{Math.round(colony.total)}</strong> of 100</p>
		</header>
		{scan && <p className={styles.scan}><Badge tone={scan.tone}>{scan.label}</Badge> {scan.text}{colony.updated_at && <> Last report <Ago time={colony.updated_at} />.</>}</p>}
		{colony.details_missing && <p className={styles.warning}>The search ran out of time, so some facts and warnings are missing here. The scores are complete.</p>}
		{colony.warnings?.map(warning => <p key={`${warning.kind} ${warning.name}`} className={styles.warning}>{warningText(warning)}{warning.seen_at && <> Reported <Ago time={warning.seen_at} />.</>}</p>)}
		<div className={styles.scores}>{aspects.map(aspect => {
			const { score, reasons } = colony.scores[aspect];
			// Without a scan nobody knows whether there is anything.
			const isUnknown = !reasons.length && colony.scan?.state === "none";
			return <section key={aspect} aria-label={aspectNames[aspect]}>
				<Meter label={aspectNames[aspect]} value={isUnknown ? null : score} text={String(Math.round(score))} />
				{reasons.length ? <ul>{best(reasons).map(one => <li key={one.fact}>{reason(one)}</li>)}</ul> : <p>{isUnknown ? "Nobody scanned it." : "Nothing known that counts."}</p>}
			</section>;
		})}</div>
		<Facts facts={facts(colony)} />
		<details><summary>Check in the game before claiming</summary><ul className="search-reasons">{checks(colony).map(check => <li key={check}>{check}</li>)}</ul></details>
		<details><summary>Who lives nearby</summary><Facts facts={neighbors(colony)} /></details>
		<details><summary>How the points add up</summary><div className={styles.points}>{aspects.map(aspect => <section key={aspect}><h4>{aspectNames[aspect]}</h4>
			<ul>{colony.scores[aspect].reasons.map(one => <li key={one.fact}>{reason(one)} <strong>+{tenth(one.points)}</strong></li>)}<li>Score <strong>{sum(colony, aspect)}</strong></li></ul></section>)}</div>
			<p className={styles.sum}>Each score counts by its weight in your search: {totalText(colony, values)}</p></details>
		<Actions colony={colony} row={row} />
	</article>;
}

/** A score, and the sum of its points if that is more. */
function sum(colony: Colony, aspect: typeof aspects[number]) {
	const { score, reasons } = colony.scores[aspect];
	const points = reasons.reduce((sum, one) => sum + one.points, 0);
	return points > score + .5 ? `${tenth(points)}, counts as ${tenth(score)}` : tenth(score);
}

const score = (id: string, label: string, value: (colony: Colony) => number): Column => ({ id, label, descending: true, value: row => row.colony ? value(row.colony) : null });
const columns: readonly Column[] = [
	score("total", "Total", ({ total }) => total),
	...aspects.map(aspect => score(aspect, aspectNames[aspect], ({ scores }) => scores[aspect].score)),
	{ id: "distance", label: "Distance", value: row => row.distance_ly ?? null },
	{ id: "system", label: "Name", value: row => row.system_name ?? null },
];

export const colonies: Mode = {
	id: "colonies", label: "Colonization", icon: "flag", near: true, noun: ["system", "systems"],
	about: "Find a system worth claiming, and see why it is.",
	presets: { label: "Fill in", items: colonyPresets },
	advice: () => "Eddington only knows what players reported. It can’t see claims, permits, free building sites or what a port will produce, so check those in the game. " +
		"For your own steel, titanium and CMM Composite, look for a Civilian surface port site on a landable rocky world with room for a Refinery Hub, and keep Refinery among the port’s top two economies.",
	fields: [
		slider("supplies", "Rocky and metal-rich worlds to land on."), slider("room", "Many worlds to build on."),
		slider("special", "Rare worlds, life, rings and dark stars."), slider("location", "Near home, supplies, people and powers."),
		{ key: "must_have", label: "Must have", main: true, kind: "many", initial: "", options: Object.keys(mustHaves), look: name => mustHaves[name], hint: "Leaves out systems where nobody has reported it." },
		{ key: "claim_faction", label: "Claim from a faction", main: true, kind: "text", initial: "", maxBytes: 128, hint: "It must own a station with a colonization contact within 15 ly." },
		{ key: "departure_power", label: "Claim from a power’s space", main: true, kind: "choice", options: powerOptions, initial: "", hint: "It must control the system with that station." },
		radius,
		{ key: "home_system", label: "Home or supply system", kind: "text", initial: "", maxBytes: 128, hint: "Location then counts the distance to it, not to the start." },
		{ key: "min_landable", label: "Minimum landable worlds", kind: "number", min: 1, max: 512, integer: true, initial: "" },
		{ key: "acquisition_power", label: "In reach of a power", kind: "choice", options: powerOptions, initial: "", hint: "Within 20 ly of its Fortified systems or 30 ly of its Strongholds." },
		{ key: "claim_allegiance", label: "Allegiance of the claim station", kind: "choice", initial: "",
			options: [["", "Any"], ...allegiances.map(name => [name.toLowerCase().replaceAll(" ", "_"), name] as const)] },
		{ key: "departure_faction", label: "Faction in control there", kind: "text", initial: "", maxBytes: 128, hint: "It must control the system with the claim station." },
		limit,
	],
	request: ({ supplies, room, special, location, radius_ly, limit, ...filter }, center) =>
		nearRequest("colonies", { radius_ly, limit }, center, { weights: { supplies, room, special, location }, ...filter }),
	rows: payload => rowsOf<Colony>(payload, colony => ({
		system_address: colony.address, system_name: colony.name, coords: colony.position_ly, distance_ly: colony.distance_ly, colony,
	})),
	limit: values => Number(values.limit),
	columns: () => columns,
	card: (row, values) => row.colony && <ColonyCard colony={row.colony} row={row} values={values} />,
	order: () => ({
		text: "Best first, by what matters most to you.", sort: { column: "total", descending: true },
		note: "Each score is a sum of points for things that players reported. A system that is not fully scanned can be better than its scores. Systems with a construction site are left out, unless later reports show that its claim has ended. Economies of ports follow Frontier’s notes, and how strong they get is players’ research.",
	}),
	widen: "Try a larger radius or fewer things that it must have.",
	unknown: "Things that nobody reported don’t match.",
};

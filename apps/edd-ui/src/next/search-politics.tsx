// The search for places where a player can help or hinder somebody, and the card that shows one.
import { systemPlace } from "./bookmarks/api";
import { BookmarkButton } from "./bookmarks/button";
import { people, powerName } from "./places/names";
import { powers } from "./search-colonies";
import { ly } from "./search-colony";
import { explorerSearch, inSystem, type Column, type Row } from "./search-columns";
import type { Field } from "./search-fields";
import type { Mode } from "./search-modes";
import { actionText, certainties, heading, isAboutPower, kinds, partyName, reasons, side, task, type Kind, type Opportunity } from "./search-opportunity";
import { limit, nearRequest, radius, rowsOf } from "./search-shared";
import styles from "./search-politics.module.css";
import { Ago, Badge, ButtonLink, SystemName, type IconName } from "./ui";

// The ones that the search takes; a test compares them.
export const superpowers = ["alliance", "empire", "federation"] as const;

/** Sorts names into powers, superpowers and minor factions, which are all the others. */
export function causes(names: readonly string[]) {
	const found = { powers: [] as string[], superpowers: [] as string[], factions: [] as string[] };
	for (const name of names) {
		const code = name.toLowerCase().replace(/[^a-z]+/g, "_");
		if (powers.some(power => power === code)) found.powers.push(code);
		else if (superpowers.some(superpower => superpower === code)) found.superpowers.push(code);
		else found.factions.push(name);
	}
	return found;
}

const icons: Readonly<Record<Kind, IconName>> = {
	hold_system: "shield", raise_system: "trending-up", acquire_system: "flag", undermine_system: "trending-down", conflict: "swords", control: "crown", retreat: "log-out", expansion: "maximize",
};

function OpportunityCard({ found, row }: { found: Opportunity; row: Row }) {
	const { label, tone } = certainties[found.certainty];
	return <article className="search-card">
		<header>
			<div><h3><SystemName name={found.name ?? "Unnamed system"} address={found.address} /></h3>
				<p className={styles.place}>{ly(found.distance_ly)} away{found.population ? `, ${people(found.population)} people` : ""}</p></div>
			<Badge icon={icons[found.kind]}>{heading(found)}</Badge>
		</header>
		<p className={styles.task}>{task(found)}</p>
		<div className={styles.tags}>
			{found.helps.map((party, index) => <Badge key={index} tone="ok" icon="handshake">Helps {partyName(party)}</Badge>)}
			{found.hinders.map((party, index) => <Badge key={index} tone="danger" icon="swords">Hinders {partyName(party)}</Badge>)}
		</div>
		{found.details_missing && <p className="search-stopped">The search ran out of time, so names are missing here.</p>}
		<div className={styles.parts}>
			<section><h4>Why now</h4><ul>{reasons(found).map(reason => <li key={reason}>{reason}</li>)}</ul></section>
			<section><h4>What counts {side(found)}</h4><ul>{found.actions.map(action => <li key={action}>{actionText(found, action)}</li>)}</ul></section>
		</div>
		<p className={styles.seen}>{found.outdated ? <><Badge tone="warn" icon="clock">Old report</Badge> Reported <Ago time={found.reported_at} />. {isAboutPower(found) ? "A new Powerplay week has started since" : "Influence changes every day"}, so look in the game first.</> :
			<><Badge tone={tone}>{label}</Badge> Reported <Ago time={found.reported_at} />.</>}</p>
		<div className={styles.actions}>
			<BookmarkButton place={systemPlace(inSystem(row))} />
			<ButtonLink to="/system/$address" params={{ address: found.address }} icon="orbit">Open system</ButtonLink>
			<ButtonLink to="/explorer" search={explorerSearch(row) as never} icon="map-pin">On the map</ButtonLink>
		</div>
	</article>;
}

const columns: readonly Column[] = [
	// Old reports come last, however urgent they were.
	{ id: "urgency", label: "Urgency", descending: true, value: ({ opportunity: found }) => found ? found.score - (found.outdated ? 1_000 : 0) : null },
	{ id: "distance", label: "Distance", value: row => row.distance_ly ?? null },
	{ id: "reported", label: "Newest report", descending: true, value: row => row.observed ?? null },
	{ id: "system", label: "Name", value: row => row.system_name ?? null },
];

interface Known { rows?: readonly Opportunity[]; looked_at?: { systems: number; without_report: number }; powerplay_cycle?: { ends_at: string } }
/** What the cards can't say: when the week ends, and that a missing report is no "no". */
function Notes({ payload }: { payload: unknown }) {
	const { rows, looked_at: looked, powerplay_cycle: cycle } = payload as Known;
	return <div className={styles.known}>
		{cycle && rows?.some(isAboutPower) && <p>The Powerplay week ends <Ago time={cycle.ends_at} />, on Thursday at 07:00 UTC. What you do until then counts for this one.</p>}
		{looked !== undefined && looked.without_report > 0 && <p>Nobody has reported who is in charge in {looked.without_report.toLocaleString("en-US")} of {looked.systems.toLocaleString("en-US")} inhabited systems there, so there can be more to do.</p>}
	</div>;
}

const names = (key: string, label: string, rest: Partial<Field>): Field => ({
	key, label, main: true, initial: "", ...rest, kind: "names", most: 20, maxBytes: 128,
	options: [...powers.map(powerName), ...superpowers.map(powerName)],
});

export const politics: Mode = {
	id: "politics", label: "Politics", icon: "landmark", near: true, noun: ["opportunity", "opportunities"],
	about: "Find where you can help those you support, or hinder those you oppose.",
	question: "Whom do you support or oppose?",
	advice: () => "Powerplay merits only count for the power that you are pledged to. A minor faction gains from what you do for it, whoever you are.",
	fields: [
		names("support", "I support", { hint: "A power, a minor faction or a superpower.", requiredWithout: { key: "oppose", problem: "Name somebody that you support or oppose." } }),
		names("oppose", "I oppose", { hint: "Leave it empty if there is nobody." }),
		radius,
		{ key: "kinds", label: "Only these", kind: "many", initial: "", options: Object.keys(kinds), look: kind => ({ label: kinds[kind as Kind], icon: icons[kind as Kind] }), hint: "Without a choice you get all of them." },
		{ key: "include_outdated", label: "Show old reports too", kind: "toggle", initial: "true", hint: "They come last. Look in the game before you go." },
		limit,
	],
	request: ({ support, oppose, kinds, include_outdated, ...near }, center) => nearRequest("opportunities", near, center, {
		support: causes(support as readonly string[] | undefined ?? []), oppose: causes(oppose as readonly string[] | undefined ?? []),
		...(kinds !== undefined && { kinds }), include_outdated,
	}),
	rows: payload => {
		let id = 0;
		return rowsOf<Omit<Opportunity, "id">>(payload, found => ({
			system_address: found.address, system_name: found.name, coords: found.position_ly, distance_ly: found.distance_ly, observed: found.reported_at,
			opportunity: { ...found, id: id++ } as Opportunity,
		}));
	},
	limit: values => Number(values.limit),
	columns: () => columns,
	card: row => row.opportunity && <OpportunityCard found={row.opportunity} row={row} />,
	order: () => ({
		text: "Most urgent first.", sort: { column: "urgency", descending: true },
		note: "How many control points and days it takes was measured by players. Frontier does not publish all of it.",
	}),
	widen: "Try a larger radius.",
	unknown: "Only what players reported is known, so look at the galaxy map of the game too.",
	extra: payload => <Notes payload={payload} />,
};

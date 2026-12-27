import { useMemo } from "react";
import type { CommanderReads, Opportunity } from "../commander-api";
import { readableSymbol } from "../names/readable";
import { pictureOf } from "../orrery/looks";
import type { SystemBody } from "../orrery/system";
import type { SystemRecord } from "../places/api";
import { useSystemRecord } from "../system-directory";
import { Ago, Badge, ButtonLink, Empty, Facts, Hero, Icon, Panel, Stat, StatStrip, SystemName, useNow } from "../ui";
import { drawnRings, Planet } from "../ui/system-art";
import { milliseconds } from "../ui/time";
import styles from "./commander.module.css";
import { Survey, useSystemArt } from "./overview";
import { Dated, Loaded, serviceSearch, SystemLinks, Trust, usable } from "./parts";
import { useRead } from "./reads";
import { UnscannedNearby } from "./unscanned-nearby";
import { amount, count, credits, plural, sentence, short, span } from "./words";

export function Exploration() {
	const unsold = useRead("unsold"), survey = useRead("survey"), targets = useRead("opportunities"), bodies = useRead("bodyContext");
	const system = survey.data?.current_system, address = usable(system?.system_address);
	const art = useSystemArt(address, system?.name), record = useSystemRecord(address).data;
	const held = unsold.data?.unsold, now = useNow();
	const nothing = held && !Number(held.exploration.systems) && !Number(held.exobiology.organisms);
	const since = milliseconds(held?.oldest?.observed_at);
	const unheard = nothing && Number(unsold.data!.coverage.processed_through) === 0;
	const marked = held && Number(held.exploration.uncertain_credits) > 0;
	return <>
		<Hero size="small" seed={system?.name ?? "exploration"} art={art && <span className={styles.scene}>{art}</span>} title="Exploration" lede={system?.name && <>You are in <SystemName name={system.name} address={address} /></>}
			actions={<SystemLinks address={address} primary />}
			strip={held && <StatStrip>
				<Stat label="Unsold data" value={unheard ? null : nothing ? "None" : short(held.estimated_credits)} unit={nothing || held.estimated_credits === null ? undefined : "Cr"} note={!nothing && "estimated, usually more"} />
				<Stat label="Held for" value={nothing ? unheard ? null : "–" : since !== undefined && since < now ? span((now - since) / 1000) : null} note={!nothing && "the oldest part"} />
				<Stat label="Systems" value={unheard ? null : count(held.exploration.systems)} note={!unheard && `${plural(held.exploration.bodies, "body", "bodies")}, ${count(held.exploration.mapped_bodies)} mapped`} />
				<Stat label="Samples" value={unheard ? null : count(held.exobiology.organisms)} note={held.exobiology.possible_first_logged_bonus !== null && Number(held.exobiology.possible_first_logged_bonus) > 0 && `up to ${credits(held.exobiology.possible_first_logged_bonus)} more if nobody logged them`} />
			</StatStrip>} />
		<Trust of={{ "your unsold data": unsold, "the system survey": survey, "bodies worth a visit": targets, "the body you are at": bodies }} />
		<div className={styles.halves}>
			<Panel title={system?.name ? `Survey of ${system.name}` : "This system"} note={system && <>You arrived <Ago time={system.arrived.observed_at} />.</>}><Loaded read={survey} lines={6}>{({ current_system }) => <Survey system={current_system} link={false} />}</Loaded></Panel>
			<Panel title="Worth a visit here" note={<>Bodies that you can land on, with signs of life. <Dated of={targets.data?.opportunities} /></>}>
				<Loaded read={targets} lines={5}>{({ opportunities }) => opportunities.length ? <ul className={styles.tasks}>{opportunities.map(target => <Target key={target.id} target={target} />)}</ul>
					: <Empty title="Nothing found yet" icon="leaf" action={address && <ButtonLink to="/search" search={{ mode: "exploration", kind: "biology", system: address } as never}>Look for life nearby</ButtonLink>}>Scan more bodies, or look in other systems.</Empty>}</Loaded>
			</Panel>
		</div>
		<UnscannedNearby />
		<div className={styles.halves}>
			<Panel title="Unsold data" note={marked ? `${credits(held.exploration.uncertain_credits)} of it may already be sold or lost.` : "You lose it if your ship is destroyed, and samples if you die."}>
				<Loaded read={unsold} lines={6}>{data => <Holdings data={data} address={address} />}</Loaded>
			</Panel>
			<Panel title="The body you are at"><Loaded read={bodies} lines={5}>{data => <Body data={data} record={record} />}</Loaded></Panel>
		</div>
	</>;
}

const footfall: Readonly<Record<string, string>> = { reported_absent: "no footprints then", reported_present: "somebody has walked here" };
const Target = ({ target }: { target: Opportunity }) => <li><Icon name="leaf" size="1.6rem" /><div><strong>{target.body_name}</strong>
	<span>{[plural(target.biological_signals, "biological signal"), target.was_mapped === true ? "mapped before" : target.was_mapped === false ? "not mapped when you scanned it" : null, footfall[target.footfall_status]].filter(Boolean).join(" · ")}</span></div></li>;

function Holdings({ data: { unsold, coverage }, address }: { data: CommanderReads["unsold"]; address?: string }) {
	const { exploration, exobiology } = unsold;
	const parts = [
		{ icon: "telescope", title: "Exploration", here: Number(exploration.systems), value: exploration.estimated_credits, held: `${plural(exploration.systems, "system")}, ${plural(exploration.bodies, "body", "bodies")}`, service: "Universal Cartographics", missing: exploration.unvalued_bodies, what: ["body", "bodies"] },
		{ icon: "dna", title: "Samples", here: Number(exobiology.organisms), value: exobiology.estimated_credits, held: plural(exobiology.organisms, "sample"), service: "Vista Genomics", missing: exobiology.unvalued_organisms, what: ["sample", "samples"] },
	] as const;
	if (parts.every(({ here }) => !here)) return <Empty title="Nothing to sell" icon="coins">{Number(coverage.processed_through) ? "Scan bodies or collect samples, and their value shows up here." : "What you find shows up here."}</Empty>;
	const last = unsold.last_death;
	return <><ul className={styles.tasks}>{parts.filter(({ here }) => here).map(({ icon, title, value, held, service, missing, what }) => {
		const without = Object.values(missing).reduce<number>((sum, value) => sum + Number(value), 0);
		return <li key={title}><Icon name={icon} size="1.6rem" /><div><strong>{title}{value !== null && ` · ${credits(value)}`}</strong><span>{held}{without > 0 && `, ${plural(without, what[0], what[1])} of unknown value`}</span></div>
			<ButtonLink to="/search" search={address ? serviceSearch(service, address) : { mode: "stations", services: service } as never}>Find a buyer</ButtonLink></li>;
	})}</ul>{last && <p className={styles.trust}>You last died <Ago time={last.evidence.observed_at} />.{last.rule === "exploration_possibly_lost" && " The samples were lost, and part of the exploration data may be."}</p>}</>;
}

const yes = (value: boolean | null, no = "No") => value === null ? null : value ? "Yes" : no;
function Body({ data, record }: { data: CommanderReads["bodyContext"]; /** Of the system that the page is about. */ record?: SystemRecord }) {
	const reference = data.current_body ?? data.last_scanned_body, address = usable(data.system?.system_address);
	const picture = useMemo(() => {
		const scan = reference?.dossier?.scan;
		if (!reference || !scan?.planet_class) return undefined;
		const reported = record && record.address === address ? record.bodies?.find(({ body_id, kind, class: of }) => String(body_id) === String(reference.body_id) && kind === "planet" && of) as SystemBody | undefined : undefined;
		// The commander's own scan doesn't come with the pressure of its air, its volcanism, its rings or how fast it turns.
		return pictureOf(reported ?? {
			body_id: Number(reference.body_id), kind: "planet", class: scan.planet_class, landable: scan.landable, atmosphere: scan.atmosphere_type,
			temperature_k: scan.temperature_k === null ? null : Number(scan.temperature_k),
		}, address);
	}, [reference, record, address]);
	if (!reference) return <Empty title="No body yet" icon="globe">Come close to one or scan it.</Empty>;
	const { dossier } = reference, scan = dossier?.scan, name = reference.body_name ?? dossier?.body_name;
	const signals = dossier?.signal_reports.find(({ signals }) => signals?.length)?.signals ?? [];
	return <div className={styles.body}>
		{picture && <svg viewBox="-60 -60 120 120" aria-hidden="true"><Planet {...picture} r={drawnRings(picture).length ? 25 : 46} /></svg>}
		<div className={styles.named}><strong>{name ?? "A body without a name"}</strong><span>{data.current_body ? "" : "Last scanned · "}{scan?.planet_class ? sentence(scan.planet_class) : scan?.star_type ? `Star of class ${scan.star_type}` : "Not scanned"} · <Ago time={reference.evidence.observed_at} /></span></div>
		{signals.length > 0 && <div className={styles.tags}>{signals.map(({ category, count: many, display_name }) => <Badge key={category} tone={category === "biological" ? "ok" : "accent"} icon={category === "biological" ? "leaf" : undefined}>
			{many === null ? "" : `${count(many)} `}{(display_name ?? readableSymbol(category)).toLowerCase()}</Badge>)}</div>}
		{scan && <Facts min="7.5rem" facts={[["You can land", yes(scan.landable)], ["Atmosphere", scan.atmosphere_type && (scan.atmosphere_type === "None" ? "None" : sentence(readableSymbol(scan.atmosphere_type).toLowerCase()))],
			["Temperature", amount(scan.temperature_k, "K")], ["From the star", amount(scan.distance_from_arrival_ls, "ls")], ["Mapped before", yes(scan.was_mapped, "Not when you scanned it")], ["Walked on before", yes(scan.was_footfalled, "Not when you scanned it")]]} />}
	</div>;
}

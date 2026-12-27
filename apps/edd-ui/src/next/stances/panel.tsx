// The list of the ones a commander supports and opposes, on the Commander page.
import { useId, useRef, useState } from "react";
import type { CommanderReads } from "../commander-api";
import { useRead } from "../commander/reads";
import { powerName } from "../places/names";
import { currentPowers, superpowers } from "../powers";
import { Button, ButtonLink, Empty, ErrorNotice, Field, Icon, Notice, Panel } from "../ui";
import { kindNames, named, nameOf, powerOf, superpowerOf, type Named, type Side } from "./api";
import { StanceButtons } from "./button";
import styles from "./stances.module.css";
import { useStanceReading, useStances } from "./state";

/** Asks whether to support the power that the journal has. It stays away after either answer. */
export function PledgeSuggestion() {
	const stances = useStances(), powerplay = useRead("powerplay", "", true, true);
	const pledge = powerplay.data?.pledge?.power, one = named("power", pledge);
	if (!stances || !one || stances.of(one)) return null;
	return <div className={styles.suggestion}><Notice><span className={styles.ask}><span>Your journal says that you are pledged to <b>{nameOf(one)}</b>. Add them to the ones you support?</span>
		<Button icon="handshake" onClick={() => stances.set(one, "support")}>Support them</Button><Button look="quiet" onClick={() => stances.set(one, "neither")}>No, thanks</Button></span></Notice></div>;
}

/** What somebody typed. The name of a power or a superpower means that, and any other is a minor faction. */
export const typed = (name: string): Named | undefined => {
	const kind = powerOf(name) ? "power" : superpowerOf(name) ? "superpower" : "faction";
	return named(kind, name);
};

export function StancePanel({ factions }: { /** Those that the commander has met, to choose from while typing. */ factions?: CommanderReads["factions"]["page"]["rows"] }) {
	const { stances, failed, retry } = useStanceReading();
	const [name, setName] = useState("");
	const lists = useRef<HTMLDivElement>(null);
	const id = useId(), one = typed(name);
	if (failed) return <Panel title="Who you support and oppose"><ErrorNotice retry={retry}>Your list could not be loaded.</ErrorNotice></Panel>;
	if (!stances) return null;
	const add = (side: Side) => {
		if (!one) return;
		stances.set(one, side);
		setName("");
	};
	const sides = [["support", "You support", "Nobody yet."], ["oppose", "You oppose", "Nobody."]] as const;
	return <Panel title="Who you support and oppose" note="Only you can see this. Searches can start from it, and it never changes anything in the game."
		actions={stances.list.length > 0 && <ButtonLink look="quiet" icon="landmark" to="/search" search={{ mode: "politics" } as never}>Find where you can help</ButtonLink>}>
		<PledgeSuggestion />
		<div ref={lists} tabIndex={-1} className={styles.lists} aria-label="Your list" role="group">{stances.list.length ? <div className={styles.sides}>{sides.map(([side, title, none]) => {
			const ones = stances.list.filter(other => other.side === side);
			return <section key={side} aria-label={title}><h3>{title}</h3>{ones.length ? <ul>{ones.map(other => <li key={`${other.kind} ${other.name}`}>
				<span><strong>{nameOf(other)}</strong><small>{kindNames[other.kind]}</small></span><span className={styles.entry}><StanceButtons {...other} /><button type="button" className={styles.button} aria-label={`Remove ${nameOf(other)} from your list`} onClick={() => {
					stances.remove(other);
					// The button goes away with its row, and the focus would start over at the top of the page.
					lists.current?.focus({ preventScroll: true });
				}}>
					<span className={styles.face}><Icon name="x" /></span><span className={styles.tip} aria-hidden="true">Remove</span></button></span></li>)}</ul> : <p>{none}</p>}</section>;
		})}</div> : <Empty title="Nobody yet" icon="handshake">Type a name here, or press the two hands beside a power or faction on the page of a system.</Empty>}</div>
		<form className={styles.add} onSubmit={event => { event.preventDefault(); add("support"); }}>
			<Field label="Add somebody" hint={one ? `${kindNames[one.kind]}.${one.kind === "faction" ? " Use its exact name." : ""}` : "A power, a superpower or a minor faction."}>
				<input type="text" autoComplete="off" maxLength={128} list={id} value={name} onChange={event => setName(event.target.value)} /></Field>
			<datalist id={id}>{[...currentPowers, ...superpowers].map(powerName).concat(factions?.map(({ faction }) => faction) ?? []).map(name => <option key={name} value={name} />)}</datalist>
			<div><Button type="submit" icon="handshake" disabled={!one}>Support</Button><Button icon="swords" disabled={!one} onClick={() => add("oppose")}>Oppose</Button></div>
		</form>
	</Panel>;
}

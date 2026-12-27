import { Link } from "@tanstack/react-router";
import { useState } from "react";
import { Badge, Button, classes, type Tone } from "../ui";
import styles from "./alerts.module.css";
import { levelLabels, type Alert, type AlertLink, type Command } from "./maintenance";

/** A command to run elsewhere. This page only copies it. */
function CommandText({ command: { steps, text, after = [] } }: { command: Command }) {
	const [notice, setNotice] = useState("");
	async function copy() {
		try {
			await navigator.clipboard.writeText(text);
			setNotice("Command copied");
		} catch {
			setNotice("Clipboard unavailable. Select the command and copy it.");
		}
	}
	return <>
		{steps.map(step => <p key={step}>{step}</p>)}
		<pre data-command><code>{text}</code></pre>
		<div className={styles.copy}><Button icon="copy" onClick={() => void copy()}>Copy command</Button> <span role="status">{notice}</span></div>
		{after.map(step => <p key={step}>{step}</p>)}
	</>;
}

const targets: Record<AlertLink, { to: string; label: string }> = {
	rejections: { to: "/backend/ingest", label: "See why messages were rejected" },
	ingest: { to: "/backend/ingest", label: "Open Live capture" },
	backfill: { to: "/backend/backfill", label: "Open Import worker" },
	coverage: { to: "/backend/coverage", label: "Open Coverage & imports" },
	tiles: { to: "/backend/map-tiles", label: "Open Map tiles" },
};
const tones: Record<Alert["level"], Tone> = { urgent: "danger", warning: "warn", unknown: "quiet" };

/** `linked` adds links to what explains each alert, except `here`, the page that shows them. It needs a router. */
export function Alerts({ alerts, linked, here }: { alerts: Alert[]; linked?: boolean; here?: AlertLink }) {
	if (!alerts.length) return null;
	return <ul className={styles.alerts}>{alerts.map(({ id, level, title, details, command, links }) => {
		const shown = linked ? links.filter(id => id !== here) : [];
		return <li key={id} data-level={level} className={classes(styles.alert, styles[level])}>
			<h3><Badge tone={tones[level]} icon={level === "unknown" ? "info" : "warning"}>{levelLabels[level]}</Badge> {title}</h3>
			{details.map(detail => <p key={detail}>{detail}</p>)}
			{command && <CommandText command={command} />}
			{shown.length > 0 && <p className={styles.links}>{shown.map(id => <Link key={id} to={targets[id].to}>{targets[id].label}</Link>)}</p>}
		</li>;
	})}</ul>;
}

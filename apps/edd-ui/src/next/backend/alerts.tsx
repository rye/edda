import { Link } from "@tanstack/react-router";
import { useState } from "react";
import { levelLabels, type Alert, type Command } from "./maintenance";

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
		<pre className="command"><code>{text}</code></pre>
		<p><button type="button" onClick={() => void copy()}>Copy command</button> <span role="status">{notice}</span></p>
		{after.map(step => <p key={step}>{step}</p>)}
	</>;
}

const sectionLinks = { ingest: "Inspect EDDN messages", backfill: "View imports and schedule" };

/** `linked` adds a link to the section that explains each alert. */
export function Alerts({ alerts, linked }: { alerts: Alert[]; linked?: boolean }) {
	if (!alerts.length) return null;
	return <ul className="alerts">{alerts.map(({ id, level, title, details, command, section }) => <li key={id} data-level={level}>
		<h3><span className="alert-level">{levelLabels[level]}</span> {title}</h3>
		{details.map(detail => <p key={detail}>{detail}</p>)}
		{command && <CommandText command={command} />}
		{linked && <Link to="/backend/$section" params={{ section }}>{sectionLinks[section]}</Link>}
	</li>)}</ul>;
}

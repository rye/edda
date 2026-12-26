import { Link } from "@tanstack/react-router";
import { useState } from "react";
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
		<pre className="command"><code>{text}</code></pre>
		<p><button type="button" onClick={() => void copy()}>Copy command</button> <span role="status">{notice}</span></p>
		{after.map(step => <p key={step}>{step}</p>)}
	</>;
}

const targets: Record<AlertLink, { to: string; label: string }> = {
	rejections: { to: "/backend/ingest", label: "See why messages were rejected" },
	ingest: { to: "/backend/ingest", label: "Inspect EDDN messages" },
	backfill: { to: "/backend/backfill", label: "View imports and schedule" },
	coverage: { to: "/backend/coverage", label: "Inspect the coverage timeline" },
};

/** `linked` adds links to what explains each alert, except `here`, the page that shows them. It needs a router. */
export function Alerts({ alerts, linked, here }: { alerts: Alert[]; linked?: boolean; here?: AlertLink }) {
	if (!alerts.length) return null;
	return <ul className="alerts">{alerts.map(({ id, level, title, details, command, links }) => <li key={id} data-level={level}>
		<h3><span className="alert-level">{levelLabels[level]}</span> {title}</h3>
		{details.map(detail => <p key={detail}>{detail}</p>)}
		{command && <CommandText command={command} />}
		{linked && links.filter(id => id !== here).map(id => <Link key={id} to={targets[id].to}>{targets[id].label}</Link>)}
	</li>)}</ul>;
}

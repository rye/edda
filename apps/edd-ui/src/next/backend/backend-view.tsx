import { Link, useParams } from "@tanstack/react-router";
import { useContext } from "react";
import { sessionContext } from "../access";
import { sections } from "./sections";

export function BackendView() {
	const { section: id } = useParams({ strict: false }) as { section?: string };
	const { canMaintain } = useContext(sessionContext);
	if (canMaintain === false) return <section className="backend-section" aria-labelledby="backend-heading">
		<h1 id="backend-heading">Maintenance</h1>
		<p>Only an administrator can open these pages.</p>
	</section>;
	const section = sections.find(section => section.id === id);
	const Component = section?.component;
	return <>
		<nav className="backend-nav" aria-label="Maintenance sections">
			{sections.map(({ id, label }) => <Link key={id} to="/backend/$section" params={{ section: id }}
				activeOptions={{ includeSearch: false }}>{label}</Link>)}
		</nav>
		<section className="backend-section" aria-labelledby="backend-heading">
			<h1 id="backend-heading">{section?.label ?? "No such section"}</h1>
			<p className="backend-description">{section?.description ?? "Choose a section above."}</p>
			{Component && <Component />}
		</section>
	</>;
}

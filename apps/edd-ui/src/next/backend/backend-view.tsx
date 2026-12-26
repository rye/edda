import { Link, useParams } from "@tanstack/react-router";
import { useContext, useEffect, useRef } from "react";
import { sessionContext } from "../access";
import { Icon } from "../ui/icon";
import styles from "./backend-view.module.css";
import { sections } from "./sections";

export function BackendView() {
	const { canMaintain } = useContext(sessionContext);
	// The server refuses these reports to others, so nothing below may ask for them.
	return canMaintain === false ? <AdministratorsOnly /> : <Maintenance />;
}

const AdministratorsOnly = () => <section className={styles.refused} aria-labelledby="backend-heading">
	<Icon name="lock" size="2.5rem" />
	<h1 id="backend-heading">Administrators only</h1>
	<p>Maintenance is for the people who run this server. If you need it, ask an administrator to make you one.</p>
	<Link to="/explorer">Open the galaxy map</Link>
</section>;

function Maintenance() {
	const { section: id } = useParams({ strict: false }) as { section?: string };
	const section = sections.find(section => section.id === id);
	const Component = section?.component;
	const nav = useRef<HTMLElement>(null);
	// On a phone the sections are one row that scrolls, and the open one may be past its end.
	useEffect(() => {
		const row = nav.current;
		const open = row?.querySelector<HTMLElement>("[aria-current=page]");
		if (row && open) row.scrollLeft = open.offsetLeft - row.offsetLeft - 16;
	}, [id]);
	return <div className={styles.layout}>
		<nav ref={nav} className={styles.nav} aria-label="Maintenance sections">
			{sections.map(({ id, label }) => <Link key={id} to="/backend/$section" params={{ section: id }}
				activeOptions={{ includeSearch: false }}>{label}</Link>)}
		</nav>
		<section className={styles.section} aria-labelledby="backend-heading">
			<header>
				<h1 id="backend-heading">{section?.label ?? "No such section"}</h1>
				<p>{section?.description ?? "Choose a section from the list."}</p>
			</header>
			{Component && <Component />}
		</section>
	</div>;
}

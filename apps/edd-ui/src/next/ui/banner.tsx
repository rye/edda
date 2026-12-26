import type { ReactNode } from "react";
import styles from "./banner.module.css";
import { known, type Fact } from "./panel";

/** Who a page is about, with the few facts that every one of its parts needs. */
export const Banner = ({ mark, name, note, facts }: { mark?: ReactNode; name: string; note?: ReactNode; facts: readonly Fact[] }) =>
	<section className={styles.banner} aria-label={name}>
		<div className={styles.name}>{mark}<div><strong>{name}</strong>{note && <small>{note}</small>}</div></div>
		<dl className={styles.facts}>{facts.map(([label, value]) => <div key={label}><dt>{label}</dt><dd>{known(value)}</dd></div>)}</dl>
	</section>;

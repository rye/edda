import { CatchBoundary } from "@tanstack/react-router";
import { useContext, type ComponentType } from "react";
import { sessionContext } from "../access";
import { SharedVoice } from "../events";
import { Button, Empty, Rank, Tabs, useTab, type Tab } from "../ui";
import { Colonies } from "./colonies";
import styles from "./commander.module.css";
import { Exploration } from "./exploration";
import { Inventory } from "./inventory";
import { Missions } from "./missions";
import { Overview } from "./overview";
import { highest, Ranks } from "./ranks";
import { useJournalRefresh, useRead } from "./reads";
import { Ships } from "./ships";
import { Travel } from "./travel";

const sections = [
	{ id: "overview", label: "Overview", page: Overview },
	{ id: "ships", label: "Ships", page: Ships },
	{ id: "inventory", label: "Materials", page: Inventory },
	{ id: "ranks", label: "Ranks & reputation", page: Ranks },
	{ id: "missions", label: "Missions", page: Missions },
	{ id: "exploration", label: "Exploration", page: Exploration },
	{ id: "travel", label: "Travel", page: Travel },
	{ id: "colonies", label: "Colonies", page: Colonies },
] as const satisfies readonly (Tab & { page: ComponentType })[];

/** Everything about the commander who plays, one section at a time. */
export function CommanderView() {
	const { revision } = useContext(sessionContext);
	const section = useTab(sections);
	const name = useRead("profile").data?.name;
	const best = highest(useRead("ranks").data?.ranks);
	useJournalRefresh();
	const Page = sections.find(({ id }) => id === section)!.page;
	return <>
		<div className={styles.bar}><div>
			{name && <span className={styles.who}>{best && <Rank career={best.career} rank={best.rank} label={best.name} size="2.1rem" />}<strong>{name}</strong></span>}
			<Tabs tabs={sections} label="Commander" alone />
			<SharedVoice className={styles.voice} />
		</div></div>
		{/* Another commander starts with nothing from the one before. */}
		<div className={styles.frame} key={revision}>
			{/* One section that breaks leaves the others and the voice usable. */}
			<CatchBoundary getResetKey={() => section} errorComponent={({ reset }) => <div role="alert"><Empty title="This section cannot be shown" icon="warning" action={<Button icon="refresh-cw" onClick={reset}>Try again</Button>}>The others still work.</Empty></div>}><Page /></CatchBoundary>
		</div>
	</>;
}

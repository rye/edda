import type { ComponentType } from "react";
import { Overview } from "./overview";
import { EventsView } from "../events";
import { IngestSection } from "../ingest-view";
import { StorageView } from "../storage-view";
import { BackfillSection } from "./backfill";
import { CoverageSection } from "./coverage";
import { QueryPerformanceSection } from "./query-performance";
import { SnapshotsSection } from "./snapshots";
import { TimingSection } from "./timing";

export interface Section {
	/** The path under `/backend/`; must match `sectionSlug`. */
	id: string;
	/** Shown in the navigation and as the section's `h1`. */
	label: string;
	description: string;
	/** Fetches its own feeds. Only the open section is mounted. */
	component: ComponentType;
}

/** Sections in navigation order. `/backend` opens the first. */
export const sections: Section[] = [
	{ id: "coverage", label: "Coverage & imports", description: "Which periods the galaxy data covers, where it has gaps, and the imports that fill them.", component: CoverageSection },
	{ id: "status", label: "Status", description: "What needs attention in live capture and scheduled updates, with links to the detailed reports.", component: Overview },
	{ id: "ingest", label: "EDDN ingest", description: "Whether capture is healthy, what became of its messages, and public events near your commander.", component: IngestSection },
	{ id: "events", label: "Live events", description: "Your collector's journal, derived and state events as they arrive, and voice announcement controls.", component: EventsView },
	{ id: "backfill", label: "Backfill", description: "Scheduled Spansh maintenance, how to recover it, and import progress.", component: BackfillSection },
	{ id: "timing", label: "Write timing", description: "Latency and throughput by write phase for imports and EDDN.", component: TimingSection },
	{ id: "query-performance", label: "Query performance", description: "Slow and costly database queries, what is likely behind them and what to try next.", component: QueryPerformanceSection },
	{ id: "snapshots", label: "Snapshots", description: "Store and import snapshot totals, Spansh coverage and density.", component: SnapshotsSection },
	{ id: "storage", label: "Storage & maintenance", description: "Database sizes, activity and maintenance operations.", component: StorageView },
];

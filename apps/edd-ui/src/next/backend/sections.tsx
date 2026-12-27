import type { ComponentType } from "react";
import { MapSoundSection } from "./map-sound";
import { MapTilesSection } from "./map-tiles";
import { Overview } from "./overview";
import { EventsView } from "../events";
import { IngestSection } from "../ingest-view";
import { StorageView } from "../storage-view";
import { BackfillSection } from "./backfill";
import { CoverageSection } from "./coverage";
import { QueryPerformanceSection } from "./query-performance";
import { SearchRequestsSection } from "./search-requests";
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
	{ id: "coverage", label: "Coverage & imports", description: "What is covered, what is missing, and the imports that fill it.", component: CoverageSection },
	{ id: "map-tiles", label: "Map tiles", description: "What the galaxy map shows, and how to build and publish a newer one.", component: MapTilesSection },
	{ id: "status", label: "Status", description: "What needs attention now, and where to look closer.", component: Overview },
	{ id: "ingest", label: "Live capture", description: "Whether live messages from EDDN are saved, what became of them, and the ones near your commander.", component: IngestSection },
	{ id: "events", label: "Live events", description: "What your own collector sends as you play, and the voice announcements.", component: EventsView },
	{ id: "backfill", label: "Import worker", description: "What the worker that imports the Spansh dumps is doing, and how to get it going again.", component: BackfillSection },
	{ id: "timing", label: "Write speed", description: "How long each step of a write takes, for imports and for live messages.", component: TimingSection },
	{ id: "query-performance", label: "Slow queries", description: "Slow and costly database queries, what is likely behind them and what to try next.", component: QueryPerformanceSection },
	{ id: "search-requests", label: "Search results", description: "How often a galaxy search finds everything it was asked for, why the others stop, and what they cost.", component: SearchRequestsSection },
	{ id: "snapshots", label: "Snapshots", description: "The daily counts of what is stored, and where in the galaxy it is.", component: SnapshotsSection },
	{ id: "storage", label: "Storage", description: "How large the database is, what it is doing, and the upkeep of its tables.", component: StorageView },
	{ id: "map-sound", label: "Map sound", description: "Tune the galaxy map’s instruments, movement and navigation cues at each scale.", component: MapSoundSection },
];

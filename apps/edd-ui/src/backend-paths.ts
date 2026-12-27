/** The section that `/backend` opens: the first in `next/backend/sections.tsx`. */
export const firstSection = "coverage";
/** Earlier top-level paths; each is now `/backend/<same name>`. */
export const movedSections = ["backfill", "events", "ingest", "storage"] as const;
/** Section ids: lowercase words joined by single hyphens. */
export const sectionSlug = /^[a-z][a-z0-9]*(?:-[a-z0-9]+)*$/;

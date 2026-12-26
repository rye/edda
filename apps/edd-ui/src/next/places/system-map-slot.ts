import type { ComponentType } from "react";
import type { SystemRecord } from "./api";

/**
 * The drawing of a system with its orbits. The system page has a "System view" tab, before "Bodies", as soon as this is set.
 * Load the component on demand with `lazy`, because it needs much more code than the rest of the page.
 */
export const systemMap: ComponentType<{ record: SystemRecord }> | undefined = undefined;

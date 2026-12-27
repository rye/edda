import type { ComponentType, ReactNode } from "react";
import { SystemInPage } from "../orrery/embedded";
import type { SystemRecord } from "./api";

/**
 * The drawing of a system with its orbits, for the "System view" tab of its page. Its engine loads when somebody opens the tab.
 * It fills the box that it is in, with `title` in a corner, and puts its time and its list of bodies into `controls`.
 */
export const SystemMap: ComponentType<{ record: SystemRecord; title: ReactNode; controls: HTMLElement | null }> = SystemInPage;

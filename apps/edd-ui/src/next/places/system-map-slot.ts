import type { ComponentType } from "react";
import { SystemInPage } from "../orrery/embedded";
import type { SystemRecord } from "./api";

/** The drawing of a system with its orbits, for the "System view" tab of its page. Its engine loads when somebody opens the tab. */
export const SystemMap: ComponentType<{ record: SystemRecord }> = SystemInPage;

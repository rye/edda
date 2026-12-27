import type { Engine } from "./engine";
import { engineVersion } from "./settings";

export type EngineScript = { Engine: typeof Engine; engineVersion: number };

/** Refuses an engine that this page doesn't fit. */
export async function checked(script: EngineScript): Promise<EngineScript> {
	if (script.engineVersion !== engineVersion) throw new Error("the orrery is newer than this page");
	return script;
}

let loading: Promise<EngineScript> | undefined;

/**
 * The 3D view is a script of its own, which only those who look at a system load.
 * A failed load is tried again the next time.
 */
export function loadEngine(): Promise<EngineScript> {
	loading ??= (process.env.NODE_ENV === "production" ? import(new URL("/next/orrery.js", window.location.origin).href) as Promise<EngineScript> : import("./engine")).then(checked).catch(error => {
		loading = undefined;
		throw error;
	});
	return loading;
}

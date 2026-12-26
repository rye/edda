import type { Engine } from "./engine";

export type EngineScript = { Engine: typeof Engine };

let loading: Promise<EngineScript> | undefined;

/**
 * The 3D view is a script of its own, which only those who look at a system load.
 * A failed load is tried again the next time.
 */
export function loadEngine(): Promise<EngineScript> {
	loading ??= (process.env.NODE_ENV === "production" ? import(new URL("/next/orrery.js", window.location.origin).href) as Promise<EngineScript> : import("./engine")).catch(error => {
		loading = undefined;
		throw error;
	});
	return loading;
}

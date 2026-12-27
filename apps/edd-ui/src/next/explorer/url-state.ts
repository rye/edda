// Explorer view state in URL search parameters ("Interaction model", URL
// state table). `system` stays a decimal string so 64-bit addresses survive.
import { maxDistance, maxPitch, minDistance, minPitch, normalizeYaw, type Camera } from "./camera";

/** What the map shows: `realistic` is the default and is left out of the URL. `potential` draws estimates over it. */
const layers = ["realistic", "density", "age", "potential"] as const;
export type Layer = typeof layers[number];
export interface ViewState {
	camera: Camera;
	/** Stale threshold in months, or null for none. */
	age: number | null;
	layer: Layer;
	/** Selected system address as a decimal string. */
	system: string | null;
}

/** Largest accepted |X|, |Y| or |Z| of the target. */
export const maxCoordinate = 200_000;
export const viewKeys = ["m", "t", "d", "yaw", "pitch", "age", "layer", "system"] as const;
const maxAddress = (1n << 64n) - 1n;

const tenth = (value: number) => {
	const rounded = Math.round(value * 10) / 10;
	return rounded === 0 ? 0 : rounded;
};

/** Rounds the state to the URL's precision: 0.1 ly and 0.1°. */
export function roundViewState(state: ViewState): ViewState {
	const { camera } = state;
	return {
		...state,
		camera: {
			mode: camera.mode,
			target: { x: tenth(camera.target.x), y: tenth(camera.target.y), z: tenth(camera.target.z) },
			distance: Math.min(maxDistance, Math.max(minDistance, tenth(camera.distance))),
			yaw: tenth(normalizeYaw(tenth(camera.yaw))) % 360,
			pitch: tenth(camera.pitch),
		},
	};
}

/**
 * Search values for the router (`stringifySearch`): numbers stay numbers so
 * they are written without quotes; optional values are omitted when unset.
 */
export function encodeViewSearch(state: ViewState): Record<string, string | number> {
	const { camera, age, layer, system } = roundViewState(state);
	const { x, y, z } = camera.target;
	return {
		m: camera.mode, t: `${x},${y},${z}`, d: camera.distance, yaw: camera.yaw, pitch: camera.pitch,
		...age !== null && { age },
		...layer !== "realistic" && { layer },
		...system !== null && { system },
	};
}

export function encodeViewParams(state: ViewState, base?: URLSearchParams) {
	const params = new URLSearchParams(base);
	for (const key of viewKeys) params.delete(key);
	for (const [key, value] of Object.entries(encodeViewSearch(state))) params.set(key, String(value));
	return params;
}

type SearchInput = URLSearchParams | string | Readonly<Record<string, unknown>>;

function readSearch(search: SearchInput) {
	const values = new Map<string, string>();
	if (typeof search === "string" || search instanceof URLSearchParams) {
		const params = typeof search === "string" ? new URLSearchParams(search) : search;
		for (const key of viewKeys) {
			const value = params.get(key);
			if (value !== null) values.set(key, value);
		}
	} else for (const key of viewKeys) {
		const value = search[key];
		if (typeof value === "string" || typeof value === "number") values.set(key, String(value));
		else if (value !== undefined) values.set(key, "\u0000");
	}
	return values;
}

const numberPattern = /^-?\d+(\.\d+)?$/;
const parseNumber = (text: string | undefined) => text !== undefined && numberPattern.test(text.trim()) ? Number(text) : undefined;

export function validAddress(text: string) {
	return /^[1-9]\d{0,19}$/.test(text) && BigInt(text) <= maxAddress;
}

/**
 * Reads view state from search parameters (a query string, `URLSearchParams`
 * or the router's parsed search object). Unknown or out-of-range values fall
 * back to `defaults`; `rewrite` is true when the URL differs from the
 * canonical encoding of the result and should be replaced.
 */
export function decodeViewState(search: SearchInput, defaults: ViewState, ageMonths?: readonly number[]): { state: ViewState; rewrite: boolean } {
	const values = readSearch(search);
	const base = roundViewState(defaults);
	const camera = { ...base.camera, target: { ...base.camera.target } };
	const mode = values.get("m");
	if (mode === "2d" || mode === "3d") camera.mode = mode;
	const target = values.get("t")?.split(",").map(part => parseNumber(part));
	if (target?.length === 3 && target.every(value => value !== undefined && Math.abs(value) <= maxCoordinate)) {
		const [x, y, z] = target as number[];
		camera.target = { x, y, z };
	}
	const distance = parseNumber(values.get("d"));
	if (distance !== undefined && distance >= minDistance && distance <= maxDistance) camera.distance = distance;
	const yaw = parseNumber(values.get("yaw"));
	if (yaw !== undefined && Math.abs(yaw) <= 360) camera.yaw = yaw;
	const pitch = parseNumber(values.get("pitch"));
	if (pitch !== undefined && Math.abs(pitch) >= minPitch && Math.abs(pitch) <= maxPitch) camera.pitch = pitch;
	const ageText = values.get("age");
	const age = ageText !== undefined && /^\d{1,4}$/.test(ageText) ? Number(ageText) : undefined;
	const layerText = values.get("layer");
	const systemText = values.get("system");
	const state = roundViewState({
		camera,
		age: age !== undefined && age > 0 && (!ageMonths || ageMonths.includes(age)) ? age : base.age,
		layer: layers.find(layer => layer === layerText) ?? base.layer,
		system: systemText !== undefined && validAddress(systemText) ? systemText : base.system,
	});
	const canonical = encodeViewSearch(state);
	// Missing parameters keep their defaults without a rewrite; present ones must be canonical.
	const rewrite = viewKeys.some(key => {
		const present = values.get(key);
		return present !== undefined && String(canonical[key]) !== present;
	});
	return { state, rewrite };
}

/** True when two states encode to the same URL. */
export function sameView(a: ViewState, b: ViewState) {
	const left = encodeViewSearch(a), right = encodeViewSearch(b);
	return viewKeys.every(key => left[key] === right[key]);
}

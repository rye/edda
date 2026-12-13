import { useContext, useEffect, useState } from "react";
import { maxDensityCells, maxDensitySpanLy, minDensityCellLy } from "../density-limits";
import { sessionContext } from "./access";
import { gridExtent, type geometry } from "./density-map";
import { readJson, ReaderRefused, type DensityGrid, type Feed } from "./feeds";

interface FineDensity extends Feed {
	grid?: DensityGrid;
	age_reference?: string;
}

export type FineStatus = "loading" | "live" | "busy" | "unavailable";

// Requests snap to blocks of fine cells so small pans reuse the same box.
const tileCells = 16;
const busyRetries = 4;

/**
 * Choose the finest live grid that nests inside the snapshot cells and covers
 * the visible part of the snapshot grid. Fine cells halve the snapshot cell
 * until the request reaches the feed's cell, span or minimum-size limits.
 */
export function fineRequest(g: ReturnType<typeof geometry>, map: DensityGrid) {
	const { cell, west, south, east, north } = gridExtent(map);
	const southwest = g.toLy({ x: 0, y: g.size });
	const northeast = g.toLy({ x: g.size, y: 0 });
	const left = Math.max(west, southwest.x);
	const right = Math.min(east, northeast.x);
	const bottom = Math.max(south, southwest.z);
	const top = Math.min(north, northeast.z);
	if (!(cell > 0) || left >= right || bottom >= top) return;
	let chosen: { x0: number; z0: number; x1: number; z1: number; cells: number; cell: number } | undefined;
	for (let fine = cell / 2; fine >= minDensityCellLy; fine /= 2) {
		const tile = fine * tileCells;
		const snap = (value: number, origin: number, round: (n: number) => number) => origin + round((value - origin) / tile) * tile;
		const x0 = snap(left, west, Math.floor);
		const x1 = snap(right, west, Math.ceil);
		const z0 = snap(bottom, south, Math.floor);
		const z1 = snap(top, south, Math.ceil);
		const cells = Math.round(Math.max(x1 - x0, z1 - z0) / fine);
		if (cells > maxDensityCells || Math.max(x1 - x0, z1 - z0) > maxDensitySpanLy) {
			if (chosen) break;
			continue;
		}
		chosen = { x0, z0, x1, z1, cells, cell: fine };
	}
	if (!chosen) return;
	const { x0, z0, x1, z1, cells } = chosen;
	return new URLSearchParams({
		x0: String(x0), z0: String(z0), x1: String(x1), z1: String(z1), cells: String(cells), populated: "false",
	}).toString();
}

type Loaded = { query: string; revision: number; token?: string; feed: FineDensity };

export function useFineDensity(g: ReturnType<typeof geometry>, map: DensityGrid, enabled: boolean) {
	const { token, revision, onRefused } = useContext(sessionContext);
	const query = enabled ? fineRequest(g, map) : undefined;
	const [result, setResult] = useState<Loaded>();
	// The last available grid stays on screen while the next box loads. Its
	// cells nest inside the snapshot cells, so it remains correctly placed.
	const [shown, setShown] = useState<Loaded>();
	useEffect(() => {
		if (!query) return;
		const controller = new AbortController();
		let timer: ReturnType<typeof setTimeout>;
		async function load(attempt: number) {
			try {
				const feed = await readJson<FineDensity>(`/v1/dashboard/galaxy/density?${query}`, controller.signal, token);
				if (controller.signal.aborted) return;
				if (feed.status === "busy" && attempt < busyRetries) {
					timer = setTimeout(() => void load(attempt + 1), 300 * (attempt + 1));
					return;
				}
				const loaded = { query: query!, revision, token, feed };
				setResult(loaded);
				if (feed.status === "available" && feed.grid) setShown(loaded);
				else if (feed.status !== "busy") setShown(undefined);
			} catch (error) {
				if (controller.signal.aborted) return;
				setResult({ query: query!, revision, token, feed: { status: "unavailable" } });
				setShown(undefined);
				if (error instanceof ReaderRefused) onRefused?.();
			}
		}
		timer = setTimeout(() => void load(0), 200);
		return () => {
			clearTimeout(timer);
			controller.abort();
		};
	}, [query, revision, token, onRefused]);
	if (!query) return { status: undefined, feed: undefined };
	const current = (loaded?: Loaded) => loaded && loaded.revision === revision && loaded.token === token;
	const feed = current(shown) ? shown!.feed : undefined;
	const latest = current(result) && result!.query === query ? result!.feed.status : undefined;
	const status: FineStatus = latest === "available" ? "live" : latest === "busy" ? "busy" :
		latest === undefined ? "loading" : "unavailable";
	return { status, feed };
}

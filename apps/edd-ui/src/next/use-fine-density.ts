import { useContext, useEffect, useRef, useState } from "react";
import { sessionContext } from "./access";
import { gridExtent, type geometry } from "./density-map";
import { TileCache } from "./explorer/tile-cache";
import { explorerFeedPath, tileFetcher } from "./explorer/tile-fetch";
import { cellEdge, parseExplorerFeed, type Manifest } from "./explorer/tile-format";
import { loadGrid, type CellBox } from "./explorer/tile-grid";
import { readJson, ReaderRefused, type DensityGrid, type Revision } from "./feeds";

export const maxFineCells = 256;
export const minFineCellLy = 1;

export type FineStatus = "loading" | "shown" | "unavailable";

// Boxes snap to blocks of fine cells so small pans reuse the same box.
const blockCells = 16;
const retries = 4;

export interface FineBox { x0: number; z0: number; width: number; height: number; cell: number }

/**
 * Choose the finest grid that nests inside the snapshot cells and covers the
 * visible part of the snapshot grid. Fine cells halve the snapshot cell until
 * the box reaches the limit of cells or the minimum size of a cell.
 */
export function fineBox(g: ReturnType<typeof geometry>, map: DensityGrid): FineBox | undefined {
	const { cell, west, south, east, north } = gridExtent(map);
	const southwest = g.toLy({ x: 0, y: g.size });
	const northeast = g.toLy({ x: g.size, y: 0 });
	const left = Math.max(west, southwest.x);
	const right = Math.min(east, northeast.x);
	const bottom = Math.max(south, southwest.z);
	const top = Math.min(north, northeast.z);
	if (!(cell > 0) || left >= right || bottom >= top) return;
	let chosen: FineBox | undefined;
	for (let fine = cell / 2; fine >= minFineCellLy; fine /= 2) {
		const block = fine * blockCells;
		const snap = (value: number, origin: number, round: (n: number) => number) => origin + round((value - origin) / block) * block;
		const x0 = snap(left, west, Math.floor);
		const z0 = snap(bottom, south, Math.floor);
		const width = Math.round((snap(right, west, Math.ceil) - x0) / fine);
		const height = Math.round((snap(top, south, Math.ceil) - z0) / fine);
		if (Math.max(width, height) > maxFineCells) break;
		chosen = { x0, z0, width, height, cell: fine };
	}
	return chosen;
}

/** The box in cells of the tiles, or undefined if the tiles have no such cells. */
export function tileBox(manifest: Manifest, { x0, z0, width, height, cell }: FineBox): CellBox | undefined {
	const level = Math.log2(cellEdge(manifest, 0) / cell);
	const x = (x0 - manifest.root.x0) / cell;
	const z = (z0 - manifest.root.z0) / cell;
	return [level, x, z].every(Number.isInteger) && level >= 0 && level <= manifest.maxLevel ? { level, x, z, width, height } : undefined;
}

type Loaded = { key: string; revision: Revision; token?: string; grid?: DensityGrid };

/** Finer cells than the snapshot has, from the stored tiles of the explorer. */
export function useFineDensity(g: ReturnType<typeof geometry>, map: DensityGrid, enabled: boolean) {
	const { token, revision, onRefused } = useContext(sessionContext);
	const box = enabled ? fineBox(g, map) : undefined;
	const key = box && JSON.stringify(box);
	const [result, setResult] = useState<Loaded>();
	// The last grid stays on screen while the next box loads. Its cells nest
	// inside the snapshot cells, so it remains correctly placed.
	const [shown, setShown] = useState<Loaded>();
	const refused = useRef(onRefused);
	refused.current = onRefused;
	const tiles = useRef<{ cache: TileCache; token?: string; revision: Revision }>(undefined);
	useEffect(() => () => {
		tiles.current?.cache.dispose();
		tiles.current = undefined;
	}, []);
	useEffect(() => {
		if (!key) return;
		const controller = new AbortController();
		const { signal } = controller;
		let timer: ReturnType<typeof setTimeout>;
		async function read() {
			const feed = parseExplorerFeed(await readJson<unknown>(explorerFeedPath, signal, token));
			signal.throwIfAborted();
			const wanted = feed.status === "available" && tileBox(feed.manifest, JSON.parse(key!));
			if (feed.status !== "available" || !wanted) return;
			const held = tiles.current;
			if (held?.cache.generation !== feed.generation || held.cache.format !== feed.format || held.token !== token || held.revision !== revision) {
				held?.cache.dispose();
				tiles.current = { cache: new TileCache(feed.generation, feed.format, tileFetcher(token, () => refused.current?.())), token, revision };
			}
			const { cache } = tiles.current!;
			return loadGrid(feed.manifest, wanted, name => cache.load(name), signal);
		}
		async function load(attempt: number) {
			let grid: DensityGrid | undefined;
			try {
				grid = await read();
			} catch (error) {
				if (signal.aborted) return;
				if (error instanceof ReaderRefused) refused.current?.();
				else if (attempt < retries) {
					// The server can be busy, and tiles that arrived are kept.
					timer = setTimeout(() => void load(attempt + 1), 300 * (attempt + 1));
					return;
				}
			}
			if (signal.aborted) return;
			const loaded = { key: key!, revision, token, grid };
			setResult(loaded);
			setShown(grid && loaded);
		}
		timer = setTimeout(() => void load(0), 200);
		return () => {
			clearTimeout(timer);
			controller.abort();
		};
	}, [key, revision, token]);
	if (!key) return { status: undefined, grid: undefined };
	const current = (loaded?: Loaded) => loaded && loaded.revision === revision && loaded.token === token;
	const latest = current(result) && result!.key === key ? result : undefined;
	const status: FineStatus = !latest ? "loading" : latest.grid ? "shown" : "unavailable";
	return { status, grid: current(shown) ? shown!.grid : undefined };
}

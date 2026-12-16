// A rectangle of cells, read from the tiles that cover it. DOM-free.
import type { DensityGrid } from "../feeds";
import { tileConcurrency } from "./tile-cache";
import {
	aggregateBuckets, cellEdge, childId, gridSize, tileKey, unknownBucket, unknownDay,
	type LeafTile, type Manifest, type Tile, type TileId,
} from "./tile-format";

/** Cells of the tiles at `level`, counted from the southwest corner of the map. */
export interface CellBox { level: number; x: number; z: number; width: number; height: number }

type Counts = { systems: number; populated: number; ages: number[] };

/**
 * Reads a box from the root down, because a tile that has few systems has no
 * children and stands for every level below it. `load` resolves one tile and
 * keeps it, so moving the box reads only what is new.
 */
export async function loadGrid(manifest: Manifest, box: CellBox, load: (key: string) => Promise<Tile | "absent">,
	signal?: AbortSignal): Promise<DensityGrid> {
	const cells = new Map<number, Counts>();
	const overlaps = ({ level, x, z }: TileId) => {
		const size = gridSize * 2 ** (box.level - level);
		return x * size < box.x + box.width && (x + 1) * size > box.x && z * size < box.z + box.height && (z + 1) * size > box.z;
	};
	const count = (x: number, z: number) => {
		const column = x - box.x, row = z - box.z;
		if (column < 0 || row < 0 || column >= box.width || row >= box.height) return;
		const key = row * box.width + column;
		let counts = cells.get(key);
		if (!counts) cells.set(key, counts = { systems: 0, populated: 0, ages: Array(aggregateBuckets).fill(0) });
		return counts;
	};
	let wanted: TileId[] = [{ level: 0, x: 0, z: 0 }];
	while (wanted.length) {
		const next: TileId[] = [];
		for (let from = 0; from < wanted.length; from += tileConcurrency) {
			const tiles = await Promise.all(wanted.slice(from, from + tileConcurrency).map(id => load(tileKey(id))));
			signal?.throwIfAborted();
			for (const tile of tiles) {
				// The walk asks only for tiles that their parent lists.
				if (tile === "absent") throw new Error("The generation was replaced.");
				if (tile.kind === "leaf") addLeaf(manifest, box.level, tile, count);
				else if (tile.level < box.level) {
					for (let i = 0; i < 4; i++) {
						const child = childId(tile, i);
						if (tile.childMask & 1 << i && overlaps(child)) next.push(child);
					}
				} else {
					for (let i = 0; i < tile.count; i++) {
						const counts = count(tile.x * gridSize + tile.cells[i] % gridSize, tile.z * gridSize + (tile.cells[i] >> 6));
						if (!counts) continue;
						counts.systems = tile.counts[i];
						counts.populated = tile.populated[i];
						for (let b = 0; b < aggregateBuckets; b++) counts.ages[b] = tile.ages[b * tile.count + i];
					}
				}
			}
		}
		wanted = next;
	}
	const edge = cellEdge(manifest, box.level);
	return {
		cell_ly: edge, origin_x: manifest.root.x0 + box.x * edge, origin_z: manifest.root.z0 + box.z * edge,
		width: box.width, height: box.height,
		cells: [...cells].sort(([a], [b]) => a - b)
			.map(([key, { systems, populated, ages }]) => [key % box.width, Math.floor(key / box.width), systems, populated, ages]),
	};
}

function addLeaf(manifest: Manifest, level: number, tile: LeafTile, count: (x: number, z: number) => Counts | undefined) {
	const edge = cellEdge(manifest, level);
	for (let i = 0; i < tile.count; i++) {
		const counts = count(Math.floor((tile.positions[3 * i] - manifest.root.x0) / edge),
			Math.floor((tile.positions[3 * i + 2] - manifest.root.z0) / edge));
		if (!counts) continue;
		counts.systems++;
		if (tile.systemFlags[i] & 2) counts.populated++;
		const day = tile.seenDays[i];
		counts.ages[day === unknownDay ? unknownBucket : manifest.ageEdgeDays.filter(edge => day < edge).length]++;
	}
}

// CPU renderer ("Renderer"): a continuous density cloud with resolved
// systems drawn over it as stars. Every drawn item, a leaf system or an
// aggregate cell, is splatted with a footprint that matches the screen area
// it stands for, so neighboring levels of detail show the same surface
// brightness. Pure functions over caller-owned buffers; hot loops allocate
// nothing.
import { DistantLight } from "./sky";
import { drawFadeFrom, localFieldLy, projection, unproject, type Camera, type Projection, type ScreenPoint, type Vec3, type Viewport } from "./camera";
import { ageValue, cellAt, cellCenter, cellQuadrant, layerFromAggregate, staleCount, unknownCount, unscannedCounts, type AgeThreshold, type CellLayer } from "./layers";
import { bandBlock, type BandWindow } from "./band-window";
import type { DrawTile } from "./select";
import { bands, dayMs, heightEdges, tileEdge, unknownDay, type LeafTile, type Manifest } from "./tile-format";
import type { StellarLight } from "./stellar";
import { withoutScan } from "./unscanned";
import type { Layer } from "./url-state";

export type FrameSource =
	| { kind: "cells"; key: string; layer: CellLayer; hidden: number; profile?: BandProfile }
	| { kind: "points"; key: string; detail?: number; tile: LeafTile; edgeLy: number; centerX: number; centerZ: number; dayEpochMs: number; edgeDays: readonly number[] };

/**
 * What the map shows. `realistic`: systems as stars on a dark ground, with
 * a faint haze where they are too many to tell apart. In the others
 * brightness is the density of systems and the hue is a reading of it:
 * `density`: one hue. `age`: how long ago systems were last seen.
 * `stale`: the share of systems older than the threshold. `potential`: the
 * systems without a scan on file, by their number and their share.
 */
export type FrameMode = "realistic" | "density" | "age" | "stale" | "potential";
/** Modes that draw one channel: the number of systems. */
const plain = (mode: FrameMode) => mode === "density" || mode === "realistic";
export interface FrameStyle {
	layer: Layer;
	threshold: AgeThreshold | null;
	lights?: ReadonlyMap<bigint, StellarLight>;
	/** Aggregate heights are clamped to this range (the manifest's). */
	yRange?: { min: number; max: number };
}

/** A threshold selects the stale share whatever the layer; without one the layer decides. */
export const frameMode = ({ layer, threshold }: Pick<FrameStyle, "layer" | "threshold">): FrameMode =>
	threshold ? "stale" : layer;

interface BandProfile {
	bandWindow?: BandWindow;
	counts: Uint32Array;
	/** The part of `counts` without a scan on file. */
	unscanned?: Uint32Array;
	capacity: number;
	mergeLy: number;
	range: Manifest["y"];
}

/** Draw sources for a selection, in selection order. */
export function frameSources(manifest: Manifest, draws: readonly DrawTile[]): FrameSource[] {
	return draws.map(({ key, tile, hidden, detail, mergeLy, bandWindow, points }) => {
		if (tile.kind === "aggregate") return {
			kind: "cells", key, layer: layerFromAggregate(manifest, tile), hidden,
			profile: tile.heights && mergeLy !== undefined ? { bandWindow, counts: tile.heights, unscanned: tile.unscanned, capacity: points, mergeLy, range: manifest.y } : undefined,
		};
		const edgeLy = tileEdge(manifest, tile.level);
		return {
			kind: "points", key, tile, detail, edgeLy, dayEpochMs: manifest.dayEpochMs, edgeDays: manifest.ageEdgeDays,
			centerX: manifest.root.x0 + (tile.x + 0.5) * edgeLy, centerZ: manifest.root.z0 + (tile.z + 0.5) * edgeLy,
		};
	});
}

export const gridSource = (layer: CellLayer): FrameSource => ({ kind: "cells", key: layer.key, layer, hidden: 0 });

/**
 * World items with their weights: one per leaf system and one per visible
 * aggregate cell or merged band. Channels are
 * density `[systems]`, age `[systems, known, known × age]`, stale
 * `[systems, known, stale]` and potential `[systems, systems, unscanned]`.
 */
export interface Frame {
	mode: FrameMode;
	measured: boolean;
	/** Changes when this reusable buffer is rebuilt. */
	revision: number;
	/** Classified leaf stars, keyed by frame index. */
	lights: Map<number, StellarLight>;
	channels: number;
	count: number;
	/** How many of the items are aggregate cells. */
	cells: number;
	x: Float32Array;
	y: Float32Array;
	z: Float32Array;
	/** Edge in light years of the item's cell: an aggregate cell, or a leaf system's cell of the leaf's crowding grid. */
	size: Float32Array;
	/** Systems in that cell, and the standard deviation of their heights. */
	crowd: Float32Array;
	spread: Float32Array;

	c0: Float32Array;
	c1: Float32Array;
	c2: Float32Array;
	/** Leaf record or cell record index of each item. */
	record: Int32Array;
	sources: FrameSource[];
	/** Item range `[start[s], end[s])` of source `s`. */
	start: Int32Array;
	end: Int32Array;
	/** Per-source seed for the star crossfade and height samples. */
	seeds: Uint32Array;
	minY: number;
	maxY: number;
}

export function createFrame(): Frame {
	return {
		mode: "density", measured: false, revision: 0, lights: new Map(), channels: 1, count: 0, cells: 0, sources: [], minY: -Infinity, maxY: Infinity,
		x: new Float32Array(0), y: new Float32Array(0), z: new Float32Array(0), spread: new Float32Array(0), size: new Float32Array(0), crowd: new Float32Array(0),
		c0: new Float32Array(0), c1: new Float32Array(0), c2: new Float32Array(0),
		record: new Int32Array(0), start: new Int32Array(0), end: new Int32Array(0), seeds: new Uint32Array(0),
	};
}

function grow(frame: Frame, capacity: number) {
	if (frame.x.length >= capacity) return;
	const size = Math.max(capacity, frame.x.length * 2, 1024);
	frame.x = new Float32Array(size);
	frame.y = new Float32Array(size);
	frame.z = new Float32Array(size);
	frame.spread = new Float32Array(size);
	frame.size = new Float32Array(size);
	frame.crowd = new Float32Array(size);
	frame.c0 = new Float32Array(size);
	frame.c1 = new Float32Array(size);
	frame.c2 = new Float32Array(size);
	frame.record = new Int32Array(size);
}

/** FNV-1a of a string, for per-source seeds. */
function hashKey(key: string) {
	let hash = 0x811c9dc5;
	for (let i = 0; i < key.length; i++) hash = Math.imul(hash ^ key.charCodeAt(i), 0x01000193);
	return hash >>> 0;
}

/** Stateless 32-bit mix → [0, 1). */
function unit(seed: number) {
	let t = seed >>> 0;
	t = Math.imul(t ^ (t >>> 16), 0x7feb352d);
	t = Math.imul(t ^ (t >>> 15), 0x846ca68b);
	return ((t ^ (t >>> 16)) >>> 0) / 4294967296;
}

/** Cells per side of the grid that measures how crowded each part of a leaf is; a cell matches one cell of the leaf's parent. */
export const leafGrid = 32;
const leafCrowds = new WeakMap<LeafTile, { count: Float32Array; spread: Float32Array }>();
const cellCrowds = new WeakMap<CellLayer, Float32Array>();
const hazeSpreads = new WeakMap<CellLayer, Float32Array>();

/** Mean of a grid over each cell's 3 × 3 neighborhood, counting only cells inside the grid. */
function smoothGrid(values: Float32Array | Float64Array, width: number, height: number) {
	const out = new Float32Array(values.length);
	for (let cz = 0; cz < height; cz++) for (let cx = 0; cx < width; cx++) {
		let sum = 0, cells = 0;
		for (let dz = -1; dz <= 1; dz++) {
			const z = cz + dz;
			if (z < 0 || z >= height) continue;
			for (let dx = -1; dx <= 1; dx++) {
				const x = cx + dx;
				if (x < 0 || x >= width) continue;
				sum += values[z * width + x];
				cells++;
			}
		}
		out[cz * width + cx] = sum / cells;
	}
	return out;
}

/**
 * Systems per cell around each record of a cell layer: the mean over the
 * cell's 3 × 3 neighborhood, so the chance counts of single cells do not
 * show as a patchwork where the cloud gives way to stars.
 */
export function cellCrowding(layer: CellLayer) {
	let crowd = cellCrowds.get(layer);
	if (crowd) return crowd;
	const grid = new Float64Array(layer.width * layer.height);
	for (let i = 0; i < layer.count; i++) grid[layer.cellZ[i] * layer.width + layer.cellX[i]] = layer.systems[i];
	const smoothed = smoothGrid(grid, layer.width, layer.height);
	crowd = new Float32Array(layer.count);
	for (let i = 0; i < layer.count; i++) crowd[i] = smoothed[layer.cellZ[i] * layer.width + layer.cellX[i]];
	cellCrowds.set(layer, crowd);
	return crowd;
}

// An isolated large deviation paints a needle far above the surrounding
// disk. Limit only the reconstructed haze to 125% of the local mean
// deviation. Empty cells have no observation, so exclude them from the mean.
function hazeSpread(layer: CellLayer) {
	let spread = hazeSpreads.get(layer);
	if (spread) return spread;
	const { width, height, count, cellX, cellZ, stdY } = layer;
	const heights = new Float32Array(width * height), occupied = new Float32Array(width * height);
	for (let i = 0; i < count; i++) {
		const j = cellZ[i] * width + cellX[i];
		heights[j] = stdY[i];
		occupied[j] = 1;
	}
	const sums = smoothGrid(heights, width, height), counts = smoothGrid(occupied, width, height);
	spread = new Float32Array(count);
	for (let i = 0; i < count; i++) {
		const j = cellZ[i] * width + cellX[i];
		spread[i] = Math.min(stdY[i], 1.25 * sums[j] / counts[j]);
	}
	hazeSpreads.set(layer, spread);
	return spread;
}

/**
 * For each leaf system, the systems per cell around it in a 32 × 32 grid
 * over the tile (smoothed like `cellCrowding` and interpolated between
 * cell centers) and the deviation of the heights in the same 3 × 3
 * neighborhood. An aggregate cell carries the same two numbers, so both
 * kinds of tile resolve into stars at the same density on screen.
 */
export function leafCrowding(tile: LeafTile, edgeLy: number, centerX: number, centerZ: number) {
	let crowd = leafCrowds.get(tile);
	if (crowd) return crowd;
	const cells = leafGrid * leafGrid;
	const counts = new Float32Array(cells), sums = new Float64Array(cells), squares = new Float64Array(cells);
	const scale = leafGrid / edgeLy, minX = centerX - edgeLy / 2, minZ = centerZ - edgeLy / 2;
	const clampCell = (value: number) => Math.max(0, Math.min(leafGrid - 1, value));
	for (let i = 0; i < tile.count; i++) {
		const c = clampCell(Math.floor((tile.positions[3 * i + 2] - minZ) * scale)) * leafGrid + clampCell(Math.floor((tile.positions[3 * i] - minX) * scale));
		const height = tile.positions[3 * i + 1];
		counts[c]++;
		sums[c] += height;
		squares[c] += height * height;
	}
	const smoothed = smoothGrid(counts, leafGrid, leafGrid);
	// Means over the same neighborhoods, so the common divisor cancels in the deviation.
	const heights = smoothGrid(sums, leafGrid, leafGrid), squared = smoothGrid(squares, leafGrid, leafGrid);
	crowd = { count: new Float32Array(tile.count), spread: new Float32Array(tile.count) };
	for (let i = 0; i < tile.count; i++) {
		const u = (tile.positions[3 * i] - minX) * scale - 0.5, v = (tile.positions[3 * i + 2] - minZ) * scale - 0.5;
		const x0 = clampCell(Math.floor(u)), z0 = clampCell(Math.floor(v));
		const x1 = clampCell(x0 + 1), z1 = clampCell(z0 + 1);
		const fu = Math.max(0, Math.min(1, u - x0)), fv = Math.max(0, Math.min(1, v - z0));
		crowd.count[i] = Math.max(1 / 9, (smoothed[z0 * leafGrid + x0] * (1 - fu) + smoothed[z0 * leafGrid + x1] * fu) * (1 - fv)
			+ (smoothed[z1 * leafGrid + x0] * (1 - fu) + smoothed[z1 * leafGrid + x1] * fu) * fv);
		const c = clampCell(Math.floor(v + 0.5)) * leafGrid + clampCell(Math.floor(u + 0.5));
		const mean = heights[c] / smoothed[c];
		crowd.spread[i] = Math.sqrt(Math.max(0, squared[c] / smoothed[c] - mean * mean));
	}
	leafCrowds.set(tile, crowd);
	return crowd;
}

// Camera movement often changes only one tile. Reuse the age classification
// of the others, keeping at most one threshold per immutable cell layer.
const cellWeights = new WeakMap<CellLayer, { older?: readonly number[]; sums: Float32Array }>();
function cellAgeWeights(layer: CellLayer, threshold: AgeThreshold | null) {
	const cached = cellWeights.get(layer);
	if (cached && cached.older === threshold?.older) return cached.sums;
	const sums = new Float32Array(layer.count);
	for (let i = 0; i < layer.count; i++) {
		const known = layer.systems[i] - unknownCount(layer, i);
		if (known) sums[i] = threshold ? staleCount(layer, i, threshold) : known * ageValue(layer, i);
	}
	cellWeights.set(layer, { older: threshold?.older, sums });
	return sums;
}

// Leaf days are unsigned 16-bit values. A small lookup per manifest avoids
// scanning its descending UTC day boundaries for every uploaded star.
const ageByDay = new WeakMap<readonly number[], Float32Array>();
function leafAgeWeights(edges: readonly number[]) {
	const cached = ageByDay.get(edges);
	if (cached) return cached;
	const values = new Float32Array(unknownDay);
	let end = unknownDay;
	for (let bucket = 0; bucket < edges.length; bucket++) {
		const start = Math.max(0, Math.min(end, edges[bucket]));
		values.fill(bucket / edges.length, start, end);
		end = start;
	}
	values.fill(1, 0, end);
	ageByDay.set(edges, values);
	return values;
}

/** Emit a single sample per occupied interval, merging adjacent intervals
 * only while the whole group projects below one pixel. Accumulate moments
 * before rounding to the frame buffers. A single occupied band already
 * has an exact mean and deviation in the shared summary. */
function appendBands(frame: Frame, n: number, layer: CellLayer, profile: BandProfile, crowd: Float32Array, hidden: number, potential: boolean) {
	const { range, counts, unscanned, mergeLy } = profile;
	const totals = potential ? unscannedCounts(layer) : undefined;
	const centers = new Float64Array(bands), variances = new Float64Array(bands);
	for (let b = 0; b < bands; b++) {
		const low = Math.max(range.min, heightEdges[b - 1] ?? range.min);
		const high = Math.min(range.max, heightEdges[b] ?? range.max);
		centers[b] = (low + high) / 2;
		variances[b] = (high - low) ** 2 / 12;
	}
	const size = layer.cellLy;
	for (let i = 0; i < layer.count; i++) {
		if (hidden & 1 << cellQuadrant(layer, i)) continue;
		const base = bands * i;
		const block = bandBlock(layer.cellX[i], layer.cellZ[i]);
		const end = profile.bandWindow?.end[block] ?? bands;
		for (let b = profile.bandWindow?.first[block] ?? 0; b < end;) {
			if (!counts[base + b]) { b++; continue; }
			const first = b;
			let weight = 0, sum = 0, square = 0;
			do {
				const count = counts[base + b], y = centers[b];
				weight += count;
				sum += count * y;
				square += count * (variances[b] + y * y);
				b++;
			} while (b < end && counts[base + b] && centers[b] - centers[first] < mergeLy);
			const single = b === first + 1 && weight === layer.systems[i];
			frame.x[n] = layer.originX + (layer.cellX[i] + 0.5) * size;
			frame.z[n] = layer.originZ + (layer.cellZ[i] + 0.5) * size;
			frame.y[n] = single ? layer.meanY[i] : sum / weight;
			frame.spread[n] = single ? layer.stdY[i] : Math.sqrt(Math.max(0, square / weight - (sum / weight) ** 2));
			frame.size[n] = size;
			frame.crowd[n] = crowd[i];
			frame.record[n] = i;
			if (totals) {
				let without = 0;
				if (unscanned) for (let at = first; at < b; at++) without += unscanned[base + at];
				frame.c1[n] = weight;
				// Older tiles have only a number for the whole cell. Spread it over the heights of its systems.
				frame.c2[n] = unscanned ? without : weight * totals[i] / layer.systems[i];
			}
			frame.c0[n++] = weight;
		}
	}
	return n;
}

/** Fills `frame` from sources. Cells in hidden quadrants are skipped. */
export function buildFrame(frame: Frame, sources: readonly FrameSource[], style: FrameStyle): Frame {
	const mode = frameMode(style);
	frame.revision++;
	const potential = mode === "potential";
	frame.measured = (mode === "realistic" || potential) && sources.some(source => source.kind === "cells" && source.profile);
	frame.lights.clear();
	const threshold = style.threshold;
	let total = 0;
	for (const source of sources) {
		if (source.kind === "points") total += source.tile.count;
		else if (frame.measured && source.profile) total += source.profile.capacity;
		else if (!source.hidden) total += source.layer.count;
		else for (let i = 0; i < source.layer.count; i++) if (!(source.hidden & 1 << cellQuadrant(source.layer, i))) total++;
	}
	grow(frame, total);
	if (frame.start.length < sources.length) {
		frame.start = new Int32Array(sources.length);
		frame.end = new Int32Array(sources.length);
		frame.seeds = new Uint32Array(sources.length);
	}
	const { x, y, z, spread, size: sizes, crowd, c0, c1, c2, record } = frame;
	let n = 0, cellItems = 0;
	sources.forEach((source, s) => {
		frame.start[s] = n;
		frame.seeds[s] = hashKey(source.key);
		if (source.kind === "points") {
			const { tile, dayEpochMs, edgeDays } = source;
			const edgeDay = threshold ? Math.ceil((threshold.edgeMs - dayEpochMs) / dayMs) : 0;
			const ageWeights = mode === "age" ? leafAgeWeights(edgeDays) : undefined;
			const positions = tile.positions, days = tile.seenDays;
			const crowding = leafCrowding(tile, source.edgeLy, source.centerX, source.centerZ);
			const cellLy = source.edgeLy / leafGrid;
			// A bounded set of nearby stars against sorted u64 addresses. Avoid
			// converting every address in every visible tile on a camera move.
			if (mode === "realistic" && style.lights) for (const [address, light] of style.lights) {
				let low = 0, high = tile.count;
				while (low < high) {
					const mid = (low + high) >>> 1;
					if (tile.addresses[mid] < address) low = mid + 1;
					else high = mid;
				}
				if (tile.addresses[low] === address) frame.lights.set(n + low, light);
			}
			for (let i = 0; i < tile.count; i++, n++) {
				sizes[n] = cellLy;
				crowd[n] = crowding.count[i];
				spread[n] = crowding.spread[i];
				x[n] = positions[3 * i];
				y[n] = positions[3 * i + 1];
				z[n] = positions[3 * i + 2];
				record[n] = i;
				c0[n] = 1;
				if (plain(mode)) continue;
				if (potential) {
					c1[n] = 1;
					c2[n] = Number(withoutScan(tile, i));
					continue;
				}
				const day = days[i];
				if (day === unknownDay) c1[n] = c2[n] = 0;
				else {
					c1[n] = 1;
					c2[n] = ageWeights ? ageWeights[day] : day < edgeDay ? 1 : 0;
				}
			}
		} else if (frame.measured && source.profile) {
			n = appendBands(frame, n, source.layer, source.profile, cellCrowding(source.layer), source.hidden, potential);
		} else {
			const { layer, hidden } = source;
			const size = layer.cellLy;
			const crowding = cellCrowding(layer);
			const deviations = mode === "realistic" ? hazeSpread(layer) : layer.stdY;
			const weights = plain(mode) ? undefined : potential ? unscannedCounts(layer) : cellAgeWeights(layer, threshold);
			for (let i = 0; i < layer.count; i++) {
				if (hidden && hidden & 1 << cellQuadrant(layer, i)) continue;
				const systems = layer.systems[i];
				x[n] = layer.originX + (layer.cellX[i] + 0.5) * size;
				y[n] = layer.meanY[i];
				z[n] = layer.originZ + (layer.cellZ[i] + 0.5) * size;
				spread[n] = deviations[i];
				sizes[n] = size;
				crowd[n] = crowding[i];
				record[n] = i;
				c0[n] = systems;
				if (weights) {
					c1[n] = potential ? systems : systems - unknownCount(layer, i);
					c2[n] = weights[i];
				}
				n++;
			}
		}
		frame.end[s] = n;
		if (source.kind === "cells") cellItems += n - frame.start[s];
	});
	frame.cells = cellItems;
	frame.mode = mode;
	frame.channels = plain(mode) ? 1 : 3;
	frame.count = n;
	frame.sources = [...sources];
	frame.minY = style.yRange?.min ?? -Infinity;
	frame.maxY = style.yRange?.max ?? Infinity;
	return frame;
}

// Colors.

export const background = "#050403";
/** Ground of the realistic view. */
export const nightColor = "#07090d";
// Illustrative light as the density haze recedes in Realistic 3D. The
// background depends only on the viewing ray, so tile arrivals cannot
// move it. The additions are in 8-bit RGB at the galactic equator.
export const skyGlow = [22, 25, 38] as const;
export const closeStarRadius = 1.18;
export const closeStarGain = 1.32;
/** Cooler thin regions give way to a warm core. This is a
 * density ramp, independent of the spectral colors of resolved stars. */
export const diskStops = ["#13162a", "#36436a", "#958598", "#efbd95", "#fff1d0"];
/** Opacity of the densest haze. */
export const hazeOpacity = 0.6;
/**
 * A view of the whole galaxy looks through few known systems per square
 * light year, so its haze is lifted: between these distances from the eye
 * to the target, in light years, the haze comes to count each system
 * `hazeGlow[0]` times and to be `hazeGlow[1]` times as opaque.
 */
export const hazeGlowRange = [3000, 40_000] as const;
export const hazeGlow = [8, 1.4] as const;
/** How far the haze of a view at this distance is lifted, 0 to 1; even steps per doubling. */
export const hazeLift = (distance: number) => smooth(Math.log(distance / hazeGlowRange[0]) / Math.log(hazeGlowRange[1] / hazeGlowRange[0]));
/** CSS pixels per pixel of the haze, each way. */
export const hazeCoarsen = 2;
/** Smooth thin regions over several projected spacings, capped in CSS pixels. */
export const flatHazeSpacing = 4;
export const flatHazeMax = 4;
/** Bound the number of seeded samples for an unresolved flat cell. */
export const maxCellStars = 8;
/** One hue for density, dark to light. Wider in lightness than the galaxy page's ramp, so dense regions stand out of the cloud. */
export const densityStops = ["#113a38", "#1a6452", "#2a9577", "#3fd3a8", "#8df3d6"];
/** Sequential ramp for both age readings, newest or none (yellow) to oldest or all (purple); lightness falls along it, so old reports recede. */
export const ageStops = ["#fbd46d", "#f07a4a", "#c9477a", "#8a3fa6", "#4b3a9e"];
/** Share of the known systems without a scan on file, none to all. Its low end is dark, so that a crowded place where most is scanned stays in the background. */
export const shareStops = ["#2b3642", "#2f5a66", "#2f9488", "#8fcf6a", "#f4f58a"];
/** A star without a scan, up close. */
export const unscannedColor = shareStops.at(-1)!;
/** What a scanned system adds to the brightness of the unscanned ones, so that the shape of the galaxy still shows. */
export const scannedLight = 0.03;
export const unknownColor = "#6b7785";
/** A resolved system in the density reading: lighter than the top of the ramp, so points read as points. */
export const starColor = "#ffffff";
/** A resolved system known to be populated, in the density reading. */
export const populatedColor = "#ffb454";

const channelsOf = (hex: string) => [1, 3, 5].map(offset => parseInt(hex.slice(offset, offset + 2), 16));
const pack = (r: number, g: number, b: number) => (r | g << 8 | b << 16 | 0xff << 24) >>> 0;
const [bgR, bgG, bgB] = channelsOf(background);
const [unknownR, unknownG, unknownB] = channelsOf(unknownColor);
const smooth = (t: number) => t <= 0 ? 0 : t >= 1 ? 1 : t * t * (3 - 2 * t);

/** 256-entry packed RGBA ramp. */
export function lookupTable(stops: readonly string[]) {
	const table = new Uint32Array(256);
	const colors = stops.map(channelsOf);
	for (let i = 0; i < 256; i++) {
		const position = i / 255 * (colors.length - 1);
		const left = Math.min(Math.floor(position), colors.length - 2);
		const mix = position - left;
		const [r, g, b] = [0, 1, 2].map(c => Math.round(colors[left][c] + mix * (colors[left + 1][c] - colors[left][c])));
		table[i] = pack(r, g, b);
	}
	return table;
}

/** Exponent applied to the logarithmic tone: above 1 it spends more of the ramp on the denser half of the range. */
export const toneGamma = 1.5;
/** Ramp position of tone `t ∈ [0, 1]`. */
export const tonePosition = (t: number) => t ** toneGamma;
/** Opacity of the cloud over the background at a ramp position: thin regions fade out instead of ending at an edge. */
export const cloudAlpha = (position: number) => smooth(position / 0.1);

const mixPixel = (color: number, alpha: number) => pack(
	Math.round(bgR + ((color & 0xff) - bgR) * alpha), Math.round(bgG + ((color >> 8 & 0xff) - bgG) * alpha),
	Math.round(bgB + ((color >> 16 & 0xff) - bgB) * alpha));

/** Density ramp color and cloud opacity by tone (0–255). */
export const rampTable = (() => {
	const ramp = lookupTable(densityStops);
	return new Uint32Array(256).map((_, i) => ramp[Math.round(255 * tonePosition(i / 255))]);
})();
export const cloudAlphas = new Float32Array(256).map((_, i) => cloudAlpha(tonePosition(i / 255)));
/** Density cloud color by tone (0–255), already faded into the background; entry 0 is the background. */
export const densityTable = new Uint32Array(256).map((_, i) => mixPixel(rampTable[i], cloudAlphas[i]));
/** Opacity of an age hue over the background by tone (0–255): brightness is density here too. */
export const hueAlpha = new Float32Array(256).map((_, i) => {
	const position = tonePosition(i / 255);
	return cloudAlpha(position) * (0.5 + 0.5 * position);
});
const [nightR, nightG, nightB] = channelsOf(nightColor);
export const nightPixel = pack(nightR, nightG, nightB);
/** Haze color and opacity by tone (0–255), and the haze already laid over the night ground. */
function toneRamp(stops: readonly string[]) {
	const ramp = lookupTable(stops);
	return new Uint32Array(256).map((_, i) => ramp[Math.round(255 * tonePosition(i / 255))]);
}
const diskRamp = toneRamp(diskStops);
// Extend midtones in the perspective view. The analytical ramps and
// their density units stay fixed. The legend still spans the same limits.
export const spaceGamma = 0.71;
export const grazing = (pitch: number) => 1 - smooth((Math.abs(pitch) - 35) / 50);
// Let tenuous wisps inside the outline fade before the midtone boost
// makes them opaque. The projected coverage handles the larger silhouette.
export const rimTone = 0.19;
const thinHaze = new Float32Array(256).map((_, i) => smooth(i / (255 * rimTone)));
const liftedTone = new Float32Array(256).map((_, i) => 255 * (i / 255) ** (spaceGamma / toneGamma) - i);
export const hazeAlphas = new Float32Array(256).map((_, i) => hazeOpacity * smooth(tonePosition(i / 255) / 0.15));
const over = (color: number, alpha: number, r: number, g: number, b: number) => pack(
	Math.round(r + ((color & 0xff) - r) * alpha), Math.round(g + ((color >> 8 & 0xff) - g) * alpha), Math.round(b + ((color >> 16 & 0xff) - b) * alpha));
export const diskTable = new Uint32Array(256).map((_, i) => over(diskRamp[i], hazeAlphas[i], nightR, nightG, nightB));
export const ageTable = lookupTable(ageStops);
export const shareTable = lookupTable(shareStops);
export const backgroundPixel = pack(bgR, bgG, bgB);
export const starPixel = pack(...channelsOf(starColor) as [number, number, number]);
export const populatedPixel = pack(...channelsOf(populatedColor) as [number, number, number]);
export const unknownPixel = pack(unknownR, unknownG, unknownB);

// Splatting.

/** Pyramid levels of the cloud: pixels of 1 to 64 cloud pixels. */
export const cloudLevels = 7;
const levelPixels = Array.from({ length: cloudLevels }, (_, level) => 2 ** level);
/** Spare pixels around every pyramid level, so footprints may straddle the edge. */
const pad = 2;
/**
 * Width in CSS pixels of the cloud's kernel. Every aggregate cell is drawn
 * at this one width whatever its level of detail, so the cloud is the same
 * on both sides of a boundary between coarse and fine tiles. Selection
 * refines until cells are no wider than this (`defaultBudgets.cellPx`);
 * wider cells are split into a lattice of samples that are not.
 */
export const cloudKernel = 4;
/** Most samples per side that a cell wider than the kernel is split into, in 2D. */
export const maxCellSplit = 8;
/**
 * Mean spacing between systems, in CSS pixels, over which they come out of
 * the cloud as stars: none below the first, every system above the second.
 */
export const starFade = [3, 10] as const;
/** A longer overlap keeps the disk visible behind emerging 3D stars. */
export const diskStarFade = [3, 14] as const;
/**
 * The cloud dims as its systems come out as stars, over a wider range of
 * spacings than `starFade` so the change is gradual, and never below
 * `cloudFloor` of its opacity: a backdrop that still shows where systems
 * are dense.
 */
export const cloudFade = [3, 20] as const;
export const cloudFloor = 0.06;
/**
 * Systems per square light year, across the line of sight, drawn at the top
 * of the ramp, and how many times thinner the cloud fades into the
 * background. The scale is fixed: a region keeps its brightness at every
 * zoom and wherever the view is pointed.
 */
export const brightDensity = 2;
/** The same for the realistic view's haze, which keeps its gradations where the density reading is long saturated. */
export const hazeBright = 8;
/** A longer sightline needs more headroom. Bound the path length at
 * ten disk thicknesses and use the same exposure for the legend. */
export function hazeLimit(lift: number, pitch: number) {
	const sine = Math.sin(pitch * Math.PI / 180);
	return hazeBright / ((1 + (hazeGlow[0] - 1) * lift) * Math.sqrt(0.01 + 0.99 * sine * sine));
}

// In 3D, treat a neighborhood as an ellipsoid, up to as
// thick as it is wide. A thin sheet still foreshortens with pitch.
export const heightSpan = 2.6;
// Split tall columns into a central Gaussian and a symmetric pair.
// Move up to this share of vertical variance into their separation.
export const splitVariance = 0.88;
export const splitHeight = [1.15, 1.8] as const;
// At most 0.15 cells per axis so the pair doesn't blur thin lanes.
export const splitJitter = 0.3;
export const toneRange = 20_000;
export interface SplatState {
	/** Device pixels. */
	width: number;
	height: number;
	/** Floats per cloud pixel: density and its resolved part, then in hue modes the dated weight and the hue weight. */
	channels: number;
	/** RGBA bytes for `ImageData`. */
	image: Uint8ClampedArray<ArrayBuffer>;
	/** The same bytes as packed little-endian RGBA. */
	pixels: Uint32Array;
	/** Device pixels per cloud pixel: the cloud is kept near CSS resolution. */
	cloudScale: number;
	cloudWidth: number;
	cloudHeight: number;
	/**
	 * Accumulation pyramid, `channels` interleaved floats per pixel. Level `i`
	 * has pixels of `2^i` cloud pixels and `pad` spare pixels on every side.
	 * After `collapse`, level 0 holds the cloud: systems per square light year
	 * across the line of sight.
	 */
	levels: Float32Array[];
	columnWeights: Float32Array;
	levelWidth: Int32Array;
	levelHeight: Int32Array;
	/** Highest level written this frame, or −1. */
	top: number;
	/** Opacity of the whole cloud this frame: below 1 where a 3D view is close to its target (`closeness`). */
	cloudOpacity: number;
	/** How far the realistic view's haze is lifted this frame (`hazeLift`); 0 in the other readings. */
	lift: number;
	pitch: number;
	disk: boolean;
	/** Vertical components of the view basis and field of view for the close sky. */
	sky?: Projection;
	distant?: DistantLight;
	exposure: number;
	/** Resolved systems of this frame: device x, y, opacity and radius, then a packed color. */
	stars: Float32Array;
	starColors: Uint32Array;
	starCount: number;
}

export function createSplatState(): SplatState {
	const image = new Uint8ClampedArray(new ArrayBuffer(0));
	return {
		width: 0, height: 0, channels: 2, image, pixels: new Uint32Array(image.buffer), cloudScale: 1, cloudWidth: 0, cloudHeight: 0,
		levels: [], columnWeights: new Float32Array(0), levelWidth: new Int32Array(cloudLevels), levelHeight: new Int32Array(cloudLevels), top: -1, cloudOpacity: 1, lift: 0, disk: false,
		pitch: 90, exposure: 1, stars: new Float32Array(0), starColors: new Uint32Array(0), starCount: 0,
	};
}

function resize(state: SplatState, width: number, height: number, cloudScale: number, channels: number) {
	if (state.width !== width || state.height !== height) {
		state.image = new Uint8ClampedArray(new ArrayBuffer(width * height * 4));
		state.pixels = new Uint32Array(state.image.buffer);
	}
	const cloudWidth = Math.ceil(width / cloudScale), cloudHeight = Math.ceil(height / cloudScale);
	if (state.columnWeights.length < cloudWidth + 2 * pad) state.columnWeights = new Float32Array(cloudWidth + 2 * pad);
	const same = state.cloudWidth === cloudWidth && state.cloudHeight === cloudHeight && state.channels === channels && state.levels.length === cloudLevels;
	for (let i = 0; i < cloudLevels; i++) {
		const w = Math.ceil(cloudWidth / 2 ** i) + 2 * pad, h = Math.ceil(cloudHeight / 2 ** i) + 2 * pad;
		if (same) {
			if (i <= state.top) state.levels[i].fill(0);
			continue;
		}
		state.levelWidth[i] = w;
		state.levelHeight[i] = h;
		state.levels[i] = new Float32Array(w * h * channels);
	}
	state.width = width;
	state.height = height;
	state.channels = channels;
	state.cloudScale = cloudScale;
	state.cloudWidth = cloudWidth;
	state.cloudHeight = cloudHeight;
	state.top = -1;
	state.starCount = 0;
}

/** Device size for a CSS viewport at a pixel ratio. */
export const deviceSize = (viewport: Viewport, dpr = 1) =>
	({ width: Math.max(1, Math.round(viewport.width * dpr)), height: Math.max(1, Math.round(viewport.height * dpr)) });

/** Share of a system drawn as a star at a mean spacing in CSS pixels. */
export const starShare = (spacingPx: number, disk = false) => {
	const [start, end] = disk ? diskStarFade : starFade;
	return smooth((spacingPx - start) / (end - start));
};
/** How far the cloud has dimmed toward `cloudFloor` at a mean spacing in CSS pixels; even steps per doubling of the spacing. */
export const cloudDim = (spacingPx: number) => smooth(Math.log(spacingPx / cloudFade[0]) / Math.log(cloudFade[1] / cloudFade[0]));
/** Star radius in CSS pixels: wider where systems are far apart on screen. */
export const starRadius = (spacingPx: number) => 1 + 1.2 * smooth((spacingPx - starFade[1]) / 24);
/** In 3D a star nearer than the view's target is drawn larger and a farther one smaller, within these factors. */
export const starDepthScale = [0.48, 1.4] as const;
/** Keep even the brightest 3D star within a 16 CSS pixel sprite. */
export const maxCoreRadius = 2.4;
export const distantColor = [105, 85, 74] as const;
/**
 * Distances from a 3D view's eye to its target, in light years, over which
 * the view changes from stars to the cloud: at the first and closer every
 * system in the draw range is a star and there is no cloud; at the second
 * and farther the cloud is whole and stars are only the systems that stand
 * apart on screen.
 */
export const closeRange = [80, 250] as const;
/** Leave room for point colors at low pitch and while the local field
 * resolves. This affects only the backdrop, never the weighted ratios. */
export function cloudExposure(p: Projection, realistic: boolean, pitch: number) {
	if (p.mode === "2d") return 1;
	const tilt = Math.abs(p.forward.y);
	const wide = smooth(Math.log(p.distance / 120) / Math.log(18000 / 120));
	if (realistic) return 1 - 0.76 * (1 - wide) * grazing(pitch);
	return 1 - (1 - smooth(tilt / 0.82)) * (0.64 - 0.22 * wide);
}

// At regional scales a few refined foreground tiles should not light up
// an entire quadrant. Return their light to the haze as a group.
export const localStarShare = (distance: number) => 1 - 0.96 * smooth(Math.log(distance / localFieldLy) / Math.log(6500 / localFieldLy));

const foregroundFade = (local: number, depth: number) => local * local + (1 - local * local) * smooth((depth - 0.32) / 0.5);

/** In 3D a star fainter than this opacity is not drawn. */
const faintStar = 0.005;
/** An item this far faded toward the draw range is not drawn. */
const faintFade = 0.005;
/** How far a 3D view at this distance from its target has turned from the cloud to stars; even steps per doubling. */
export const closeness = (distance: number) => 1 - smooth(Math.log(distance / closeRange[0]) / Math.log(closeRange[1] / closeRange[0]));
/** Share of an item drawn at a distance from the eye: 1 up to `drawFadeFrom` of the draw range, 0 at the range. */
export const rangeFade = (distance: number, far: number) => smooth((far - distance) / (far * (1 - drawFadeFrom)));

/**
 * Adds weights around level coordinates `(u, v)` with a quadratic B-spline
 * over 3 × 3 pixels; positions off the level are dropped. A lattice of
 * deposits no wider than a pixel sums to a flat field to within about 1%,
 * which a bilinear deposit does not: its ripple shows as a weave. One function
 * per channel count, so each stays specialized when the color mode changes.
 */
function deposit2(level: Float32Array, width: number, height: number, u: number, v: number, w0: number, w1: number) {
	const i = Math.round(u), j = Math.round(v);
	if (i < 1 || j < 1 || i + 1 >= width || j + 1 >= height) return;
	const fu = u - i, fv = v - j;
	const x0 = 0.5 * (0.5 - fu) * (0.5 - fu), x2 = 0.5 * (0.5 + fu) * (0.5 + fu), x1 = 1 - x0 - x2;
	const y0 = 0.5 * (0.5 - fv) * (0.5 - fv), y2 = 0.5 * (0.5 + fv) * (0.5 + fv), y1 = 1 - y0 - y2;
	const stride = 2 * width;
	let o = ((j - 1) * width + i - 1) * 2;
	for (let row = 0; row < 3; row++, o += stride) {
		const y = row === 0 ? y0 : row === 1 ? y1 : y2;
		const a = x0 * y, b = x1 * y, c = x2 * y;
		level[o] += w0 * a;
		level[o + 2] += w0 * b;
		level[o + 4] += w0 * c;
		if (w1 !== 0) {
			level[o + 1] += w1 * a;
			level[o + 3] += w1 * b;
			level[o + 5] += w1 * c;
		}
	}
}

function deposit4(level: Float32Array, width: number, height: number, u: number, v: number, w0: number, w1: number, w2: number, w3: number) {
	const i = Math.round(u), j = Math.round(v);
	if (i < 1 || j < 1 || i + 1 >= width || j + 1 >= height) return;
	const fu = u - i, fv = v - j;
	const x0 = 0.5 * (0.5 - fu) * (0.5 - fu), x2 = 0.5 * (0.5 + fu) * (0.5 + fu), x1 = 1 - x0 - x2;
	const y0 = 0.5 * (0.5 - fv) * (0.5 - fv), y2 = 0.5 * (0.5 + fv) * (0.5 + fv), y1 = 1 - y0 - y2;
	const stride = 4 * width;
	let o = ((j - 1) * width + i - 1) * 4;
	for (let row = 0; row < 3; row++, o += stride) {
		const y = row === 0 ? y0 : row === 1 ? y1 : y2;
		const a = x0 * y, b = x1 * y, c = x2 * y;
		level[o] += w0 * a;
		level[o + 2] += w2 * a;
		level[o + 3] += w3 * a;
		level[o + 4] += w0 * b;
		level[o + 6] += w2 * b;
		level[o + 7] += w3 * b;
		level[o + 8] += w0 * c;
		level[o + 10] += w2 * c;
		level[o + 11] += w3 * c;
		if (w1 !== 0) {
			level[o + 1] += w1 * a;
			level[o + 5] += w1 * b;
			level[o + 9] += w1 * c;
		}
	}
}

// A tilted cell is a continuous column. Evaluate a separable Gaussian
// over the projection instead of widening a round kernel to hide gaps
// between discrete heights. Truncate at 3 sigma and restore the lost mass.
const gaussian = Float32Array.from({ length: 3073 }, (_, i) => Math.exp(-0.5 * (i / 1024) ** 2));
function depositColumn(state: SplatState, level: number, px: number, py: number, sx: number, sy: number,
	gain: number, density: number, dim: number, known: number, value: number) {
	const pixel = levelPixels[level], width = state.levelWidth[level], height = state.levelHeight[level];
	const u = px / pixel - 0.5 + pad, v = py / pixel - 0.5 + pad;
	// Never undersample the narrow axis, including at the coarser level.
	const a = Math.max(0.65, sx / pixel), b = Math.max(0.65, sy / pixel);
	const left = Math.max(0, Math.ceil(u - 3 * a)), right = Math.min(width - 1, Math.floor(u + 3 * a));
	const bottom = Math.max(0, Math.ceil(v - 3 * b)), top = Math.min(height - 1, Math.floor(v + 3 * b));
	if (left > right || bottom > top) return;
	const data = state.levels[level], channels = state.channels;
	const norm = gain / (6.2493 * a * b * pixel * pixel);
	const weights = state.columnWeights;
	const ix = 1024 / a, iy = 1024 / b;
	for (let x = left; x <= right; x++) weights[x] = gaussian[Math.round(Math.abs(x - u) * ix)];
	for (let y = bottom; y <= top; y++) {
		const row = norm * gaussian[Math.round(Math.abs(y - v) * iy)];
		let o = (y * width + left) * channels;
		if (channels === 2 && !dim) {
			const mass = row * density;
			for (let x = left; x <= right; x++, o += 2) data[o] += mass * weights[x];
		} else for (let x = left; x <= right; x++, o += channels) {
			const weight = row * weights[x];
			data[o] += weight * density;
			data[o + 1] += weight * dim;
			if (channels === 4) {
				data[o + 2] += weight * known;
				data[o + 3] += weight * value;
			}
		}
	}
}

function pushStar(state: SplatState, x: number, y: number, opacity: number, radius: number, color: number) {
	if (x < -radius - 1 || y < -radius - 1 || x > state.width + radius + 1 || y > state.height + radius + 1) return;
	let n = state.starCount;
	if (n >= state.starColors.length) {
		const size = Math.max(32_768, n * 2);
		const stars = new Float32Array(size * 4);
		stars.set(state.stars.subarray(0, n * 4));
		const colors = new Uint32Array(size);
		colors.set(state.starColors.subarray(0, n));
		state.stars = stars;
		state.starColors = colors;
	}
	state.stars[4 * n] = x;
	state.stars[4 * n + 1] = y;
	state.stars[4 * n + 2] = opacity;
	state.stars[4 * n + 3] = radius;
	state.starColors[n] = color;
	state.starCount = n + 1;
}

/** Color of a resolved item: the star color for density, else its place on the ramp of the mode, gray when unknown. */
export const itemColor = (mode: FrameMode, known: number, value: number) =>
	plain(mode) ? starPixel : known > 0 ? (mode === "potential" ? shareTable : ageTable)[Math.max(0, Math.min(255, Math.round(255 * value / known)))] : unknownPixel;

/** How large a resolved item is drawn next to those of the other modes: a star without a scan stands out from the scanned ones. */
export const itemRadius = (mode: FrameMode, value: number) => mode !== "potential" ? 1 : value > 0 ? 1.3 : 0.7;

/** Pyramid level whose pixels are the cloud's kernel at this many cloud pixels per CSS pixel. */
const kernelLevel = (cloudPerCss: number) => Math.max(0, Math.min(cloudLevels - 1, Math.ceil(Math.log2(cloudKernel * cloudPerCss) - 0.01)));

/**
 * Projects every frame item into the cloud pyramid and the star list.
 *
 * The cloud is a surface brightness: each system adds its weight times the
 * square of the pixels per light year at its depth, so a pixel holds
 * systems per square light year across the line of sight. That does not
 * change with zoom, and in 3D a distant region is as bright as a near one
 * of the same depth.
 *
 * Aggregate cells are drawn with one kernel (`cloudKernel`); cells wider
 * than it become a lattice of samples. A leaf system is drawn at the mean
 * spacing of the systems around it when that is wider. 3D cells use a
 * continuous elliptical footprint, blending between pyramid levels.
 *
 * Where systems are far enough apart to tell from one another (`starFade`)
 * they are also drawn as stars: a leaf system at its own position, a
 * sparse cell's systems at fixed pseudo-random positions inside the cell.
 * The second channel records how far the cloud under them has thinned
 * (`cloudDim`), and `toneMap` dims the cloud there.
 */
export function accumulate(state: SplatState, frame: Frame, camera: Camera, viewport: Viewport, dpr = 1) {
	const { width, height } = deviceSize(viewport, dpr);
	// The haze of the realistic view is smooth and faint, so it is kept at half the resolution of the other readings' cloud.
	const cloudScale = Math.max(1, Math.round(dpr)) * (frame.mode === "realistic" ? hazeCoarsen : 1);
	const channels = frame.channels + 1;
	resize(state, width, height, cloudScale, channels);
	const p = projection(camera, viewport);
	const flat = p.mode === "2d";
	const ex = p.eye.x, ey = p.eye.y, ez = p.eye.z;
	const rx = p.right.x, rz = p.right.z;
	const ux = p.up.x, uy = p.up.y, uz = p.up.z;
	const fx = p.forward.x, fy = p.forward.y, fz = p.forward.z;
	const cx = p.cx, cy = p.cy, near = p.near, focal = p.focal, orthographic = p.scale;
	// Cloud pixels per CSS pixel.
	const cs = dpr / cloudScale;
	const { levels, levelWidth, levelHeight } = state;
	const cloudWidth = state.cloudWidth, cloudHeight = state.cloudHeight;
	const last = cloudLevels - 1;
	const base = kernelLevel(cs), basePx = levelPixels[base];
	const hued = channels === 4;
	const { x, y, z, spread, size: sizes, crowd, c0, c1, c2, record, mode } = frame;
	const far = p.far, fadeFrom = far * drawFadeFrom;
	// Close to its target a 3D view is every system in range as a star and no cloud; see `closeness`.
	const hazy = mode === "realistic";
	const close = flat ? 0 : closeness(p.distance);
	const local = !flat && hazy ? localStarShare(p.distance) : 1;
	const clouded = close < 1;
	state.cloudOpacity = 1 - close;
	state.disk = hazy;
	state.exposure = cloudExposure(p, hazy, camera.pitch);
	state.sky = state.disk && !flat ? p : undefined;
	state.pitch = flat ? 90 : camera.pitch;
	state.lift = mode === "realistic" ? hazeLift(p.distance) : 0;
	// Screen height of a unit of world height, and of a unit of ground depth, relative to a unit across.
	const lift = Math.abs(uy), sink = flat ? 1 : Math.abs(fy);
	let top = -1;
	for (let s = 0; s < frame.sources.length; s++) {
		const source = frame.sources[s];
		const cells = source.kind === "cells";
		const detail = cells ? 1 : (source.detail ?? 1) * local;
		const populated = !cells && plain(mode) ? source.tile.systemFlags : undefined;
		const seed = frame.seeds[s];
		for (let i = frame.start[s], end = frame.end[s]; i < end; i++) {
			const dx = x[i] - ex, dy = y[i] - ey, dz = z[i] - ez;
			const vx = dx * rx + dz * rz;
			const vy = dx * ux + dy * uy + dz * uz;
			const depth = dx * fx + dy * fy + dz * fz;
			if (!flat && depth <= near) continue;
			const sizeLy = sizes[i];
			// Items fade out toward the draw range. A cell counts as a whole from its center, like the tiles that
			// replace it, so a coarse cell still waiting for them does not stand past the range as a wall of cloud.
			let fade = 1;
			if (!flat) {
				const from = Math.sqrt(dx * dx + dy * dy + dz * dz);
				if (from >= far) continue;
				if (from > fadeFrom) {
					fade = rangeFade(from, far);
					// Too faint to show, and weights this small would be subnormal sums, which are slow to add.
					if (fade < faintFade) continue;
				}
			}
			// Above the local field, taper the foreground nearest the eye.
			// Magnified kernels here would cover the distant disc.
			if (local < 1) {
				fade *= foregroundFade(local, depth / p.distance);
				if (fade < faintFade) continue;
			}
			const k = flat ? orthographic : focal / depth;
			const kc = k * cs;
			// Cloud pixels across the item's cell, and up its column of heights.
			const footprint = sizeLy * kc;
			const column = flat ? 0 : spread[i] * kc * lift;
			const systems = c0[i];
			const thickness = !flat && !cells ? Math.min(1, heightSpan * spread[i] / sizeLy) : 0;
			const area = thickness ? Math.sqrt(sink * sink + (thickness * lift) ** 2) : sink;
			const spacing = sizeLy * k * Math.sqrt(area / crowd[i]);
			// Only sparse flat cells can resolve entirely into bounded samples.
			const sampled = flat && (!hazy || systems <= maxCellStars);
			const resolved = cells && !sampled ? 0 : starShare(spacing, state.disk);
			let star = resolved * fade;
			if (!flat && !cells && close > 0 && resolved < 1) {
				const threshold = 0.1 + 0.8 * unit(seed ^ Math.imul(record[i] + 1, 0x9e3779b1));
				star = (resolved + (1 - resolved) * smooth((close - threshold + 0.1) / 0.2)) * fade;
			}
			star *= detail;
			const w1 = hued ? c1[i] : 0, w2 = hued ? c2[i] : 0;
			const px = (cx + vx * k) * cs, py = (cy - vy * k) * cs;
			let size = basePx, split = 1;
			let lower = base, upperShare = 0, gain = kc * kc * fade;
			if (cells && (!flat || hazy)) {
				if (clouded) {
					const ground = 0.56 * footprint / Math.sqrt(Math.min(1, crowd[i]));
					const outer = flat ? cs * Math.min(flatHazeMax, spacing * flatHazeSpacing) : 0;
					const floor = Math.max(0.65, 2.1 * cs, outer);
					const sx = Math.max(floor, ground);
					const variance = state.disk && !frame.measured ? splitVariance * smooth((column / sx - 0.5) / 1.5) : 0;
					const sy = Math.sqrt(Math.max(floor * floor, ground * ground * sink * sink) + column * column * (1 - variance));
					// Bound work on very tall columns without changing detail abruptly
					// as other tiles arrive. Blend at fractional pyramid levels.
					const scale = Math.max(1, Math.min(sx, sy) / 1.6, Math.max(sx, sy) / 7);
					const level = Math.min(last, Math.log2(scale));
					lower = Math.floor(level);
					upperShare = level - lower;
					let ox = 0, oy = 0, pair = 0;
					if (variance) {
						const h = seed ^ Math.imul(record[i] + 1, 0x9e3779b1);
						const height = splitHeight[0] + (splitHeight[1] - splitHeight[0]) * unit(h);
						const ax = (unit(h + 1) - 0.5) * splitJitter * footprint, az = (unit(h + 2) - 0.5) * splitJitter * footprint;
						ox = ax * rx + az * rz;
						oy = -(ax * ux + height * column + az * uz);
						pair = variance / (height * height);
					}
					const sides = pair ? 1 : 0;
					for (let j = -sides; j <= sides; j++) {
						const weight = gain * (1 - resolved) * (j === 0 ? 1 - pair : pair / 2);
						const u = px + j * ox, v = py + j * oy;
						depositColumn(state, lower, u, v, sx, sy, weight * (1 - upperShare), systems, 0, w1, w2);
						if (upperShare) depositColumn(state, lower + 1, u, v, sx, sy, weight * upperShare, systems, 0, w1, w2);
					}
					top = Math.max(top, Math.ceil(level));
				}
			} else if (cells) {
				const most = maxCellSplit;
				if (footprint > most * basePx) size = footprint / most;
				// A cell with few systems around it is spread over their spacing, like a leaf system: one system is not a dense cell.
				if (crowd[i] < 1 && footprint > size * Math.sqrt(crowd[i])) {
					size = footprint / Math.sqrt(crowd[i]);
					// Wider than the coarsest level: drawn narrower and dimmer, at the brightness of its true width.
					const over = Math.log2(size) - last;
					if (over > 0) gain *= 4 ** -over;
				}
				if (size > basePx) lower = Math.min(last, Math.ceil(Math.log2(size) - 0.1));
				const pixel = levelPixels[lower];
				// A cell spread wider than itself is one deposit: a lattice would only break it into spots.
				if (footprint > pixel && size < footprint) split = Math.min(most, footprint > 4 * pixel ? 8 : footprint > 2 * pixel ? 4 : 2);
			} else {
				// The spacing of the systems of the leaf's own cell, heights included, so they merge into a smooth column.
				const own = state.disk ? spacing * cs : Math.sqrt(footprint * (footprint * sink + heightSpan * column) / crowd[i]);
				if (own > basePx) {
					const lambda = Math.log2(own);
					if (lambda >= last) {
						// Wider than the coarsest level: drawn narrower and dimmer, at the brightness of its true width.
						lower = last;
						gain *= 4 ** (last - lambda);
					} else {
						lower = Math.floor(lambda);
						upperShare = lambda - lower;
						if (upperShare < 0.04) upperShare = 0;
						else if (upperShare > 0.96) {
							lower++;
							upperShare = 0;
						}
					}
				}
			}
			const reach = levelPixels[upperShare > 0 ? lower + 1 : lower] * 2 + (split > 1 ? footprint : 0);
			if ((!cells || (flat && !hazy)) && clouded && px >= -reach && px <= cloudWidth + reach && py >= -reach - 2 * column && py <= cloudHeight + reach + 2 * column) {
				// A deposit of weight w at a level adds w per level pixel; dividing by the pixel's area makes it a density.
				gain /= levelPixels[lower] * levelPixels[lower] * split * split;
				// The haze holds only the systems that are not stars: it does not dim under them, which would leave a
				// dark ring around a lone near star.
				const a0 = systems * gain * (hazy ? 1 - resolved * detail : 1), a1 = !hazy && star > 0 ? a0 * cloudDim(spacing) : 0, a2 = w1 * gain, a3 = w2 * gain;
				if (split === 1) {
					const scale = 1 / levelPixels[lower], weight = 1 - upperShare;
					const u = px * scale - 0.5 + pad, v = py * scale - 0.5 + pad;
					if (hued) deposit4(levels[lower], levelWidth[lower], levelHeight[lower], u, v, a0 * weight, a1 * weight, a2 * weight, a3 * weight);
					else deposit2(levels[lower], levelWidth[lower], levelHeight[lower], u, v, a0 * weight, a1 * weight);
					if (lower > top) top = lower;
					if (upperShare > 0) {
						// The coarser level's pixels have four times the area.
						const upper = lower + 1, coarse = 1 / levelPixels[upper], part = upperShare / 4;
						const cu = px * coarse - 0.5 + pad, cv = py * coarse - 0.5 + pad;
						if (hued) deposit4(levels[upper], levelWidth[upper], levelHeight[upper], cu, cv, a0 * part, a1 * part, a2 * part, a3 * part);
						else deposit2(levels[upper], levelWidth[upper], levelHeight[upper], cu, cv, a0 * part, a1 * part);
						if (upper > top) top = upper;
					}
				} else {
					// A lattice across a wide 2D cell.
					const scale = 1 / levelPixels[lower], step = footprint / split, half = (split - 1) / 2;
					const level = levels[lower], lw = levelWidth[lower], lh = levelHeight[lower];
					for (let b = 0; b < split; b++) for (let a = 0; a < split; a++) {
						const u = (px + (a - half) * step) * scale - 0.5 + pad;
						const v = (py - (b - half) * step) * scale - 0.5 + pad;
						if (hued) deposit4(level, lw, lh, u, v, a0, a1, a2, a3);
						else deposit2(level, lw, lh, u, v, a0, a1);
					}
					if (lower > top) top = lower;
				}
			}
			if (star > faintStar) {
				const nearness = flat ? 1 : Math.sqrt(p.distance / depth);
				const radius = starRadius(spacing) * itemRadius(mode, w2) * dpr * (nearness < starDepthScale[0] ? starDepthScale[0] : nearness > starDepthScale[1] ? starDepthScale[1] : nearness);
				const color = itemColor(mode, w1, w2);
				if (!cells) {
					const light = frame.lights.get(i);
					// Stable through camera motion, tile ordering and redraws. A few
					// bright cores sit above many much fainter points.
					let scale = 1;
					if (!flat && hazy) {
						const sparkle = unit((seed ^ Math.imul(record[i] + 1, 0x9e3779b1)) + 3) ** 7;
						star *= 0.78 + 1.65 * sparkle;
						scale = (0.62 + 0.23 * close + 0.87 * sparkle) * (1 + (closeStarRadius - 1) * close);
					} else if (!flat) scale = 0.67;
					let size = radius * scale * (light?.radius ?? 1);
					if (!flat && hazy) size = Math.min(maxCoreRadius * (0.75 + 0.25 * close) * dpr, size);
					pushStar(state, (cx + vx * k) * dpr, (cy - vy * k) * dpr, star, size,
						light?.pixel ?? (populated && populated[record[i]] & 2 ? populatedPixel : color));
					continue;
				}
				// A cell wholly off screen has no stars to place.
				const around = footprint + 3 * column + 4;
				if (px < -around || px > cloudWidth + around || py < -around || py > cloudHeight + around) continue;
				const count = Math.min(maxCellStars, systems);
				const cellSeed = (seed ^ Math.imul(record[i] + 1, 0x9e3779b1)) >>> 0;
				// Only the flat map uses representative points inside cells.
				for (let j = 0; j < count; j++) {
					const hash = Math.imul(cellSeed + j, 0x85ebca6b);
					const ox = (unit(hash + 1) - 0.5) * sizeLy, oz = (unit(hash + 2) - 0.5) * sizeLy;
					pushStar(state, (cx + (vx + ox) * k) * dpr, (cy - (vy + oz) * k) * dpr, star, radius, color);
				}
			}
		}
	}
	state.top = top;
	return state;
}

/**
 * Adds each pyramid level into the next finer one with a 2× bilinear
 * upsample, ending with the whole cloud in level 0. Levels hold densities,
 * so values carry over unscaled.
 */
export function collapse(state: SplatState) {
	const { levels, levelWidth, levelHeight, channels } = state;
	for (let l = state.top; l > 0; l--) {
		const coarse = levels[l], fine = levels[l - 1];
		const cw = levelWidth[l], fw = levelWidth[l - 1], fh = levelHeight[l - 1];
		for (let n = 0; n < fh; n++) {
			// Fine row n lies between coarse rows j and j + 1, a quarter from the nearer one.
			const j = (n + 1) >> 1;
			const nearRow = n & 1 ? j : j + 1, farRow = n & 1 ? j + 1 : j;
			const rowNear = nearRow * cw * channels, rowFar = farRow * cw * channels;
			let o = n * fw * channels;
			for (let m = 0; m < fw; m++) {
				const i = (m + 1) >> 1;
				const nearColumn = (m & 1 ? i : i + 1) * channels, farColumn = (m & 1 ? i + 1 : i) * channels;
				for (let c = 0; c < channels; c++, o++) {
					// 9/16, 3/16, 3/16 and 1/16 of the four coarse pixels.
					fine[o] += 0.5625 * coarse[rowNear + nearColumn + c] + 0.1875 * (coarse[rowNear + farColumn + c] + coarse[rowFar + nearColumn + c])
						+ 0.0625 * coarse[rowFar + farColumn + c];
				}
			}
		}
	}
	return state;
}

/** Tone of a cloud density in systems per square light year: logarithmic over `toneRange`, 1 at `brightDensity`. */
export const toneOf = (density: number) => Math.min(1, Math.log1p(density * toneRange / brightDensity) / Math.log1p(toneRange));

/** Tone-maps the collapsed cloud into `state.image` and draws the stars over it. */
export function toneMap(state: SplatState, mode: FrameMode, root?: CellLayer) {
	const { cloudWidth, cloudHeight, cloudScale, channels, width, height, pixels } = state;
	const cloud = state.levels[0], stride = state.levelWidth[0];
	const real = mode === "realistic", potential = mode === "potential";
	const hues = potential ? shareTable : ageTable;
	const lift = real ? state.lift : 0;
	const gain = toneRange / (real ? hazeLimit(lift, state.pitch) : brightDensity), scale = 255 / Math.log1p(toneRange);
	const lifted = 1 + (hazeGlow[1] - 1) * lift;
	const opacity = state.cloudOpacity;
	const empty = state.top < 0 || opacity <= 0;
	const fade = 1 - cloudFloor;
	const sky = real ? state.sky : undefined;
	const distant = sky && root && (state.distant ??= new DistantLight()).project(root, sky) ? state.distant : undefined;
	const rim = distant?.rim ?? 0;
	const ground = real ? nightPixel : backgroundPixel;
	if (empty && !sky) {
		// No cloud this frame: the ground and the stars.
		pixels.fill(ground);
		drawStars(state);
		return state;
	}
	const whole = real ? diskTable : densityTable;
	const boost = sky ? grazing(state.pitch) : 0;
	const ramp = real ? diskRamp : rampTable;
	const alphas = real ? hazeAlphas : cloudAlphas;
	let groundR = real ? nightR : bgR, groundG = real ? nightG : bgG, groundB = real ? nightB : bgB;
	// The cloud row is tone-mapped once and repeated over `cloudScale` device rows.
	for (let cyRow = 0; cyRow < cloudHeight; cyRow++) {
		const row = cyRow * cloudScale * width;
		const dy = sky ? (1 - 2 * (cyRow + 0.5) / cloudHeight) * sky.tanY : 0;
		const vertical = sky ? sky.forward.y + dy * sky.up.y : 0;
		let o = ((cyRow + pad) * stride + pad) * channels;
		for (let cxColumn = 0; cxColumn < cloudWidth; cxColumn++, o += channels) {
			const density = empty ? 0 : cloud[o];
			let pixel = ground;
			let light = 0;
			if (sky) {
				const dx = (2 * (cxColumn + 0.5) / cloudWidth - 1) * sky.tanX;
				const latitude2 = vertical * vertical / (1 + dx * dx + dy * dy);
				const glow = (1 - opacity) * (0.5 + 0.5 / (1 + 6 * latitude2));
				light = distant?.sample((cxColumn + 0.5) / cloudWidth, (cyRow + 0.5) / cloudHeight) ?? 0;
				const band = rim ? 0 : light;
				groundR = nightR + glow * skyGlow[0] + band * distantColor[0];
				groundG = nightG + glow * skyGlow[1] + band * distantColor[1];
				groundB = nightB + glow * skyGlow[2] + band * distantColor[2];
				pixel = pack(Math.round(groundR), Math.round(groundG), Math.round(groundB));
			}
			if (density > 0) {
				const amount = potential ? cloud[o + 3] + scannedLight * (density - cloud[o + 3]) : density;
				const index = Math.min(255, Math.log1p(amount * gain) * scale) | 0;
				const tone = Math.round(index + boost * liftedTone[index]);
				const coverage = rim ? 1 - rim * (1 - light * thinHaze[index]) : 1;
				const resolved = cloud[o + 1];
				// The cloud dims toward `cloudFloor` where the systems under the pixel are drawn as stars.
				const dim = (resolved > 0 ? 1 - fade * Math.min(1, resolved / density) : 1) * opacity * state.exposure;
				if (channels === 2) {
					if (!sky && dim === 1 && lift === 0) pixel = whole[tone];
					else if (tone > 0) pixel = over(ramp[tone], Math.min(1, alphas[tone] * dim * lifted * coverage), groundR, groundG, groundB);
				} else if (tone > 0) {
					const known = cloud[o + 2];
					let r = unknownR, g = unknownG, b = unknownB;
					if (known > 0) {
						const color = hues[Math.max(0, Math.min(255, Math.round(255 * cloud[o + 3] / known)))];
						const share = Math.min(1, known / density);
						r += ((color & 0xff) - r) * share;
						g += ((color >> 8 & 0xff) - g) * share;
						b += ((color >> 16 & 0xff) - b) * share;
					}
					const alpha = hueAlpha[tone] * dim;
					pixel = pack(Math.round(bgR + (r - bgR) * alpha), Math.round(bgG + (g - bgG) * alpha), Math.round(bgB + (b - bgB) * alpha));
				}
			}
			const from = row + cxColumn * cloudScale, to = Math.min(from + cloudScale, row + width);
			for (let d = from; d < to; d++) pixels[d] = pixel;
		}
		for (let repeat = 1; repeat < cloudScale && cyRow * cloudScale + repeat < height; repeat++) pixels.copyWithin(row + repeat * width, row, row + width);
	}
	drawStars(state);
	return state;
}

/** Add 3D starlight. Flat and analytical markers retain their hue on overlap. */
function drawStars(state: SplatState) {
	const { stars, starColors, width, height, image } = state;
	const luminous = !!state.sky;
	const gain = state.disk ? 1 + (closeStarGain - 1) * (1 - state.cloudOpacity) : 1;
	for (let n = 0; n < state.starCount; n++) {
		const sx = stars[4 * n], sy = stars[4 * n + 1], opacity = stars[4 * n + 2];
		const reach = (luminous ? 3 : 1) * stars[4 * n + 3] + 0.5, inverse = 1 / (reach * reach);
		const color = starColors[n];
		const r = color & 0xff, g = color >> 8 & 0xff, b = color >> 16 & 0xff;
		const x0 = Math.max(0, Math.floor(sx - reach)), x1 = Math.min(width - 1, Math.floor(sx + reach));
		const y0 = Math.max(0, Math.floor(sy - reach)), y1 = Math.min(height - 1, Math.floor(sy + reach));
		for (let py = y0; py <= y1; py++) {
			const dy = py + 0.5 - sy;
			for (let px = x0; px <= x1; px++) {
				const dx = px + 0.5 - sx;
				const falloff = 1 - (dx * dx + dy * dy) * inverse;
				if (falloff <= 0) continue;
				const o = (py * width + px) * 4;
				if (luminous) {
					const r2 = 9 * (1 - falloff);
					const core = Math.exp(-2.7 * r2);
					const axis2 = Math.min(dx * dx, dy * dy) * inverse * 9;
					const axes = Math.exp(-r2 * 0.36 - 9 * axis2);
					const flux = gain * opacity;
					const glow = flux * (core + 0.18 * axes * Math.min(1, flux));
					const halo = flux * 0.16 * Math.max(0, Math.exp(-0.52 * r2) - 0.01);
					const white = 66 * flux * core * core;
					image[o] += r * (glow + halo) + white;
					image[o + 1] += g * (glow + 0.78 * halo) + white;
					image[o + 2] += b * (glow + 0.58 * halo) + white;
					continue;
				}
				const alpha = Math.min(1, gain * opacity * falloff * falloff);
				image[o] += (r - image[o]) * alpha;
				image[o + 1] += (g - image[o + 1]) * alpha;
				image[o + 2] += (b - image[o + 2]) * alpha;
			}
		}
	}
}

/** Renders a frame; `state.image` is ready for `new ImageData(state.image, width, height)`. */
export function renderFrame(state: SplatState, frame: Frame, camera: Camera, viewport: Viewport, dpr = 1, root?: CellLayer) {
	accumulate(state, frame, camera, viewport, dpr);
	collapse(state);
	return toneMap(state, frame.mode, root);
}

// Picking.

export interface PickedSystem {
	key: string;
	/** Record index in the leaf tile. */
	index: number;
	address: string;
	position: Vec3;
	/** Screen distance in CSS pixels. */
	distancePx: number;
}

/** Nearest drawn leaf system within `radius` CSS pixels; ties go to the nearer depth, then the lower address. */
export function pickSystem(frame: Frame, camera: Camera, viewport: Viewport, pixel: ScreenPoint, radius = 10): PickedSystem | undefined {
	const p = projection(camera, viewport);
	const local = p.mode === "3d" && frame.mode === "realistic" ? localStarShare(p.distance) : 1;
	let best: { s: number; i: number; distance: number; depth: number } | undefined;
	for (let s = 0; s < frame.sources.length; s++) {
		const source = frame.sources[s];
		if (source.kind !== "points" || (source.detail ?? 1) * local < faintStar) continue;
		for (let i = frame.start[s], end = frame.end[s]; i < end; i++) {
			const dx = frame.x[i] - p.eye.x, dy = frame.y[i] - p.eye.y, dz = frame.z[i] - p.eye.z;
			const depth = dx * p.forward.x + dy * p.forward.y + dz * p.forward.z;
			// Past the draw range a system is not drawn, so it cannot be picked.
			if (dx * dx + dy * dy + dz * dz >= p.far * p.far) continue;
			let sx: number, sy: number;
			const vx = dx * p.right.x + dz * p.right.z;
			const vy = dx * p.up.x + dy * p.up.y + dz * p.up.z;
			if (p.mode === "2d") {
				sx = p.cx + vx * p.scale;
				sy = p.cy - vy * p.scale;
			} else {
				if (depth <= p.near) continue;
				if (local < 1 && (source.detail ?? 1) * local * foregroundFade(local, depth / p.distance) < faintStar) continue;
				sx = p.cx + vx * p.focal / depth;
				sy = p.cy - vy * p.focal / depth;
			}
			const distance = Math.hypot(sx - pixel.x, sy - pixel.y);
			if (distance > radius) continue;
			if (p.mode === "2d") {
				const spacing = frame.size[i] * p.scale / Math.sqrt(frame.crowd[i]);
				if (starShare(spacing, frame.mode === "realistic") * (source.detail ?? 1) <= faintStar) continue;
			}
			if (best) {
				const other = (frame.sources[best.s] as Extract<FrameSource, { kind: "points" }>).tile.addresses[frame.record[best.i]];
				const mine = source.tile.addresses[frame.record[i]];
				if (distance > best.distance || (distance === best.distance && (depth > best.depth || (depth === best.depth && mine >= other)))) continue;
			}
			best = { s, i, distance, depth };
		}
	}
	if (!best) return;
	const source = frame.sources[best.s] as Extract<FrameSource, { kind: "points" }>;
	const index = frame.record[best.i];
	return {
		key: source.key, index, address: source.tile.addresses[index].toString(),
		position: { x: frame.x[best.i], y: frame.y[best.i], z: frame.z[best.i] }, distancePx: best.distance,
	};
}

export interface PickedCell {
	key: string;
	/** Record index in the cell layer. */
	index: number;
	/** Cell center at its mean Y; fly here to inspect the cell. */
	center: Vec3;
	sizeLy: number;
	systems: number;
}

/**
 * Drawn aggregate cell under a pixel, found on the plane `Y = target.y`.
 * The finest drawn layer wins; cells in hidden quadrants are skipped.
 */
export function pickCell(frame: Frame, camera: Camera, viewport: Viewport, pixel: ScreenPoint): PickedCell | undefined {
	const point = unproject(projection(camera, viewport), pixel);
	if (!point) return;
	let best: PickedCell | undefined;
	for (const source of frame.sources) {
		if (source.kind !== "cells") continue;
		const { layer } = source;
		const index = cellAt(layer, point.x, point.z);
		if (index < 0 || source.hidden & 1 << cellQuadrant(layer, index)) continue;
		if (best && best.sizeLy <= layer.cellLy) continue;
		best = { key: source.key, index, center: cellCenter(layer, index), sizeLy: layer.cellLy, systems: layer.systems[index] };
	}
	return best;
}

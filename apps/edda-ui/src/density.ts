import type { SQL } from "bun";
import { maxDensityCells, maxDensitySpanLy, minDensityCellLy } from "./density-limits";

const densitySql = await Bun.file(new URL("./density.sql", import.meta.url)).text();

export const densityPath = "/v1/dashboard/galaxy/density";
const unavailable = '{"status":"unavailable"}';
const busy = '{"status":"busy"}';
const responseTimeoutMs = 2000;

export function densityParameters(query: URLSearchParams) {
	const coords = ["x0", "z0", "x1", "z1"].map(key => {
		const value = query.get(key);
		return value?.trim() ? Number(value) : NaN;
	});
	const [x0, z0, x1, z1] = coords;
	const cells = Number(query.get("cells"));
	const populated = query.get("populated") ?? "false";
	if (!coords.every(value => Number.isFinite(value) && Math.abs(value) <= 1_000_000) || x0 >= x1 || z0 >= z1) {
		throw new Error("Expected an ordered X/Z box with coordinates within ±1,000,000 ly.");
	}
	if (Math.max(x1 - x0, z1 - z0) > maxDensitySpanLy) {
		throw new Error(`The X/Z box must span at most ${maxDensitySpanLy.toLocaleString("en-US")} ly on each axis.`);
	}
	if (!Number.isInteger(cells) || cells < 1 || cells > maxDensityCells) {
		throw new Error(`cells must be an integer from 1 to ${maxDensityCells}.`);
	}
	if (populated !== "true" && populated !== "false") throw new Error("populated must be true or false.");
	const cell = Math.max(minDensityCellLy, Math.max(x1 - x0, z1 - z0) / cells);
	// Tolerate rounding when the box is an exact multiple of the cell size.
	const width = Math.max(1, Math.min(cells, Math.ceil((x1 - x0) / cell - 1e-9)));
	const height = Math.max(1, Math.min(cells, Math.ceil((z1 - z0) / cell - 1e-9)));
	return [x0, z0, x1, z1, cell, width, height, populated === "true"] as const;
}

export function densityFeed(pool?: SQL) {
	let pending: { key: string; read: Promise<string> } | undefined;
	let cached: { key: string; body: string; expires: number } | undefined;
	let nextRead = 0;
	return async (query: URLSearchParams) => {
		let args;
		try {
			args = densityParameters(query);
		} catch (error) {
			return { body: JSON.stringify({ error: (error as Error).message }), status: 400 };
		}
		if (!pool) return { body: unavailable };
		const key = JSON.stringify(args);
		if (cached?.key === key && performance.now() < cached.expires) return { body: cached.body };
		if (pending) return { body: pending.key === key ? await pending.read : busy };
		if (performance.now() < nextRead) return { body: busy };
		let expired = false;
		let timer: ReturnType<typeof setTimeout> | undefined;
		const transaction = pool.begin(async tx => {
			if (expired) return unavailable;
			await tx`SET TRANSACTION READ ONLY`;
			await tx`SET LOCAL statement_timeout = '750ms'`;
			// Never fall back to scanning every live system if the planner misjudges the box.
			await tx`SET LOCAL enable_seqscan = off`;
			const [{ ready }] = await tx`SELECT EXISTS (
				SELECT 1 FROM pg_index
				WHERE indexrelid = to_regclass('edda_galaxy.galaxy_system_xz')
					AND indisready AND indisvalid
			) AS ready`;
			if (!ready || expired) return unavailable;
			const [{ payload }] = await tx.unsafe(densitySql, [...args]);
			return payload as string;
		}).catch(() => unavailable);
		const read = Promise.race([transaction, new Promise<string>(resolve => {
			timer = setTimeout(() => {
				expired = true;
				resolve(unavailable);
			}, responseTimeoutMs);
		})]);
		pending = { key, read };
		// Keep the slot occupied until PostgreSQL has finished, even if the
		// response deadline expired while waiting for a pooled connection.
		void transaction.then(() => {
			pending = undefined;
			nextRead = performance.now() + 250;
		});
		const body = await read;
		clearTimeout(timer);
		cached = { key, body, expires: performance.now() + 1000 };
		return { body };
	};
}

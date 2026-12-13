import { useContext, useEffect, useState } from "react";
import { maxDensityCells, minDensityCellLy } from "../density-limits";
import { sessionContext } from "./access";
import type { geometry } from "./density-map";
import { readJson, ReaderRefused, type DensityGrid, type Feed } from "./feeds";

interface FineDensity extends Feed {
	grid?: DensityGrid;
	age_reference?: string;
}

export function useFineDensity(g: ReturnType<typeof geometry>, cell: number, enabled: boolean) {
	const { token, revision, onRefused } = useContext(sessionContext);
	const southwest = g.toLy({ x: 0, y: g.size });
	const northeast = g.toLy({ x: g.size, y: 0 });
	// Round outward to a square so the requested cells cover the whole canvas.
	const x0 = Math.floor(southwest.x);
	const z0 = Math.floor(southwest.z);
	const span = Math.ceil(Math.max(northeast.x - x0, northeast.z - z0));
	const cells = maxDensityCells;
	const query = enabled && g.view.zoom > 1 && Math.max(minDensityCellLy, span / cells) < cell
		? new URLSearchParams({ x0: String(x0), z0: String(z0), x1: String(x0 + span),
			z1: String(z0 + span), cells: String(cells), populated: "false" }).toString()
		: undefined;
	const [result, setResult] = useState<{ query: string; revision: number; token?: string; feed: FineDensity }>();
	useEffect(() => {
		if (!query) return;
		const controller = new AbortController();
		let timer: ReturnType<typeof setTimeout>;
		async function load(retry: boolean) {
			try {
				const feed = await readJson<FineDensity>(`/v1/dashboard/galaxy/density?${query}`, controller.signal, token);
				if (controller.signal.aborted) return;
				if (feed.status === "busy" && retry) {
					timer = setTimeout(() => void load(false), 500);
					return;
				}
				setResult({ query: query!, revision, token, feed });
			} catch (error) {
				if (controller.signal.aborted) return;
				setResult(undefined);
				if (error instanceof ReaderRefused) onRefused?.();
			}
		}
		timer = setTimeout(() => void load(true), 200);
		return () => {
			clearTimeout(timer);
			controller.abort();
		};
	}, [query, revision, token, onRefused]);
	return query && result?.query === query && result.revision === revision && result.token === token
		&& result.feed.status === "available" && result.feed.grid ? result.feed : undefined;
}

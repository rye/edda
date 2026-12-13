import { number, type SeriesField, type TimingPoint } from "./feeds";

export const latencyFields = ["p50_micros", "p90_micros", "p99_micros", "max_micros"] as const;
export const tableFields = ["p50_micros", "p90_micros", "p95_micros", "p99_micros", "max_micros"] as const;
export const bucketResolution = "p50/p90/p99: histogram bucket upper bound (≤2× resolution)";
export const seriesNames: Record<SeriesField, string> = {
	p50_micros: "p50", p90_micros: "p90", p95_micros: "p95",
	p99_micros: "p99", max_micros: "Max", rows_per_second: "Rows/s",
};
const windowSeconds = 300;

export function windows(points: TimingPoint[]) {
	return [...new Set(points.map(point => Number(point.window_end)).filter(Number.isFinite))].sort((a, b) => a - b);
}

export function series(points: TimingPoint[], times: number[], field: SeriesField) {
	const byTime = new Map(points.map(point => [Number(point.window_end), point[field]]));
	const values = times.map(at => {
		const raw = byTime.get(at);
		const value = Number(raw);
		return raw != null && Number.isFinite(value) && value >= 0 ? value : null;
	});
	const segments: { at: number; value: number }[][] = [];
	let previous: number | undefined;
	for (const [index, value] of values.entries()) {
		const at = times[index];
		if (value === null) {
			previous = undefined;
			continue;
		}
		if (previous === undefined || at - previous > windowSeconds) segments.push([]);
		segments.at(-1)!.push({ at, value });
		previous = at;
	}
	return { field, values, segments };
}

export function nearest(times: number[], at: number) {
	if (!times.length) return -1;
	let low = 0;
	let high = times.length - 1;
	while (low < high) {
		const mid = Math.floor((low + high) / 2);
		if (times[mid] < at) low = mid + 1;
		else high = mid;
	}
	return low && at - times[low - 1] <= times[low] - at ? low - 1 : low;
}

export function axis(values: number[], logarithmic: boolean) {
	const max = values.reduce((largest, value) => Math.max(largest, value), 0);
	if (logarithmic) {
		const minPositive = values.reduce((smallest, value) => value > 0 ? Math.min(smallest, value) : smallest, Infinity);
		const bottom = Math.floor(Math.log10(Number.isFinite(minPositive) ? minPositive : 1));
		const top = Math.max(bottom + 1, Math.ceil(Math.log10(max || 1)));
		const stride = Math.ceil((top - bottom) / 4);
		const ticks = [bottom];
		for (let exponent = bottom + stride; exponent < top; exponent += stride) ticks.push(exponent);
		ticks.push(top);
		const hasZero = values.includes(0);
		const zeroBand = hasZero ? 0.13 : 0;
		return {
			ticks: [...(hasZero ? [0] : []), ...ticks.map(exponent => 10 ** exponent)],
			position: (value: number) => value === 0 ? 0 : zeroBand + (1 - zeroBand) * (Math.log10(value) - bottom) / (top - bottom),
		};
	}
	const roughStep = (max || 1) / 4;
	const magnitude = 10 ** Math.floor(Math.log10(roughStep));
	const step = magnitude * ([1, 2, 5, 10].find(factor => factor >= roughStep / magnitude) ?? 10);
	const steps = Math.ceil((max || 1) / step);
	return {
		ticks: Array.from({ length: steps + 1 }, (_, index) => index * step),
		position: (value: number) => value / (steps * step),
	};
}

export function latency(value: number) {
	if (value >= 1000) return `${number(value / 1000, 3)} ms`;
	return `${number(value, 3)} µs`;
}

const phaseFamilies = new Map([
	// Baseline rebuild phases measure work under the write lock.
	["baseline", "baseline"],
	["entity", "entity"],
	["evidence", "evidence"],
	["prepare", "prepare"],
	// Spansh scan, preparation queue and batch proof phases feed baseline preparation.
	["spansh", "prepare"],
]);

export function phaseFamily(phase: string) {
	return phaseFamilies.get(phase.split("_")[0]) ?? "transaction";
}

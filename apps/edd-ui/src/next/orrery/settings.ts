/** What the controls and the drawing both need. */
import { zoomStep } from "../explorer/camera";

/** Everything as it is, or with real distances and larger bodies, or all of it closer together. */
export type Scale = "true" | "larger" | "compressed";
/** How much of each other scale is in what is drawn. What is left is true to scale. */
export type Shares = { readonly larger: number; readonly compressed: number };
export const sharesOf = (scale: Scale): Shares => ({ larger: +(scale === "larger"), compressed: +(scale === "compressed") });

export type Options = { scale: Scale; grid: boolean; stalks: boolean; names: boolean };
export const usualOptions: Options = { scale: "true", grid: true, stalks: false, names: true };

/** Simulated seconds in a second. 1 is the real time. */
export const speeds = [
	{ rate: 1, name: "Real time" }, { rate: 3_600, name: "1 hour a second" }, { rate: 21_600, name: "6 hours a second" }, { rate: 86_400, name: "1 day a second" },
	{ rate: 604_800, name: "1 week a second" }, { rate: 2_592_000, name: "30 days a second" }, { rate: 31_536_000, name: "1 year a second" },
	{ rate: 315_360_000, name: "10 years a second" }, { rate: 3_153_600_000, name: "100 years a second" }, { rate: 31_536_000_000, name: "1,000 years a second" },
] as const;
/** About how many seconds an orbit takes that somebody wants to watch. */
const watchSeconds = 15;
/** The speed at which an orbit of so many days is best to watch. */
export const speedFor = (days: number) => speeds.map(({ rate }) => ({ rate, off: Math.abs(Math.log(Math.abs(days) * 86_400 / rate / watchSeconds)) })).reduce((best, next) => next.off < best.off ? next : best).rate;

/**
 * The fewest seconds in which one can follow an orbit, and more of them for somebody who asked
 * for less motion. What is faster would only flicker, above all two bright stars.
 */
const leastSeconds = { star: [1, 3], other: [1 / 6, 1 / 2] } as const;
/** Whether an orbit of so many days is too fast to follow at a speed. Nothing is while the time stands still, or if nobody knows how long it takes. */
export const tooFast = (days: number, rate: number, still: boolean, kind: keyof typeof leastSeconds = "star") => Math.abs(days) * 86_400 < Math.abs(rate) * leastSeconds[kind][+still];

/** Milliseconds, like `Date.now()`, and simulated seconds in a second. */
export type Clock = { time: number; rate: number; playing: boolean };
/** Closer than this to the real time, it is the real time. */
const nowMs = 3_000;
export const isLive = ({ time, rate, playing }: Clock) => playing && rate === 1 && Math.abs(time - Date.now()) < nowMs;
export const realTime = (): Clock => ({ time: Date.now(), rate: 1, playing: true });

const number = new Intl.NumberFormat("en-US", { maximumFractionDigits: 0 });
const small = new Intl.NumberFormat("en-US", { maximumSignificantDigits: 2 });
/** Light-seconds in a few digits. */
export const lightSeconds = (value: number) => `${value >= 10 ? number.format(value) : small.format(value)} ls`;

export type View = "orrery" | "map";
/** What the URL says about the view of a system. */
export const readPlace = ({ view, body }: Record<string, unknown>): { view?: View; body?: number } => ({
	view: view === "orrery" || view === "map" ? view : undefined, body: /^\d{1,6}$/.test(String(body ?? "")) ? Number(body) : undefined,
});

/** Whether somebody asked their device for less motion. */
export const stillMotion = () => window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;
/** The zoom of one press of a key, as the logarithm of its factor. */
export const keyZoom = Math.log(zoomStep) * 1.6;

const rememberedScale = "edda.orrery.scale";
/** From when there were two scales. */
const rememberedCompressed = "edda.orrery.compressed";
/** The usual options, with the scale that somebody chose before. */
export function rememberedOptions(): Options {
	try {
		const { localStorage } = window;
		const scale = localStorage.getItem(rememberedScale) ?? (localStorage.getItem(rememberedCompressed) === "1" ? "compressed" : undefined);
		return scale === "larger" || scale === "compressed" ? { ...usualOptions, scale } : usualOptions;
	} catch { return usualOptions; }
}
export function rememberOptions({ scale }: Options) {
	try {
		window.localStorage.removeItem(rememberedCompressed);
		if (scale === usualOptions.scale) window.localStorage.removeItem(rememberedScale);
		else window.localStorage.setItem(rememberedScale, scale);
	} catch { /* The browser may disable persistence. */ }
}

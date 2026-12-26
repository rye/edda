import { useEffect, useState } from "react";
import type { Numeric } from "../feeds";

/** A time as the API gives it: ISO text, or seconds since 1970. */
export type Time = string | Numeric | Date | null | undefined;

export function observedTime(observed?: string | null) {
	// Eddington records an unknown source time as the year-1 sentinel.
	if (!observed || observed.startsWith("0001-")) return undefined;
	// Spansh also emits UTC timestamps with a space separator and no offset.
	const iso = observed.replace(" ", "T").replace(/(\.\d{3})\d+/, "$1");
	const timestamp = Date.parse(/T.*(?:Z|[+-]\d{2}:?\d{2})$/i.test(iso) ? iso : `${iso}Z`);
	return Number.isFinite(timestamp) ? timestamp : undefined;
}

/** Milliseconds since 1970, or undefined if nobody knows. */
export function milliseconds(time: Time) {
	if (time instanceof Date) return time.getTime();
	if (typeof time === "string" && !/^-?\d+(?:\.\d+)?$/.test(time)) return observedTime(time);
	const seconds = time == null ? NaN : Number(time);
	return Number.isFinite(seconds) ? seconds * 1000 : undefined;
}

const units = [["year", 365.25 * 86400], ["month", 30.4375 * 86400], ["day", 86400], ["hour", 3600], ["minute", 60]] as const;
const words = new Intl.RelativeTimeFormat("en", { numeric: "always" });

/** "5 days ago", "in 3 hours" or "just now". */
export function relativeTime(time: number, now: number) {
	const seconds = (time - now) / 1000;
	const unit = units.find(([, length]) => Math.abs(seconds) >= length);
	return unit ? words.format(Math.trunc(seconds / unit[1]), unit[0]) : "just now";
}

/** When something was observed. A time ahead of this clock by more than clock skew says nothing. */
export function pastTime(time: Time, now = Date.now()) {
	const at = milliseconds(time);
	return at === undefined || at > now + 300_000 ? undefined : at;
}
/** The age of an observation in words, or undefined if nobody knows. */
export function ageText(time: Time, now = Date.now()) {
	const at = pastTime(time, now);
	return at === undefined ? undefined : relativeTime(Math.min(at, now), now);
}

export const exactTime = (time: number) => new Date(time).toLocaleString("en", {
	dateStyle: "full", timeStyle: "medium", timeZone: "UTC",
}) + " UTC";

const watchers = new Set<() => void>();
let timer: ReturnType<typeof setInterval> | undefined;

/** The time, renewed twice a minute. All users share one timer. */
export function useNow() {
	const [now, setNow] = useState(Date.now);
	useEffect(() => {
		const renew = () => setNow(Date.now());
		watchers.add(renew);
		timer ??= setInterval(() => watchers.forEach(renew => renew()), 30_000);
		return () => {
			watchers.delete(renew);
			if (watchers.size) return;
			clearInterval(timer);
			timer = undefined;
		};
	}, []);
	return now;
}

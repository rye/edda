import { exactTime, milliseconds, relativeTime, useNow, type Time } from "./time";

/** "5 days ago", with the exact time on hover. Nobody has to know the time: then it says `unknown`. */
export function Ago({ time, unknown = "Unknown", className }: { time: Time; unknown?: string; className?: string }) {
	const now = useNow();
	const at = milliseconds(time);
	if (at === undefined) return <span className={className}>{unknown}</span>;
	return <time className={className} dateTime={new Date(at).toISOString()} title={exactTime(at)}>{relativeTime(at, now)}</time>;
}

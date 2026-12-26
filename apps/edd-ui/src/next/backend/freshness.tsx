import { duration, FEED_STALE_SECONDS } from "../eddn-health";
import { statusLabel, type Feed } from "../feeds";
import { Ago, Loading, Notice, useNow, type Time } from "../ui";

/** How old a report is, for the quiet note of a panel. */
export const Updated = ({ data }: { data?: Feed }) => data?.sampled_at_unix == null ? null : <>Updated <Ago time={data.sampled_at_unix} /></>;

/** The time as an age, or nothing, so that a list of facts can say that it is unknown in its own way. */
export const since = (time?: Time) => time == null ? undefined : <Ago time={time} />;

/** What to do about a report that the server cannot give. */
const remedies: Record<string, string> = {
	migration_required: "The database is older than this version. Run eddington galaxy migrate.",
	permission_required: "The dashboard's database login may not read it.",
	not_configured: "The dashboard has no database connection.",
};

/**
 * Says that a report is on its way, missing or old, and nothing while it is current.
 * An old report stays on the page, so this also says how old it is.
 */
export function FeedNotice({ data, status, subject, remedy, lines = 4 }: {
	data?: Feed; status?: string; /** Such as "The storage report". */ subject: string; remedy?: string; lines?: number;
}) {
	const now = useNow();
	if (!data && !status) return <Loading label="Loading…" lines={lines} />;
	if (data?.status !== "available") {
		const known = remedy ?? (data && remedies[data.status]);
		return <Notice tone="danger">{subject} cannot be read. {known
			?? `${data && data.status !== "unavailable" ? `${statusLabel(data.status)}. ` : ""}This page keeps trying. If it stays like this, check the API server and its database.`}</Notice>;
	}
	// When the response arrived is on this browser's clock. The sample time may be on another.
	const since = data.received_at_ms ?? Number(data.sampled_at_unix) * 1000;
	const age = Math.max(0, (Math.max(now, Date.now()) - since) / 1000);
	if (!status && !(data.sampled_at_unix != null && age > FEED_STALE_SECONDS)) return null;
	return <Notice tone="warn">{status ? "The last request failed" : "No newer report has arrived"}, so {subject.toLowerCase()} is from {Number.isFinite(age) ? `${duration(age)} ago` : "an unknown time"}. This page keeps trying.</Notice>;
}

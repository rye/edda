import type { ReactNode } from "react";
import { statusLabel, time, type Feed } from "./feeds";

export function FeedStatus({ data, status }: { data?: Feed; status?: string }) {
	const sampled = data?.sampled_at_unix;
	const stale = sampled != null && (Date.now() / 1000 - Number(sampled) > 30
		|| (Boolean(status) && data?.status === "available"));
	const state = status ?? (data ? statusLabel(data.status) : "Loading…");
	const note = stale ? `${state} · stale` : state;
	return <p className="feed-status" role="status" title={note}>
		<span>{note}</span><span>Sampled {time(sampled)}</span>
	</p>;
}

export function Metrics({ values }: { values: [string, ReactNode][] }) {
	return <dl className="metrics">{values.map(([label, value]) =>
		<div key={label}><dt>{label}</dt><dd title={typeof value === "string" ? value : undefined}>{value}</dd></div>)}</dl>;
}

import type { ReactNode } from "react";

export function Metrics({ values }: { values: [string, ReactNode][] }) {
	return <dl className="metrics">{values.map(([label, value]) =>
		<div key={label}><dt>{label}</dt><dd title={typeof value === "string" ? value : undefined}>{value}</dd></div>)}</dl>;
}

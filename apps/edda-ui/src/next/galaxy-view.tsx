import { Link } from "@tanstack/react-router";
import { useEffect, useMemo, useState, type ReactNode } from "react";
import { CoverageTimeline } from "./coverage-timeline";
import { Density, type ColorProps, type DirectoryMap } from "./density-figure";
import { colorStorageKey, defaultColors, readColors } from "./density-map";
import { number, type CoverageFeed, type ImportFeed, type Snapshot } from "./feeds";
import { FeedStatus, Metrics } from "./shared";
import { CellSystems, SystemInspector, systemPosition, useSystemRecord, useSystemSelection, type MapCell } from "./system-directory";

function SnapshotCard({ kind, snapshot, colors, setColors, marker, inspectCell }: { kind: "import" | "store"; snapshot?: Snapshot } & ColorProps & DirectoryMap) {
	const data = [1, 2].includes(Number(snapshot?.data?.schema)) ? snapshot?.data : undefined;
	const gap = snapshot?.resumed_gap_ordinals;
	const chain = data?.spansh_coverage?.chain;
	const nominalEnd = data?.spansh_coverage?.nominal_covered_until;
	return <section className="panel" data-snapshot={kind}>
		<h2>{kind === "store" ? "Store snapshot" : "Import snapshot"}</h2>
		<p className="caption" title={snapshot?.source}>{snapshot ? [
			snapshot.source, snapshot.complete ? "Complete" : "Incomplete", snapshot.observed_at,
		].filter(Boolean).join(" · ") : "No snapshot"}</p>
		<Metrics values={[
			["Systems", number(data?.systems)], ["Populated", number(data?.populated)],
			["Population unknown", number(data?.population_unknown)], ["People", number(data?.people)],
			["Ordinal", number(snapshot?.ordinal)],
		]} />
		<p className="caption">{snapshot && !data ? "Unsupported snapshot schema" :
			[gap != null && BigInt(gap) > 0n ? `${number(gap)} earlier ordinals omitted` : "",
				data?.truncated ? "Truncated snapshot" : ""].filter(Boolean).join(" · ") || " "}</p>
		{chain && <section>
			<h3>Spansh coverage</h3>
			<Metrics values={[
				["Baseline", chain.baseline_status],
				["Anchor artifact", chain.anchor?.artifact ?? "—"],
				["Continuous since", chain.continuous_since ?? "—"],
				["Covered until", chain.covered_until ?? "—"],
				...nominalEnd && nominalEnd !== chain.covered_until
					? [["Nominal end", nominalEnd] as [string, string]] : [],
			]} />
			{chain.gaps.length > 0 && <details>
				<summary>Gaps ({chain.gaps.length})</summary>
				<ul>{chain.gaps.map(({ from, until }) => <li key={from}>{from} to {until}</li>)}</ul>
			</details>}
		</section>}
		<Density live={kind === "store"} data={data} colors={colors} setColors={setColors} marker={marker}
			inspectCell={inspectCell && (cell => inspectCell({ ...cell, observed: cell.observed ?? snapshot?.observed_at }))} />
	</section>;
}

type CoverageProps = { data?: CoverageFeed; status?: string; imports?: ImportFeed };

export function GalaxyDirectoryView(props: CoverageProps) {
	const { available, address, invalid, summary, revision, select } = useSystemSelection();
	const record = useSystemRecord(available ? address : undefined);
	const [cell, setCell] = useState<MapCell>();
	const { x, z } = systemPosition(record.data, summary);
	const name = record.data?.name ?? summary?.name ?? address;
	// A stable marker keeps the map geometry memoized between renders.
	const marker = useMemo(() => address && name && x !== undefined && z !== undefined ?
		{ address, x, z, revision, name } : undefined, [address, x, z, revision, name]);
	const sidebar = <>
		{(address || invalid) && <SystemInspector address={address} summary={summary} record={record} close={() => select()} />}
		{cell && <CellSystems cell={cell} select={select} close={() => setCell(undefined)} />}
	</>;
	const explore = <p className="caption explorer-link"><Link to="/explorer" search={address ? { system: address } : {}}>
		Open the full-screen explorer{address ? " at the selected system" : ""}</Link> · 2D and 3D, systems not seen in months</p>;
	return <GalaxyView {...props} marker={marker} inspectCell={available ? setCell : undefined} explore={explore}
		sidebar={available && (address || invalid || cell) ? sidebar : undefined} />;
}

export function GalaxyView({ data, status, imports, marker, inspectCell, sidebar, explore }:
	CoverageProps & DirectoryMap & { sidebar?: ReactNode; explore?: ReactNode }) {
	const [colors, setColors] = useState(() => {
		try { return readColors(window.localStorage); }
		catch { return defaultColors; }
	});
	useEffect(() => {
		try { window.localStorage.setItem(colorStorageKey, JSON.stringify(colors)); }
		catch { /* Storage can be unavailable. */ }
	}, [colors]);
	return <section aria-labelledby="galaxy-heading">
		<h1 id="galaxy-heading">Galaxy coverage</h1>
		{explore}
		<FeedStatus data={data} status={status} />
		<CoverageTimeline imports={imports} coverage={data} />
		<div className={sidebar ? "galaxy-exploration" : undefined}>
			<div className="snapshots">
				<SnapshotCard kind="store" snapshot={data?.snapshots?.store} colors={colors} setColors={setColors}
					marker={marker} inspectCell={inspectCell} />
				<SnapshotCard kind="import" snapshot={data?.snapshots?.import} colors={colors} setColors={setColors}
					marker={marker} inspectCell={inspectCell} />
			</div>
			{sidebar && <aside className="galaxy-sidebar" aria-label="Galaxy exploration">{sidebar}</aside>}
		</div>
	</section>;
}

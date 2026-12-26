import { Link } from "@tanstack/react-router";
import { useMemo, useState, type ReactNode } from "react";
import { CoverageTimeline } from "./coverage-timeline";
import { Density, useDensityColors, type DirectoryMap } from "./density-figure";
import { supportedData, type CoverageFeed, type EddnStatusFeed, type ImportFeed } from "./feeds";
import { FeedStatus } from "./shared";
import { CellSystems, SystemInspector, systemPosition, useSystemRecord, useSystemSelection, type MapCell } from "./system-directory";

type CoverageProps = { data?: CoverageFeed; status?: string; timeline?: boolean; imports?: ImportFeed; eddn?: EddnStatusFeed; eddnError?: string };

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

export function GalaxyView({ data, status, timeline = true, imports, eddn, eddnError, marker, inspectCell, sidebar, explore }:
	CoverageProps & DirectoryMap & { sidebar?: ReactNode; explore?: ReactNode }) {
	const colors = useDensityColors();
	const store = data?.snapshots?.store;
	const map = supportedData(store);
	return <section aria-labelledby="galaxy-heading">
		<h1 id="galaxy-heading">Galaxy coverage</h1>
		{explore}
		<FeedStatus data={data} status={status} />
		{timeline && <CoverageTimeline imports={imports} coverage={data} eddn={eddn} eddnError={eddnError} />}
		<div className={sidebar ? "galaxy-exploration" : undefined}>
			<section className="panel galaxy-density" aria-label="System density">
				<Density data={map} {...colors} marker={marker}
					inspectCell={inspectCell && (cell => inspectCell({ ...cell, observed: cell.observed ?? store?.observed_at }))} />
				<p className="caption">{!store ? "No store snapshot" : !map ? "Unsupported snapshot schema"
					: `Store observed ${store.observed_at}${map.truncated ? " · Truncated snapshot" : ""}`}</p>
			</section>
			{sidebar && <aside className="galaxy-sidebar" aria-label="Galaxy exploration">{sidebar}</aside>}
		</div>
	</section>;
}

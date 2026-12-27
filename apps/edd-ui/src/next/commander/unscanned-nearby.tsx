/** The places near the commander with the most stars that nobody shared a scan of. */
import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useContext, useMemo } from "react";
import { ly, nameOf, plural } from "../explorer/expedition/words";
import { pocketLy, pocketsNear, type NamedPocket } from "../explorer/pockets";
import { TileCache } from "../explorer/tile-cache";
import { explorerFeedPath, tileFetcher } from "../explorer/tile-fetch";
import { parseExplorerFeed } from "../explorer/tile-format";
import { knowsScans } from "../explorer/unscanned";
import { encodeViewSearch } from "../explorer/url-state";
import { readJson } from "../feeds";
import { useCommanderPlace } from "../places/api";
import { runSearch } from "../search-api";
import { sessionContext } from "../access";
import { ButtonLink, CopyButton, Icon, Panel } from "../ui";
import styles from "./commander.module.css";

/** Shows nothing at all while nobody knows where the commander is, or without a map with single systems. */
export function UnscannedNearby() {
	const credentials = useContext(sessionContext), place = useCommanderPlace();
	// The same position arrives again and again.
	const at = place?.position, center = useMemo(() => at, [at?.x, at?.y, at?.z]);
	const { data } = useQuery({
		queryKey: ["unscanned-nearby", credentials.revision, center?.x, center?.y, center?.z], enabled: !!center,
		queryFn: async ({ signal }) => {
			const feed = parseExplorerFeed(await readJson<unknown>(explorerFeedPath, signal, credentials.token));
			if (feed.status !== "available") return null;
			// The browser keeps the tiles, so nothing is read twice while the commander moves around.
			const cache = new TileCache(feed.generation, feed.format, tileFetcher(credentials.token, () => {}));
			try {
				const nearby = await pocketsNear({ center: center!, manifest: feed.manifest, loadTile: key => { signal.throwIfAborted(); return cache.load(key); } }, request => runSearch(request, signal, credentials));
				return { ...nearby, whole: knowsScans(feed.manifest) };
			} finally { cache.dispose(); }
		},
		staleTime: 10 * 60_000, gcTime: 30 * 60_000, retry: false, refetchOnWindowFocus: false, refetchOnReconnect: false,
	});
	if (!data) return null;
	return <Panel title="Unscanned nearby" note="Nobody has shared a scan of these stars. Others may have been there, so a first discovery is a chance and not a promise.">
		{data.pockets.length ? <ul className={styles.tasks}>{data.pockets.map(pocket => <Spot key={pocket.target.address} pocket={pocket} />)}</ul>
			: <p className={styles.quiet}>None within {ly(Math.floor(data.withinLy))} of you. <Link to="/explorer" search={{ layer: "potential" } as never}>Look on the map</Link> for places farther away.</p>}
		{!data.whole && <p className={styles.trust}>The map wasn’t updated for this yet, so only stars that are known from plotted routes are here.</p>}
	</Panel>;
}

function Spot({ pocket: { stars, distanceLy, target } }: { pocket: NamedPocket }) {
	const view = encodeViewSearch({ camera: { mode: "3d", target: target.position, distance: 120, yaw: 20, pitch: 30 }, age: null, layer: "potential", system: target.address! });
	return <li><Icon name="telescope" size="1.6rem" /><div>
		<strong>{plural(stars, "star")} without a scan</strong>
		<span>{ly(distanceLy)} from you · {stars > 1 && `within ${pocketLy} ly of `}{nameOf(target)}{target.name && <> <CopyButton text={target.name} /></>}</span>
	</div><ButtonLink icon="orbit" to="/explorer" search={view as never}>Show on the map</ButtonLink></li>;
}

/** The places near the commander with the most stars that nobody shared a scan of. */
import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useContext, useEffect, useMemo } from "react";
import { ly, nameOf, plural } from "../explorer/expedition/words";
import { pocketLy, pocketReachLy, pocketsNear, type NamedPocket } from "../explorer/pockets";
import { TileCache } from "../explorer/tile-cache";
import { readExplorerFeed, tileFetcher } from "../explorer/tile-fetch";
import { knowsScans } from "../explorer/unscanned";
import { encodeViewSearch } from "../explorer/url-state";
import { ReaderRefused } from "../feeds";
import { useCommanderPlace } from "../places/api";
import { runSearch, SearchFailure } from "../search-api";
import { sessionContext } from "../access";
import { ButtonLink, CopyButton, Icon, Panel } from "../ui";
import styles from "./commander.module.css";

/** Shows nothing at all while nobody knows where the commander is, or without a map with single systems. */
export function UnscannedNearby() {
	const credentials = useContext(sessionContext), { revision, commander, onRefused } = credentials, place = useCommanderPlace();
	// The same position arrives again and again.
	const at = place?.position, center = useMemo(() => at, [at?.x, at?.y, at?.z]);
	const { data, error, isPlaceholderData: old } = useQuery({
		queryKey: ["unscanned-nearby", revision, commander, center?.x, center?.y, center?.z], enabled: !!center,
		queryFn: async ({ signal }) => {
			const feed = await readExplorerFeed(signal, credentials.token);
			if (feed.status !== "available") return null;
			// The browser keeps the tiles, so nothing is read twice while the commander moves around.
			const cache = new TileCache(feed.generation, feed.format, tileFetcher(credentials.token, () => {}));
			try {
				const nearby = await pocketsNear({ center: center!, manifest: feed.manifest, loadTile: key => { signal.throwIfAborted(); return cache.load(key); } }, request => runSearch(request, signal, credentials));
				return { ...nearby, whole: knowsScans(feed.manifest) };
			} finally { cache.dispose(); }
		},
		staleTime: 10 * 60_000, gcTime: 30 * 60_000, retry: false, refetchOnWindowFocus: false, refetchOnReconnect: false,
		// After a jump, the last pockets stay until the new ones are there.
		placeholderData: (last, query) => query?.queryKey[1] === revision && query.queryKey[2] === commander ? last : undefined,
	});
	const refused = error instanceof ReaderRefused || error instanceof SearchFailure && error.reason === "unauthorized";
	useEffect(() => { if (refused) onRefused?.(); }, [refused, onRefused]);
	if (!center || !data) return null;
	const within = ly(Math.floor(data.withinLy)), short = data.withinLy < pocketReachLy;
	return <Panel title="Unscanned nearby" note="Nobody has shared a scan of these stars. Others may have been there, so a first discovery is a chance and not a promise.">
		{data.pockets.length ? <ul className={styles.tasks}>{data.pockets.map(pocket => <Spot key={pocket.target.address} pocket={pocket} from={old ? "from your last position" : "from you"} />)}</ul>
			: <p className={styles.quiet}>{data.gap ? `None found within ${within}, but a part of the map could not be read.` : `None within ${within} of ${old ? "your last position" : "you"}.`} <Link to="/explorer" search={{ layer: "potential" } as never}>Look on the map</Link> for places farther away.</p>}
		{old && <p className={styles.trust}>Looking around your new position…</p>}
		{data.pockets.length > 0 && (short || data.gap) && <p className={styles.trust}>{short && `So many stars are known here that only those within ${within} were looked at. `}{data.gap && "A part of the map could not be read, so some places can be missing."}</p>}
		{!data.whole && <p className={styles.trust}>The map wasn’t updated for this yet, so only stars without a dated visit are here.</p>}
	</Panel>;
}

function Spot({ pocket: { stars, distanceLy, target }, from }: { pocket: NamedPocket; /** What the distance is from. */ from: string }) {
	const view = encodeViewSearch({ camera: { mode: "3d", target: target.position, distance: 120, yaw: 20, pitch: 30 }, age: null, layer: "potential", system: target.address! });
	return <li><Icon name="telescope" size="1.6rem" /><div>
		<strong>{plural(stars, "star")} without a scan</strong>
		<span>{ly(distanceLy)} {from} · {stars > 1 && `within ${pocketLy} ly of `}{nameOf(target)}{target.name && <> <CopyButton text={target.name} /></>}</span>
	</div><ButtonLink icon="orbit" aria-label={`Show on the map: ${nameOf(target)}`} to="/explorer" search={view as never}>Show on the map</ButtonLink></li>;
}

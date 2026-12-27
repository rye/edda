// The most urgent things that a commander can do nearby for the ones they support, on the Commander page.
import { useQuery } from "@tanstack/react-query";
import { useContext, useEffect, useMemo } from "react";
import { sessionContext } from "../access";
import commander from "../commander/commander.module.css";
import { useCommanderPlace } from "../places/api";
import { runSearch, SearchFailure } from "../search-api";
import { ly } from "../search-colony";
import { emptyDraft, encodeSearch, readDraft } from "../search-fields";
import { icons, politics } from "../search-politics";
import { heading, task, type Opportunity } from "../search-opportunity";
import { Ago, ButtonLink, Icon, Loading, Panel, SystemName } from "../ui";
import { started } from "./fill";
import { PledgeSuggestion } from "./panel";
import { useStances } from "./state";

const most = 3;

/** Shows nothing while there is no list and the journal has no pledge to suggest, or while nobody knows where the commander is. */
export function OpportunitiesNearby() {
	const credentials = useContext(sessionContext), { revision, onRefused } = credentials, place = useCommanderPlace(), stances = useStances();
	const draft = useMemo(() => started(politics.fields, { ...emptyDraft(politics), include_outdated: "false" }, stances), [stances]);
	const at = place?.position, isReady = stances !== undefined && stances.list.length > 0 && at !== undefined;
	const request = useMemo(() => {
		if (!isReady) return undefined;
		const { path, body } = politics.request(readDraft(politics, draft).values, [at!.x, at!.y, at!.z]);
		return { path, body: { ...body, limit: most } };
	}, [isReady, draft, at?.x, at?.y, at?.z]);
	const { data, error } = useQuery({
		queryKey: ["opportunities-nearby", revision, request], enabled: request !== undefined,
		queryFn: ({ signal }) => runSearch(request!, signal, credentials),
		staleTime: 10 * 60_000, gcTime: 30 * 60_000, retry: false, refetchOnWindowFocus: false, refetchOnReconnect: false,
	});
	const refused = error instanceof SearchFailure && error.reason === "unauthorized";
	useEffect(() => { if (refused) onRefused?.(); }, [refused, onRefused]);
	if (!isReady) return <PledgeSuggestion />;
	const found = data === undefined ? undefined : politics.rows(data, {}).flatMap(({ opportunity }) => opportunity ?? []).slice(0, most);
	return <Panel title="Where you can help" note="The most urgent for the ones you support or oppose, within 100 ly of you."
		actions={<ButtonLink look="quiet" to="/search" search={encodeSearch(politics, { ...draft, include_outdated: "true" }) as never}>See all</ButtonLink>}>
		<PledgeSuggestion />
		{found?.length ? <ul className={commander.tasks}>{found.map(one => <Spot key={one.id} found={one} />)}</ul>
			: found ? <p className={commander.quiet}>Nothing was reported lately that needs you here. Older reports are in the search.</p>
				: error ? <p className={commander.quiet}>Not available right now.</p> : <Loading label="Looking around" />}
	</Panel>;
}

const Spot = ({ found }: { found: Opportunity }) => <li><Icon name={icons[found.kind]} size="1.6rem" /><div>
	<strong>{task(found)}</strong>
	<span><SystemName name={found.name ?? "Unnamed system"} address={found.address} /> · {heading(found)} · {ly(found.distance_ly)} away · Reported <Ago time={found.reported_at} /></span>
</div><ButtonLink to="/system/$address" params={{ address: found.address }} aria-label={`Open ${found.name ?? "the system"}`}>Open system</ButtonLink></li>;

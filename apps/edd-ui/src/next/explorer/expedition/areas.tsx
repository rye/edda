// Where more systems are likely, apart from the trip: these areas have no star with a known place in them.
import { useInfiniteQuery, useMutation } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { number, type Credentials } from "../../feeds";
import { failures, runSearch, SearchFailure } from "../../search-api";
import { Badge, Button, CopyButton } from "../../ui";
import { gapRequest, parseNames, ranked, type Potential, type SizeClass } from "../potential";
import { boundsText, type PotentialReading } from "../potential-panel";
import { pointsOf, reach, type Lead, type Place } from "./leads";
import { leastJumps } from "./planner";
import { checkRequest, confirmedLeads } from "./read";
import { findsText, nameOf, plural } from "./words";
import styles from "./panel.module.css";

/** Areas listed. The potential panel has all of them. */
const listed = 5;

export const failureText = (error: unknown) => {
	const { title, next } = failures[error instanceof SearchFailure ? error.reason : "unavailable"];
	return `${title} ${next}`;
};

function Candidates({ cube, size, credentials, planned, add }: { cube: Potential; size: SizeClass; credentials: Credentials; planned: ReadonlySet<string>; add: (lead: Lead) => void }) {
	const query = useInfiniteQuery({
		queryKey: ["explorer-names", credentials.revision, size, cube.low, cube.high],
		queryFn: async ({ signal, pageParam }) => parseNames(await runSearch(gapRequest(cube, size, pageParam), signal, credentials)),
		initialPageParam: undefined as string | undefined, getNextPageParam: last => last.continueAt,
		staleTime: 300_000, gcTime: 300_000, networkMode: "always", refetchOnWindowFocus: false, refetchOnReconnect: false, retry: false,
	});
	const candidates = (query.data?.pages ?? []).flatMap(({ cubes }) => cubes.flatMap(({ candidates }) => candidates)).filter(({ names }) => names.length);
	const check = useMutation({
		mutationFn: async (addresses: readonly string[]) => {
			const found: Lead[] = [];
			// One request takes 100.
			for (let from = 0; from < addresses.length; from += 100) {
				const asked = addresses.slice(from, from + 100);
				found.push(...confirmedLeads(await runSearch(checkRequest(asked), AbortSignal.timeout(30_000), credentials), asked));
			}
			return { found: new Map(found.map(lead => [lead.address, lead])), asked: new Set(addresses) };
		},
		networkMode: "always",
	});
	const error = query.error ?? check.error, refused = error instanceof SearchFailure && error.reason === "unauthorized";
	useEffect(() => { if (refused) credentials.onRefused?.(); }, [refused]);
	const found = check.data?.found;
	return <div className={styles.candidates}>
		<p className="caption" role="status">{query.isFetching ? "Looking up names…" : error ? failureText(error)
			: !candidates.length ? "There is no name to suggest here."
			: check.isPending ? "Asking the catalog…"
			: found ? `${found.size ? number(found.size) : "None"} of ${number(check.data!.asked.size)} ${found.size === 1 ? "is" : "are"} in the catalog now.`
			: `${number(candidates.length)} ${candidates.length === 1 ? "name" : "names"} to try${query.hasNextPage ? " so far" : ""}. Nobody has confirmed that these systems exist.`}</p>
		{candidates.length > 0 && <ul>{candidates.map(({ address, names }) => {
			const lead = found?.get(address);
			return <li key={address}>
				{names.map((name, i) => <span key={name}>{i > 0 && <small>or </small>}{name}<CopyButton text={name} /></span>)}
				{!lead ? <Badge tone="warn">Not verified</Badge> : <>
					<Badge tone="ok">In the catalog</Badge>
					{planned.has(address) ? <small>In the targets</small> : pointsOf(lead.finds) > 0
						? <><Button onClick={() => add(lead)}>Add to the targets</Button><small>{findsText(lead.finds).join(", ")}</small></> : <small>Nothing is missing there.</small>}
				</>}
			</li>;
		})}</ul>}
		{candidates.length > 0 && <p className="readout">Copy a name into the galaxy map of the game. If the system is there, plot a route to it with the collector running. Once the collector has sent the route, the catalog has the real position.</p>}
		<div className="controls">
			{candidates.length > 0 && <Button disabled={check.isPending} onClick={() => check.mutate(candidates.map(({ address }) => address))}>{found ? "Ask the catalog again" : "Ask the catalog"}</Button>}
			{query.hasNextPage && <Button disabled={query.isFetching} onClick={() => void query.fetchNextPage()}>More names</Button>}
			{query.error && <Button onClick={() => void query.refetch()}>Try again</Button>}
		</div>
	</div>;
}

export function Areas({ reading, size, credentials, from, rangeLy, planned, add }: {
	reading: PotentialReading;
	size: SizeClass;
	credentials: Credentials;
	/** The start and the stops of the trip, each with what it is called in the list. */
	from: readonly { place: Place; label: string }[];
	rangeLy?: number;
	planned: ReadonlySet<string>;
	add: (lead: Lead) => void;
}) {
	const [open, setOpen] = useState<string>();
	const best = reading.answer ? ranked(reading.answer.cubes).filter(({ additional }) => additional!.expected >= 1) : [];
	return <section className={styles.areas}>
		<h3>Unverified areas</h3>
		<p className="readout">More systems are likely here, but nobody knows where in an area they are. So no area is in the plan or in its points.</p>
		{!reading.answer && <p className="caption" role="status">{reading.waiting ? "Estimating…" : reading.error ? failureText(reading.error)
			: "Color the map by exploration potential to see the areas."}</p>}
		{reading.answer && !best.length && <p className="caption">No estimate says that systems are missing here. Too little evidence does not mean that none are.</p>}
		{best.length > 0 && <ol>{best.slice(0, listed).map(cube => {
			const near = from.map(({ place, label }) => ({ label, place, ...reach(cube, place.position) })).sort((a, b) => a.least - b.least)[0];
			return <li key={cube.id}>
				<strong>About {number(cube.additional!.expected, 0)} more systems</strong> {!cube.supported && <Badge tone="warn">Little evidence</Badge>}
				<small>Likely {number(cube.additional!.low)} to {number(cube.additional!.high)}, somewhere in {boundsText(cube)}</small>
				{near && <small>{number(near.least, 0)} to {number(near.most, 0)} ly from {near.label}, {nameOf(near.place)}{rangeLy ? `: at least ${plural(Math.max(1, leastJumps(near.least, rangeLy)), "jump")}` : ""}</small>}
				{open === cube.id ? <Candidates cube={cube} size={size} credentials={credentials} planned={planned} add={add} />
					: !!cube.gaps && <Button onClick={() => setOpen(cube.id)}>Names to try</Button>}
			</li>;
		})}</ol>}
	</section>;
}

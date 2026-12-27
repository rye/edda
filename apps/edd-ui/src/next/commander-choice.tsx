import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { createContext, useContext, useEffect, useMemo, useState, type ReactNode } from "react";
import { sessionContext } from "./access";
import { FeedHttpError, ReaderRefused, readJson } from "./feeds";

export const commandersPath = "/v1/dashboard/commanders";
const rememberedCommander = "eddington.commander";

interface Commander { id: string; name: string; is_available: boolean }
interface Choice { commanders: Commander[]; chosen?: string; choose: (id: string) => void }

const choiceContext = createContext<Choice>({ commanders: [], choose: () => {} });

function savedCommander() {
	try { return localStorage.getItem(rememberedCommander) ?? undefined; } catch { return undefined; }
}

/**
 * Picks the commander that every page below is about. A request names the
 * commander only if there are several, so an API with one needs no choice.
 */
export function CommanderAccess({ children }: { children: ReactNode }) {
	const session = useContext(sessionContext);
	const { token, revision, onRefused } = session;
	const [saved, save] = useState(savedCommander);
	const query = useQuery({
		queryKey: ["commanders", revision],
		queryFn: async ({ signal }) => {
			try {
				return (await readJson<{ commanders: Commander[] }>(commandersPath, signal, token)).commanders;
			} catch (error) {
				// An older API serves one commander and has no list.
				if (error instanceof FeedHttpError && error.status === 404) return [];
				throw error;
			}
		},
		placeholderData: keepPreviousData,
		// A restarted API can have other commanders.
		refetchOnWindowFocus: query => !(query.state.error instanceof ReaderRefused),
		refetchInterval: query => query.state.error instanceof ReaderRefused ? false
			: query.state.status === "error" ? 5000 : 60000,
	});
	const refused = query.error instanceof ReaderRefused;
	useEffect(() => {
		if (refused) onRefused?.();
	}, [refused, onRefused]);
	const commanders = query.data;
	const several = commanders && commanders.length > 1;
	const chosen = several
		? (commanders.find(({ id }) => id === saved) ?? commanders.find(row => row.is_available) ?? commanders[0]).id : undefined;
	const choice = useMemo((): Choice => ({
		commanders: commanders ?? [], chosen,
		choose(id) {
			try { localStorage.setItem(rememberedCommander, id); } catch { /* The browser may disable persistence. */ }
			save(id);
		},
	}), [commanders, chosen]);
	// Naming the commander in the revision keeps what is loaded for one from showing for another.
	const isWithoutCommander = commanders?.length === 0;
	const credentials = useMemo(() => ({ ...session, commander: chosen, isWithoutCommander, revision: chosen === undefined ? revision : `${revision} ${chosen}` }),
		[session, chosen, isWithoutCommander, revision]);
	// Most pages work without the list, so its failure must not hide them. A retry resets the error, but not this count.
	if (!commanders && !query.errorUpdateCount) return <p role="status">Loading commanders…</p>;
	return <choiceContext.Provider value={choice}>
		<sessionContext.Provider value={credentials}>{children}</sessionContext.Provider>
	</choiceContext.Provider>;
}

/** Shows nothing while there is only one commander. */
export function CommanderSelect() {
	const { commanders, chosen, choose } = useContext(choiceContext);
	if (!chosen) return null;
	return <label className="commander-select"><span>Commander</span>
		<select value={chosen} onChange={event => choose(event.target.value)}>
			{commanders.map(({ id, name, is_available }) =>
				<option key={id} value={id}>{is_available ? name : `${name} (unavailable)`}</option>)}
		</select>
	</label>;
}

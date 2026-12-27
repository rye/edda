// The names that the filters of the API know. They are lists of public words, read once.
import { useQuery } from "@tanstack/react-query";
import { useContext } from "react";
import { sessionContext } from "./access";
import { whenBusy } from "./private-reads";
import { listTerms } from "./search-api";

export type Terms = "commodity" | "module" | "ship";

export function useTerms(vocabulary: Terms, enabled = true) {
	const { token, revision } = useContext(sessionContext);
	return useQuery({
		queryKey: ["search-terms", revision, vocabulary], enabled,
		queryFn: ({ signal }) => listTerms(vocabulary, signal, token),
		staleTime: Infinity, ...whenBusy, refetchOnWindowFocus: false, refetchOnReconnect: false,
	});
}

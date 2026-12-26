import { useCallback, useState } from "react";

/** Keeps what a page had to say when its session was refused, because the page itself is gone then. */
export function useRefusalNote() {
	const [note, setNote] = useState<string>();
	const keep = useCallback((next?: string) => { if (next) setNote(next); }, []);
	const clear = useCallback(() => setNote(undefined), []);
	return { keep, clear, note: note && <p role="alert">{note} <button type="button" onClick={clear}>Close</button></p> };
}

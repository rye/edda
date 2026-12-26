import { useQuery } from "@tanstack/react-query";
import { useEffect } from "react";
import { parseExact, ReaderRefused, type Credentials, type Numeric } from "./feeds";

export interface CaptureSnapshot {
	running: boolean;
	connected: boolean;
	last_frame_at: string | null;
	channel_depth_bytes: Numeric;
	dropped_messages: Numeric;
	loss_events: Numeric;
	failed: boolean;
	last_error: string | null;
	restarts: Numeric;
	next_retry_at: string | null;
	/** Since when running capture waits for storage. Absent from older servers. */
	storage_retrying_since?: string | null;
}

/** An absent endpoint or disabled capture has no status to display. */
export async function readCaptureStatus(signal: AbortSignal, token?: string): Promise<CaptureSnapshot | null> {
	const response = await fetch("/v1/dashboard/eddn/capture", {
		signal,
		credentials: "same-origin",
		cache: "no-store",
		redirect: "error",
		headers: token ? { authorization: `Bearer ${token}` } : undefined,
	});
	if (response.status === 404) return null;
	if (response.status === 401 || response.status === 403) throw new ReaderRefused();
	if (!response.ok) throw new Error(`Capture status request failed (HTTP ${response.status})`);
	return parseExact<CaptureSnapshot | null>(await response.text());
}

export function captureRetryDelay(attempt: number) {
	return Math.min(1000 * 2 ** attempt, 60_000);
}

function canRefresh({ state }: { state: { data: CaptureSnapshot | null | undefined; error: Error | null } }) {
	return state.data !== null && !(state.error instanceof ReaderRefused);
}

export function useCaptureStatus({ token, revision, onRefused }: Credentials) {
	const query = useQuery({
		queryKey: ["eddn-capture", revision],
		queryFn: ({ signal }) => readCaptureStatus(signal, token),
		retry: (_, error) => !(error instanceof ReaderRefused),
		retryDelay: captureRetryDelay,
		refetchInterval: current => canRefresh(current) && current.state.fetchStatus === "idle" ? 1000 : false,
		refetchOnWindowFocus: canRefresh,
		refetchOnReconnect: canRefresh,
		refetchOnMount: canRefresh,
		refetchIntervalInBackground: false,
	});
	const refused = query.error instanceof ReaderRefused;
	useEffect(() => {
		if (refused) onRefused?.();
	}, [refused, onRefused]);
	return { capture: query.data, receivedAt: query.dataUpdatedAt, retrying: query.failureCount > 0 && !refused };
}

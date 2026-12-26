import { parseExact, ReaderRefused } from "./feeds";

const frameLimit = 2 * 1024 * 1024;

export async function readStream<T>(path: string, signal: AbortSignal, token: string | undefined,
	onMessage: (message: T) => void, filter?: string) {
	const response = await fetch(path, {
		signal, cache: "no-store", credentials: "same-origin", redirect: "error",
		headers: token ? { authorization: `Bearer ${token}` } : undefined,
	});
	if (response.status === 401 || response.status === 403) {
		await response.body?.cancel();
		throw new ReaderRefused();
	}
	if (!response.ok || !response.body || !response.headers.get("content-type")?.includes("text/event-stream")) {
		await response.body?.cancel();
		throw new Error("Event stream unavailable");
	}
	const reader = response.body.getReader();
	const decoder = new TextDecoder();
	let buffer = "", event = "", size = 0;
	let data: string[] = [];
	try {
		while (!signal.aborted) {
			const { value, done } = await reader.read();
			if (done) throw new Error("Stream closed");
			buffer += decoder.decode(value, { stream: true });
			let end: number;
			while (!signal.aborted && (end = buffer.indexOf("\n")) !== -1) {
				if (end > frameLimit) throw new Error("Event frame exceeds inspector limit");
				const line = buffer.slice(0, end).replace(/\r$/, "");
				buffer = buffer.slice(end + 1);
				if (!line) {
					if (data.length && (!filter || event === filter)) onMessage(parseExact<T>(data.join("\n")));
					data = [];
					event = "";
					size = 0;
				} else if (line.startsWith("event:")) {
					event = line.slice(6).replace(/^ /, "");
				} else if (line.startsWith("data:")) {
					size += line.length + 1;
					if (size > frameLimit) throw new Error("Event frame exceeds inspector limit");
					data.push(line.slice(5).replace(/^ /, ""));
				}
			}
			if (buffer.length > frameLimit) throw new Error("Event frame exceeds inspector limit");
		}
	} finally {
		await reader.cancel().catch(() => {});
		reader.releaseLock();
	}
}

export async function reconnect(signal: AbortSignal, connect: (ready: () => void) => Promise<void>,
	onRetry: (seconds: number) => void, onRefused?: () => void) {
	let delay = 1000;
	while (!signal.aborted) {
		try {
			await connect(() => { delay = 1000; });
		} catch (error) {
			if (signal.aborted) return;
			if (error instanceof ReaderRefused) {
				onRefused?.();
				return;
			}
		}
		if (signal.aborted) return;
		onRetry(delay / 1000);
		await new Promise<void>(resolve => {
			const finish = () => {
				clearTimeout(timer);
				signal.removeEventListener("abort", finish);
				resolve();
			};
			const timer = setTimeout(finish, delay);
			signal.addEventListener("abort", finish, { once: true });
		});
		delay = Math.min(delay * 2, 30000);
	}
}

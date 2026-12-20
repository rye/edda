import { expect, test } from "bun:test";
import { readStream } from "../src/next/stream";
import { createPlayer, normalizeRate } from "../src/next/voice";

async function withResponse(response: Response, run: () => Promise<void>) {
	const original = globalThis.fetch;
	globalThis.fetch = Object.assign(async (_path: unknown, init?: RequestInit) => {
		expect(new Headers(init?.headers).get("authorization")).toBe("Bearer fixture");
		return response;
	}, { preconnect: original.preconnect });
	try { await run(); }
	finally { globalThis.fetch = original; }
}

test("token voice consumes named SSE frames and queues safe numeric speak commands", async () => {
	let now = 100;
	const spoken: string[] = [];
	const completions: (() => void)[] = [];
	const storage = new Map<string, string>();
	const previousStorage = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
	Object.defineProperty(globalThis, "localStorage", { configurable: true, value: {
		getItem: (key: string) => storage.get(key) ?? null,
		setItem: (key: string, value: string) => storage.set(key, value),
	} });
	const makePlayer = () => createPlayer({
		speak(text, rate, done) {
			expect(rate).toBe(2);
			spoken.push(text);
			completions.push(done);
		},
		cancel() {},
	}, {
		clock: () => now, rate: () => normalizeRate("2"), lock: task => task(),
	});
	const player = makePlayer();
	const command = (id: string, priority = 0, expires_at = 200) =>
		({ type: "speak" as const, id, text: id, expires_at, priority });
	const commands = [command("active"), command("expired", 1, 99), command("waiting", 1, 100),
		...Array.from({ length: 65 }, (_, index) => command(String(index))),
		command("urgent", 1), command("urgent", 1)];
	const frames = commands.map(cmd => `event: announcement\r\ndata: ${JSON.stringify(cmd)}\r\n\r\n`).join("");
	const encoder = new TextEncoder();
	const response = new Response(new ReadableStream({
		start(controller) {
			controller.enqueue(encoder.encode(": heartbeat\r"));
			controller.enqueue(encoder.encode("\n" + frames.replace(',"id"', ',\r\ndata: "id"')));
			controller.close();
		},
	}), { headers: { "content-type": "text/event-stream" } });
	try {
		await withResponse(response, async () => {
			await expect(readStream("/v1/dashboard/announcements", new AbortController().signal, "fixture",
				player.handleCommand, "announcement")).rejects.toThrow("Stream closed");
		});
		expect(spoken).toEqual(["active"]);
		now++;
		while (completions.length) completions.shift()!();
		expect(spoken).toEqual(["active", "urgent", ...Array.from({ length: 62 }, (_, index) => String(index + 3))]);
		const replacement = makePlayer();
		replacement.handleCommand(command("active"));
		expect(completions).toHaveLength(0);
		expect(JSON.parse(storage.get("eddington.voiceSpoken")!)).toContainEqual(["active", 100]);
		expect(["0.49", "2.01", "NaN", null, "0.5", "2"].map(normalizeRate)).toEqual([1, 1, 1, 1, 0.5, 2]);
	} finally {
		player.clear();
		if (previousStorage) Object.defineProperty(globalThis, "localStorage", previousStorage);
		else Reflect.deleteProperty(globalThis, "localStorage");
	}
});

test("an oversized SSE frame cancels the body", async () => {
	let canceled = false;
	const response = new Response(new ReadableStream({
		start(controller) { controller.enqueue(new TextEncoder().encode("data: " + "a".repeat(2 * 1024 * 1024) + "\n")); },
		cancel() { canceled = true; },
	}), { headers: { "content-type": "text/event-stream" } });
	await withResponse(response, async () => {
		await expect(readStream("/v1/dashboard/events", new AbortController().signal, "fixture",
			() => { throw new Error("Unexpected frame"); })).rejects.toThrow("Event frame exceeds inspector limit");
	});
	expect(canceled).toBe(true);
});

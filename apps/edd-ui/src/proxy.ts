import type { Server, ServerWebSocket, WebSocketHandler } from "bun";
import { json } from "./http";

const hopByHop = [
	"connection", "keep-alive", "proxy-authenticate", "proxy-authorization", "proxy-connection",
	"te", "trailer", "transfer-encoding", "upgrade",
];
const BunWebSocket = WebSocket as unknown as new (url: URL, options: Bun.WebSocketOptions) => WebSocket;
const forwarded = ["forwarded", "x-forwarded-for", "x-forwarded-host", "x-forwarded-port", "x-forwarded-proto"];

function endToEnd(source: Headers) {
	const headers = new Headers(source);
	for (const name of source.get("connection")?.split(",") ?? []) headers.delete(name.trim());
	for (const name of hopByHop) headers.delete(name);
	return headers;
}

/** Private commander reads that the dashboard makes without a `/v1/dashboard/` alias. */
const dashboardCommanderReads = new Set(["/v1/commander/unsold-data"]);

/**
 * Whether a proxied path is a dashboard route: origin checks apply, and the request
 * carries the dashboard's identity upstream rather than the browser's own.
 */
export const isDashboardPath = (path: string) => path.startsWith("/v1/dashboard/") ||
	path === "/v1/galaxy/systems" || path.startsWith("/v1/galaxy/system/") || dashboardCommanderReads.has(path);

/** Set for a dashboard route, which the browser reaches under this server's origin and access policy. */
export interface Dashboard { authorization: string | null }

function upstreamHeaders(request: Request, url: URL, dashboard?: Dashboard) {
	const headers = endToEnd(request.headers);
	for (const name of ["host", ...forwarded]) headers.delete(name);
	// Preserve these fields after the edge check so Connection nominations cannot
	// turn an explicitly supplied credential into an anonymous trusted request.
	for (const name of ["authorization", "sec-fetch-site", "origin"]) {
		const value = request.headers.get(name);
		if (value !== null) headers.set(name, dashboard && name === "origin" ? url.origin : value);
	}
	if (dashboard) {
		headers.delete("authorization");
		if (dashboard.authorization !== null) headers.set("authorization", dashboard.authorization);
	}
	return headers;
}

export const upstreamUnavailable = () => json('{"error":"upstream_unavailable"}', 502);

export async function proxyHttp(request: Request, url: URL, dashboard?: Dashboard) {
	try {
		const response = await fetch(url, {
			method: request.method,
			headers: upstreamHeaders(request, url, dashboard),
			body: request.body,
			signal: request.signal,
			redirect: "manual",
			decompress: false,
			timeout: false,
		});
		return new Response(response.body, { status: response.status, headers: endToEnd(response.headers) });
	} catch {
		return upstreamUnavailable();
	}
}

type Frame = string | ArrayBuffer;
export interface Bridge {
	upstream: WebSocket;
	client?: ServerWebSocket<Bridge>;
	pending: Frame[];
	pendingBytes: number;
	closed?: { code: number; reason: string };
}

const bufferLimit = 256 * 1024;
const frameBytes = (frame: Frame | Buffer) => typeof frame === "string" ? Buffer.byteLength(frame) : frame.byteLength;

function closeCode(code: number) {
	return code === 1000 || (code >= 1001 && code <= 1014 && ![1004, 1005, 1006].includes(code)) ||
		(code >= 3000 && code <= 4999) ? code : 1011;
}

export const websocket: WebSocketHandler<Bridge> = {
	maxPayloadLength: bufferLimit,
	backpressureLimit: bufferLimit,
	closeOnBackpressureLimit: true,
	open(client) {
		const bridge = client.data;
		bridge.client = client;
		for (const frame of bridge.pending) client.send(typeof frame === "string" ? frame : new Uint8Array(frame));
		bridge.pending = [];
		bridge.pendingBytes = 0;
		if (bridge.closed) client.close(bridge.closed.code, bridge.closed.reason);
	},
	message(client, message) {
		const { upstream } = client.data;
		if (upstream.readyState !== WebSocket.OPEN || upstream.bufferedAmount + frameBytes(message) > bufferLimit) {
			client.close(1011, "Upstream unavailable or slow");
			return;
		}
		upstream.send(message);
	},
	close(client, code, reason) {
		const { upstream } = client.data;
		if (upstream.readyState === WebSocket.OPEN) upstream.close(closeCode(code), reason);
	},
};

export async function proxyWebSocket(request: Request, url: URL, dashboard: Dashboard | undefined, server: Server<Bridge>) {
	if (request.method !== "GET" || !request.headers.has("sec-websocket-key") ||
		request.headers.get("sec-websocket-version") !== "13") return json('{"error":"invalid_websocket_upgrade"}', 400);
	const headers = upstreamHeaders(request, url, dashboard);
	const protocols = request.headers.get("sec-websocket-protocol")?.split(",").map(protocol => protocol.trim());
	for (const name of [...headers.keys()]) {
		if (name.startsWith("sec-websocket-")) headers.delete(name);
	}
	const address = new URL(url);
	address.protocol = url.protocol === "https:" ? "wss:" : "ws:";
	let upstream: WebSocket;
	try {
		upstream = new BunWebSocket(address, { headers: Object.fromEntries(headers), protocols });
	} catch {
		return upstreamUnavailable();
	}
	upstream.binaryType = "arraybuffer";
	const bridge: Bridge = { upstream, pending: [], pendingBytes: 0 };
	upstream.addEventListener("message", ({ data }: MessageEvent<Frame>) => {
		if (bridge.client) {
			bridge.client.send(typeof data === "string" ? data : new Uint8Array(data));
		} else {
			bridge.pendingBytes += frameBytes(data);
			if (bridge.pendingBytes > bufferLimit) upstream.close(1011, "Client unavailable or slow");
			else bridge.pending.push(data);
		}
	});
	upstream.addEventListener("close", ({ code, reason }) => {
		bridge.closed = { code: closeCode(code), reason };
		bridge.client?.close(bridge.closed.code, reason);
	});
	const connected = await new Promise<boolean>(resolve => {
		const finish = (ready: boolean) => {
			clearTimeout(timer);
			request.signal.removeEventListener("abort", failed);
			resolve(ready);
		};
		const failed = () => finish(false);
		const timer = setTimeout(failed, 5000);
		upstream.addEventListener("open", () => finish(true), { once: true });
		upstream.addEventListener("error", failed, { once: true });
		upstream.addEventListener("close", failed, { once: true });
		request.signal.addEventListener("abort", failed, { once: true });
		if (request.signal.aborted) failed();
	});
	if (!connected) {
		upstream.close();
		return upstreamUnavailable();
	}
	const protocol = upstream.protocol ? { "sec-websocket-protocol": upstream.protocol } : undefined;
	if (server.upgrade(request, { data: bridge, headers: protocol })) return;
	upstream.close();
	return json('{"error":"invalid_websocket_upgrade"}', 400);
}

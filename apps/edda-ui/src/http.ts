import { createHash, timingSafeEqual } from "node:crypto";
import { constants } from "node:fs";
import { open, realpath } from "node:fs/promises";
import { extname, join } from "node:path";
import { readUtf8 } from "./config";

const securityHeaders = {
	"x-content-type-options": "nosniff",
	"referrer-policy": "no-referrer",
	"content-security-policy": "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'; manifest-src 'self'; worker-src 'self'",
};

// Responses are `no-store` unless a caller names another cache policy.
export function secured(body: BodyInit | null, status = 200, headers?: HeadersInit, cache = "no-store") {
	const result = new Headers(headers);
	for (const [name, value] of Object.entries(securityHeaders)) result.set(name, value);
	result.set("cache-control", cache);
	return new Response(body, { status, headers: result });
}

export function json(body: string, status = 200) {
	return secured(body, status, { "content-type": "application/json" });
}

const digest = (secret: string) => createHash("sha256").update(secret).digest();

export async function readerToken(path?: string) {
	if (!path) return;
	const token = (await readUtf8(path, 4096, "reader token file")).replace(/^\p{White_Space}+|\p{White_Space}+$/gu, "");
	if (!/^[!-~]{24,4096}$/.test(token)) throw new Error("invalid reader credential");
	return token;
}

export async function tokenDigest(path?: string) {
	const token = await readerToken(path);
	return token === undefined ? undefined : digest(token);
}

export function authorizes(headers: Headers, reader: Buffer | undefined) {
	const auth = headers.get("authorization");
	if (!reader || !auth?.startsWith("Bearer ")) return false;
	const token = auth.slice("Bearer ".length);
	// A comma can be an HTTP API's representation of combined header lines.
	// Reject it even in a valid token when we cannot prove header cardinality.
	return /^[!-~]{1,4096}$/.test(token) && !token.includes(",") && timingSafeEqual(reader, digest(token));
}

export function originMatches(headers: Headers) {
	const origin = headers.get("origin");
	const host = headers.get("host");
	return host !== null && /^[^,\s/]+$/.test(host) &&
		/^https?:\/\//.test(origin ?? "") && origin!.replace(/^https?:\/\//, "") === host;
}

export function originRefused(headers: Headers, requireOrigin = false) {
	return headers.get("sec-fetch-site")?.split(",").some(value => value.trim() === "cross-site") ||
		((requireOrigin || headers.has("origin")) && !originMatches(headers));
}

const assetTypes: Record<string, string> = {
	".html": "text/html; charset=utf-8",
	".js": "text/javascript; charset=utf-8",
	".css": "text/css; charset=utf-8",
	".webmanifest": "application/manifest+json",
	".svg": "image/svg+xml",
	".png": "image/png",
	".ico": "image/x-icon",
	".webp": "image/webp",
};

const bridgeTag = Buffer.from('<script src="/next/legacy-bridge.js" defer></script>');
let missingHeadLogged = false;

function injectLegacyBridge(body: Buffer<ArrayBuffer>) {
	const anchor = body.indexOf("</head>");
	if (anchor < 0 && !missingHeadLogged) {
		console.warn("Legacy dashboard shell is missing </head> for the Bun bridge");
		missingHeadLogged = true;
	}
	if (anchor < 0 || body.includes(bridgeTag)) return body;
	return Buffer.concat([body.subarray(0, anchor), bridgeTag, body.subarray(anchor)]);
}

export async function dashboardAsset(root: string, path: string, head: boolean) {
	const shell = path === "/dashboard" || path === "/dashboard/";
	const asset = shell ? "index.html" : path.slice("/dashboard/".length);
	const type = assetTypes[extname(asset)];
	if (!/^(?:icons\/)?[A-Za-z0-9][A-Za-z0-9_.-]*$/.test(asset) || !type || (!shell && asset.endsWith(".html"))) {
		return secured(null, 404);
	}
	try {
		const filename = join(root, asset);
		// Reject symlinked assets and directories within the configured root.
		if (await realpath(filename) !== join(await realpath(root), asset)) return secured(null, 404);
		const file = await open(filename, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
		try {
			if (!(await file.stat()).isFile()) return secured(null, 404);
			const headers = new Headers({ "content-type": type });
			if (asset === "sw.js") headers.set("service-worker-allowed", "/dashboard");
			if (head) return secured(null, 200, headers);
			const body = await file.readFile();
			return secured(shell ? injectLegacyBridge(body) : body, 200, headers);
		} finally {
			await file.close();
		}
	} catch {
		return secured(null, 404);
	}
}

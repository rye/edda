import { brotliCompressSync, gzipSync } from "node:zlib";
import { join } from "node:path";

const next = `${import.meta.dir}/next`;
/** Browsers may keep a file whose path has the hash of its contents. */
export const forever = "public, max-age=31536000, immutable";

/**
 * Bundles a page's scripts and styles. What a page doesn't need at first is in scripts of its own,
 * wherever the source has `import()`.
 *
 * All paths have the hash of everything together, so a page only ever loads parts of its own build.
 * Unlike the hashes of Bun's names, it covers `page.html` and `sw.js`, which name the files.
 */
export async function bundle(entry = `${import.meta.dir}/next.tsx`) {
	const { success, outputs, metafile } = await Bun.build({
		entrypoints: [entry],
		target: "browser",
		minify: true,
		splitting: true,
		// Smaller parts would cost more in requests than they save.
		minChunkSize: 16_384,
		metafile: true,
		naming: { entry: "app.[ext]" },
		define: { "process.env.NODE_ENV": '"production"' },
	});
	// The style sheet of the entry has the styles of all parts, in one order.
	const built = outputs.filter(({ path }) => path.endsWith(".js") || path.endsWith("/app.css"));
	const contents = new Map(await Promise.all(built.map(async file => [file.path.slice(2), new Uint8Array(await file.arrayBuffer())] as const)));
	if (!success || !contents.has("app.js") || !contents.has("app.css")) throw new Error("cannot build the dashboard");
	const [html, worker] = await Promise.all(["page.html", "sw.js"].map(name => Bun.file(`${next}/${name}`).text()));
	const hash = new Bun.CryptoHasher("sha256").update(html).update(worker);
	for (const name of [...contents.keys()].sort()) hash.update(name).update(contents.get(name)!);
	const base = `/next/${hash.digest("hex").slice(0, 16)}/`;

	// Otherwise the browser learns of these only from `app.js`.
	const early = new Set<string>();
	const follow = (path: string) => {
		for (const part of metafile!.outputs[path].imports) {
			if (part.kind !== "import-statement" || early.has(part.path)) continue;
			early.add(part.path);
			follow(part.path);
		}
	};
	follow("./app.js");
	const first = ["app.js", "app.css", ...[...early].map(path => path.slice(2))];
	const place = (text: string, from: string, to: string) => {
		if (text.split(from).length !== 2) throw new Error(`cannot find ${from} once`);
		return text.replace(from, () => to);
	};
	return {
		page: place(place(place(html, "/next/app.js", `${base}app.js`), "/next/app.css", `${base}app.css`),
			"</head>", `${first.slice(2).map(name => `\t<link rel="modulepreload" href="${base}${name}">\n`).join("")}</head>`),
		worker: ([[`"/next/"`, base], [`["app.js", "app.css"]`, first], [`["part.js"]`, [...contents.keys()].filter(name => !first.includes(name))]] as const)
			.reduce((text, [from, to]) => place(text, from, JSON.stringify(to)), worker),
		files: new Map([...contents].map(([name, body]) => [base + name, {
			body, type: `text/${name.endsWith(".css") ? "css" : "javascript"}; charset=utf-8`,
		}])),
	};
}

// `edd-ui/build.rs` runs this file to build the Rust server's copy into a directory.
if (import.meta.main) {
	const [out] = process.argv.slice(2);
	if (!out) throw new Error("name the directory to write to");
	const { page, worker, files } = await bundle();
	await Promise.all([
		Bun.write(join(out, "page.html"), page),
		Bun.write(join(out, "sw.js"), worker),
		...[...files].flatMap(([path, { body }]) => [
			Bun.write(join(out, path), body),
			Bun.write(join(out, `${path}.br`), brotliCompressSync(body)),
			Bun.write(join(out, `${path}.gz`), gzipSync(body, { level: 9 })),
		]),
	]);
}

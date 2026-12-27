async function build(entry: string, name: string) {
	const { success, outputs } = await Bun.build({
		entrypoints: [entry],
		target: "browser",
		minify: true,
		naming: { entry: `${name}.[ext]` },
		define: { "process.env.NODE_ENV": '"production"' },
	});
	return { success, count: outputs.length, named: (file: string) => outputs.find(({ path }) => path.endsWith(file)) };
}

/** Bundles a page's scripts and styles as `app.js` and `app.css`. `edd-ui/build.rs` passes the same options for `src/next.tsx`. */
export async function bundle(entry = `${import.meta.dir}/next.tsx`) {
	const { success, count, named } = await build(entry, "app");
	const script = named("app.js"), styles = named("app.css");
	if (!success || count !== 2 || !script || !styles) throw new Error("cannot build the /next bundle");
	return { script, styles };
}

/** The drawing code of the orrery, `orrery.js`. It is large, so only whoever looks at a system loads it. */
export async function bundleOrrery() {
	const { success, count, named } = await build(`${import.meta.dir}/next/orrery/engine.ts`, "orrery");
	const script = named("orrery.js");
	if (!success || count !== 1 || !script) throw new Error("cannot build the orrery");
	return script;
}

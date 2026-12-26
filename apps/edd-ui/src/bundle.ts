/** Bundles a page's scripts and styles as `app.js` and `app.css`. `edd-ui/build.rs` passes the same options for `src/next.tsx`. */
export async function bundle(entry = `${import.meta.dir}/next.tsx`) {
	const { success, outputs } = await Bun.build({
		entrypoints: [entry],
		target: "browser",
		minify: true,
		naming: { entry: "app.[ext]" },
		define: { "process.env.NODE_ENV": '"production"' },
	});
	const named = (name: string) => outputs.find(({ path }) => path.endsWith(name));
	const script = named("app.js"), styles = named("app.css");
	if (!success || outputs.length !== 2 || !script || !styles) throw new Error("cannot build the /next bundle");
	return { script, styles };
}

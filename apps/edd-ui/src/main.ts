import { loadConfig } from "./config";
import { start } from "./server";

try {
	const config = await loadConfig(Bun.argv.slice(2));
	try {
		const { server, close } = await start(config);
		console.log(`Eddington UI listening on ${server.url.origin}`);
		for (const signal of ["SIGINT", "SIGTERM"] as const) process.once(signal, () => void close());
	} catch (error) {
		// Startup errors are redacted at their source; never include file contents.
		console.error(`cannot start Eddington UI: ${error instanceof Error ? error.message : "unknown error"}`);
		process.exitCode = 1;
	}
} catch (error) {
	console.error(error instanceof Error ? error.message : "invalid Eddington UI configuration");
	process.exitCode = 1;
}

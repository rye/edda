import { expect, test } from "bun:test";
import { join } from "node:path";

// Dates are those of the dumps, in UTC. `bun test` itself runs in UTC, where a local date would look right.
for (const zone of ["America/Los_Angeles", "Pacific/Auckland"]) test(`the dates are the same in ${zone}`, async () => {
	const files = ["coverage-days.test.ts", "coverage-agreement.test.ts", "coverage-timeline.test.tsx", "maintenance.test.tsx"].map(file => join(import.meta.dir, file));
	const run = Bun.spawn([process.execPath, "test", ...files], { cwd: join(import.meta.dir, ".."), env: { ...process.env, TZ: zone, EDD_TEST_ZONE: zone }, stdout: "ignore", stderr: "pipe" });
	const output = await new Response(run.stderr).text();
	expect([await run.exited, output.match(/^\(fail\).*$/gm)]).toEqual([0, null]);
}, 30_000);

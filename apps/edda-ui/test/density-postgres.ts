// Invoked by the isolated PostgreSQL integration test with its private socket.
import { SQL } from "bun";
import { densityFeed } from "../src/density";

const [path, port, database, username, mode] = Bun.argv.slice(2);
const pool = new SQL({
	url: "postgres://localhost/",
	path, port: Number(port), database, username, password: () => "",
	tls: "disable", max: 1, connectionTimeout: 2,
});

try {
	const feed = densityFeed(pool);
	const query = new URLSearchParams({ x0: "0", z0: "0", x1: "20", z1: "20", cells: "4" });
	const tooMany = new URLSearchParams(query);
	tooMany.set("cells", "257");
	const invalid = await feed(tooMany);
	if (invalid.status !== 400 || !invalid.body.includes("1 to 256")) throw new Error("expected cell limit");
	if (mode === "missing") {
		console.log((await feed(query)).body);
	} else {
		const other = new URLSearchParams(query);
		other.set("populated", "true");
		const first = feed(query);
		const duplicate = feed(query);
		if (JSON.parse((await feed(other)).body).status !== "busy") throw new Error("expected busy");
		const result = await first;
		if ((await duplicate).body !== result.body) throw new Error("expected identical coalesced result");
		console.log(result.body);
	}
} finally {
	await pool.close();
}

import { SQL } from "bun";
import { closeSync, openSync } from "node:fs";
import { access, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

const pg = (name: string) => process.env.EDDINGTON_UI_PG_BIN ? join(process.env.EDDINGTON_UI_PG_BIN, name) : name;
const user = "edd_fixture_user";
const port = 54_329;
const env = { PATH: process.env.PATH ?? "", LC_ALL: "C", TZ: "UTC" };

/** Whether `initdb` and `postgres` are on `PATH` or in `EDDINGTON_UI_PG_BIN`. */
export const postgresAvailable = ["initdb", "postgres"].every(name => Bun.which(pg(name)) !== null);

/** A disposable cluster on a private Unix socket, with no TCP listener. */
export async function startCluster(database: string) {
	const directory = await mkdtemp(join(tmpdir(), "edd-ui-pg-"));
	let postgres: ReturnType<typeof Bun.spawn> | undefined;
	function logged(command: string[], log: string) {
		const fd = openSync(log, "w", 0o600);
		try {
			return Bun.spawn(command, { cwd: directory, env, stdin: "ignore", stdout: fd, stderr: fd });
		} finally {
			closeSync(fd);
		}
	}
	const connect = (database: string, max = 2, username = user) => new SQL({
		url: "postgres://localhost/", path: directory, port, database, username,
		password: () => "", tls: "disable", max, connectionTimeout: 2,
	});
	async function close() {
		if (postgres && postgres.exitCode === null) {
			postgres.kill("SIGINT");
			const timer = setTimeout(() => postgres!.kill("SIGKILL"), 5000);
			try { await postgres.exited; } finally { clearTimeout(timer); }
		}
		await rm(directory, { recursive: true, force: true });
	}
	try {
		const cluster = join(directory, "cluster");
		const init = logged([pg("initdb"), "-A", "trust", "--no-locale", "-E", "UTF8", "-U", user, "-D", cluster], join(directory, "init.log"));
		if (await init.exited !== 0) throw new Error("fixture initdb failed");
		postgres = logged([pg("postgres"), "-D", cluster, "-p", String(port), "-k", directory, "-c", "listen_addresses=",
			"-c", "timezone=UTC", "-c", "fsync=off"], join(directory, "postgres.log"));
		const admin = connect("postgres", 1);
		try {
			for (let attempt = 0; ; attempt++) {
				if (postgres.exitCode !== null) throw new Error(`fixture exited early (status ${postgres.exitCode})`);
				try {
					await access(join(directory, `.s.PGSQL.${port}`));
					await admin`SELECT 1`;
					break;
				} catch (error) {
					if (attempt > 200) throw error;
					await Bun.sleep(50);
				}
			}
			await admin.unsafe(`CREATE DATABASE ${database}`);
		} finally {
			await admin.close();
		}
	} catch (error) {
		await close();
		throw error;
	}
	return { connect, close };
}

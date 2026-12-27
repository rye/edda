// Made-up states of the map's tiles, for the tests and for the pictures of the page.
import type { MapNumbers, TileBuild, TileJob, TileMap, TilesFeed, TileStatus } from "../src/next/backend/tiles";

const day = 86_400_000, GiB = 2 ** 30;
const numbers = (systems: number, unscanned: number | null): MapNumbers =>
	({ systems, tiles: Math.round(systems / 640), payload_bytes: systems * 21, left_out: Math.round(systems / 9000), unscanned });

export const tileScenarios = ["tiles-none", "tiles-live", "tiles-older", "tiles-old", "tiles-measured", "tiles-measuring", "tiles-removing", "tiles-building", "tiles-waiting", "tiles-ready", "tiles-first", "tiles-problems",
	"tiles-failed", "tiles-stopped", "tiles-elsewhere", "tiles-publishing", "tiles-leftover", "tiles-automatic", "tiles-full", "tiles-memory", "tiles-review", "tiles-off", "tiles-migration"] as const;
export type TileScenario = typeof tileScenarios[number];
export const isTileScenario = (name: string): name is TileScenario => (tileScenarios as readonly string[]).includes(name);

export function tilesFeed(scenario: TileScenario, now: number): TilesFeed {
	const at = (days: number) => new Date(now - days * day).toISOString();
	const map = (generation: string, state: TileMap["state"], format: number, age: number, systems: number): TileMap => ({
		generation, state, format, started_at: at(age), completed_at: at(age - .4), unscanned_check: format === 3 ? "bodies" : null, numbers: numbers(systems, format === 3 ? Math.round(systems * .31) : null),
	});
	const status: TileStatus = {
		activity: "idle", waiting: null, is_stopping: false, other_build: false, has_volume: true, room: null, next_automatic_at: null, back_to: "11", build: null, removable: [], available_memory_bytes: 6 * GiB,
	};
	const estimate = { at: at(.1), check: "bodies" as const, systems: 90_400_000, read_seconds: 11_400, scratch_bytes: 9 * GiB, database_bytes: 6 * GiB, memory_bytes: 1.3 * GiB };
	const room = { needed_bytes: 15 * GiB, free_bytes: 74 * GiB };
	const job: TileJob = {
		command: null, commanded_at: null, every_days: null, refusal: null, is_wanted: false, is_automatic: false, failure: null, estimate: null, status, worker_ready: true, is_waiting: false,
	};
	const building: TileBuild = { generation: "13", trouble: null, format: 3, unscanned_check: "bodies", step: "scan", part: .374, seconds_left: 7_300, rows: 33_900_000, is_staged: false };
	const ready: TileBuild = { ...building, step: "publish", part: null, seconds_left: null, rows: 90_410_000, is_staged: true, numbers: numbers(90_400_000, 27_100_000), problems: [] };
	const feed = (changes: Partial<TileJob> = {}, seen: Partial<TileStatus> = {}, maps = [map("12", "live", 3, 9, 89_700_000), map("11", "kept", 3, 23, 88_100_000)]): TilesFeed =>
		({ status: "available", sampled_at_unix: Math.floor(now / 1000), job: { ...job, ...changes, status: { ...status, ...seen } }, maps });
	const oldMaps = [map("13", "withdrawn", 3, 2, 90_000_000), map("12", "live", 3, 9, 89_700_000), map("11", "kept", 3, 23, 88_100_000), map("9", "old", 1, 41, 84_200_000), map("8", "old", 1, 55, 83_900_000)];
	const old = { removable: [{ generation: "9", last_of_format: true }, { generation: "8", last_of_format: false }] };
	const commanded = { commanded_at: at(.05) };
	switch (scenario) {
		case "tiles-none": return feed({}, { back_to: null }, []);
		case "tiles-live": return feed();
		case "tiles-older": return feed({}, {}, [map("12", "live", 1, 41, 84_200_000), map("11", "kept", 1, 55, 83_900_000)]);
		case "tiles-old": return feed({}, old, oldMaps);
		case "tiles-removing": return feed({ ...commanded, command: "remove", is_waiting: true }, { ...old, activity: "removing" }, oldMaps);
		case "tiles-measured": return feed({ estimate }, { room });
		case "tiles-measuring": return feed({ ...commanded, command: "measure", is_waiting: true }, { activity: "measuring" });
		case "tiles-building": return feed({ ...commanded, command: "build", is_wanted: true, estimate }, { activity: "building", back_to: null, room, build: building });
		case "tiles-waiting": return feed({ ...commanded, command: "build", is_wanted: true, estimate }, { waiting: "maintenance", back_to: null, room, build: { ...building, seconds_left: null } });
		case "tiles-ready": return feed({ ...commanded, command: "build", estimate }, { back_to: null, room, build: ready });
		case "tiles-first": return feed({ ...commanded, command: "build", estimate }, { back_to: null, room, build: { ...ready, problems: ["new_format"] } }, [map("12", "live", 1, 41, 84_200_000)]);
		case "tiles-problems": return feed({ ...commanded, command: "build", estimate }, { back_to: null, room, build: { ...ready, numbers: numbers(71_300_000, 71_300_000), problems: ["all_unscanned", "fewer_systems", "fewer_tiles"] } });
		case "tiles-failed": return feed({ ...commanded, command: "build", failure: "build_failed", estimate }, { back_to: null, room, build: { ...building, step: "partitions", part: .62, seconds_left: null } });
		case "tiles-stopped": return feed({ ...commanded, command: "stop", estimate }, { back_to: null, room, build: { ...building, seconds_left: null } });
		case "tiles-elsewhere": return feed({}, { back_to: null, build: { generation: "13", trouble: "elsewhere" } });
		case "tiles-publishing": return feed({ ...commanded, command: "publish", is_waiting: true, estimate }, { activity: "publishing", back_to: null, room, build: ready });
		case "tiles-leftover": return feed({ ...commanded, command: "publish", failure: "prune_failed", estimate }, { back_to: "12", room, build: { ...ready, step: "prune", is_staged: false } }, [map("13", "live", 3, 1, 90_400_000), map("12", "kept", 3, 9, 89_700_000)]);
		case "tiles-automatic": return feed({ every_days: 14, estimate }, { next_automatic_at: at(-5), room });
		case "tiles-full": return feed({ ...commanded, command: "build", failure: "no_space", estimate }, { room: { ...room, free_bytes: 4 * GiB } });
		case "tiles-memory": return feed({ estimate }, { room, available_memory_bytes: GiB });
		case "tiles-review": return feed({ every_days: 14, is_automatic: true, estimate }, { back_to: null, room, build: { ...ready, numbers: numbers(71_300_000, 22_000_000), problems: ["fewer_systems", "fewer_tiles"] } });
		case "tiles-off": return feed({ worker_ready: false });
		case "tiles-migration": return { status: "migration_required" };
	}
}

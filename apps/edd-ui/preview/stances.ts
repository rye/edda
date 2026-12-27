// Whom a made-up commander supports and opposes.
import { changed, find, type Change, type Stance } from "../src/next/stances/api";

export const someStances: Stance[] = [
	{ kind: "power", name: "aisling_duval", side: "support" }, { kind: "power", name: "archon_delaine", side: "oppose" },
	{ kind: "superpower", name: "alliance", side: "support" },
	{ kind: "faction", name: "Free Haulers of Osk", side: "oppose" }, { kind: "faction", name: "Velloran Cooperative", side: "support" },
];

/** A server that keeps them for as long as it runs, for the account that is signed in. */
export function stanceServer(first: readonly Stance[] = someStances, most = 200, account = "1", commander = "synthetic") {
	let stances = [...first];
	return (path: string, method = "GET", body: Record<string, unknown> = {}): { status: number; body: unknown } | undefined => {
		if (!path.startsWith("/v1/dashboard/stances")) return undefined;
		if (method === "GET") return { status: 200, body: { kept: "account", account, commander, most, stances } };
		const refused = (error: string, status = 409) => ({ status, body: { error } });
		if (body.commander !== commander) return refused("unknown_commander", 404);
		if (body.account !== account) return refused("other_account");
		const changes = body.changes as Change[];
		if (changes.some(change => { const now = find(stances, change)?.side; return now !== change.was && now !== change.side; })) return refused("changed_elsewhere");
		const next = changes.reduce(changed, stances);
		if (next.length > most) return refused("too_many_stances");
		stances = next;
		return { status: 200, body: { stances } };
	};
}

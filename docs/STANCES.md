# Whom a commander supports and opposes

A commander can support or oppose powers, minor factions and superpowers. Two small buttons for it are
beside their names on the page of a system or a port, on the map's system card, in search results and under
**Commander → Ranks & reputation**. One press takes a side, and another takes it back. A chosen side also has its
word, so it doesn't depend on a color or an icon.

**Commander → Ranks & reputation → Reputation** has the whole list. There somebody can be added by typing the
name, and removed with **×**. Whoever takes a name off the list gets an **Undo** for ten seconds. The list is only for
the dashboard and changes nothing in the game.

## The pledge in the journal

If the [journal](POWERPLAY.md) says that the commander is pledged to a power without a side, the list and the
Overview ask whether to support it. Nothing is added without a press. **No, thanks** is kept with the list, so
nobody asks about that power again. Taking a power off the list counts as a no too.

## What uses it

- **Search → Politics** starts with everybody on the list ([guide](POLITICS.md)).
- Other forms offer those that a field can take: one press fills in the name. Fields for several names have
  **The ones I support** and **The ones I oppose**.
- The presets for "my faction" and "my power" under Systems and Colonization fill in the supported ones. With
  several there is a preset for each, at most three. With none the preset asks for the name.
- **Commander → Overview** shows the three most urgent opportunities within 100 light-years, without old
  reports.

The form says which of its names are on the list. Changing them there is for this search only. The list
itself never leaves for a search: the API gets the names in the form, and so does a link that somebody shares.
A link that has names already is not filled in with others.

## Who sees it

Only the account that made it, administrators not included (`Resource::Stances` in
`edd-accounts/src/permission.rs`). Every commander has a list of their own, and two accounts that look at the same
commander each have theirs. It goes when the account is deleted. People who are not signed in, and accounts
without a commander, have no buttons.

Without [accounts](ACCOUNTS.md) the server keeps nothing. The browser keeps the list of each commander in its local
storage instead. It doesn't move to an account later.

## What is kept

The table is `edd_account.stance`, from the migration `0100_stances.sql`. A list has at most 200 names, those with a
no included.

| Column | |
| --- | --- |
| `account_id`, `commander` | Whose list it is. `commander` is the API's ID |
| `kind` | `power`, `superpower` or `faction` |
| `name` | The game's name of a minor faction, up to 128 letters, or a code such as `edmund_mahon` |
| `side` | `support`, `oppose`, or `neither` for a no |

`Example Guild` and `example guild` are the same faction.

## Requests

As with [bookmarks](BOOKMARKS.md#requests), both need a session, a change also needs the dashboard's own origin, and
it names the account that it is meant for.

| Request | Does |
| --- | --- |
| `GET /v1/dashboard/stances?commander=` | The list as `{kept, account, commander, most, stances}`. `commander` can be left out if there is only one. `kept` is `browser` without accounts, and there is then no account and no list |
| `PATCH /v1/dashboard/stances` with `{account, commander, changes}` | Makes all of the changes or none, and answers with the whole list. A change is `{kind, name, was?, side?}`. Without `side` the name leaves the list. `was` is the side that the page showed |

| Refused with | Because |
| --- | --- |
| `400 invalid_request` | A value is wrong or too long |
| `404 unknown_commander` | There is no such commander |
| `409 other_account` | The session belongs to another account |
| `409 changed_elsewhere` | The side is neither `was` nor already the new one |
| `409 too_many_stances` | There is no room |

### GET wire contract

The Rust `edd_accounts::StancesResponse` type is the source of truth for successful
GET responses. With the optional `schemars` feature, the `stances_wire` example
exports its serialization schema and synthetic fixtures without starting a server.
From the repository root, use the pinned Rust and Bun tools:

```sh
bun scripts/generate-stance-contract.ts
bun scripts/generate-stance-contract.ts --check
```

The generator supports a deliberately small schema subset and fails rather than
silently accepting an unsupported construct. It emits TypeScript types and narrow
runtime predicates (no dynamic compilation). CI checks the generated source and
fixtures for drift. New additive response properties are tolerated for mixed
versions, but invalid discriminators and missing or incorrectly typed required
properties are rejected. The dashboard validates successful GET payloads in all
builds using strict JSON parsing (not legacy numeric-token conversion), before
enriching the browser variant with local storage. HTTP errors and
the existing older-server fallback are separate. Validation failures report only
an endpoint-level error, never the private contents of an account's list.

A new `kept`, `kind` or `side` value is not additive: a page that does not know
it rejects the whole response, not only the entry that has it. Deploy a
dashboard that accepts the value before any server sends it. Pages that were
open before then need a reload.

Account and commander identifiers are opaque wire strings. A synthetic fixture
also checks a decimal string beyond JavaScript's safe-integer range; legacy
numeric-token normalization by `parseExact` is tested separately, not treated as
the serialized Rust contract. Bounded numeric fields such as the list limit
remain numbers. PATCH and other endpoints are not part of this pilot.

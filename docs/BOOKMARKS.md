# Bookmarks

A bookmark is a place that a player keeps: a system, a star, planet or moon, or a station.
It has a title, a note, one of six colors, and tags that the player makes up.

The bookmark button is beside the name of a place on its page, on the map's system card, in the
rows of a system's bodies, in search results and among the nearest targets on the map. One press adds the place, and another takes
it out, with **Undo** for ten seconds. **Bookmarks** in the navigation lists them all.

On the galaxy map, each system with a bookmark has a small mark in its color, and the title where there is room.
**Options → Bookmarks** hides them. The [search bar](../apps/edd-ui/README.md#search-bar)
finds them by title, name and tag.

## Who sees them

Only the account that made them. Nobody can read or change someone else's, administrators
included (`Resource::Bookmarks` in `edd-accounts/src/permission.rs`). They go when the
account is deleted. People who are not signed in have no buttons.

Without [accounts](ACCOUNTS.md), the server can't tell people apart, so it keeps none. The browser keeps them
in its local storage instead, and the page says so. They don't move to an account later.

## What is kept

The table is `edd_account.bookmark`. The key is the account and the place:

| Place | Key |
| --- | --- |
| System | `system-<address>` |
| Star, planet or moon | `body-<address>-<body ID>` |
| Station | `station-<market ID>`, because a carrier moves |

The name, the system and its position are stored as they were when the bookmark was made. So it
still shows if the catalog has no record of the place, and the list needs no search. A carrier's
bookmark therefore stays at the system where it was made.

| | At most |
| --- | --- |
| Bookmarks of one account | 1,000 |
| Title | 100 letters |
| Note | 500 letters |
| Tags | 12 of 32 letters each. `Farm` and `farm` are the same tag |

## Requests

All need a session of the account, and changes also need the dashboard's own
[origin](ACCOUNTS.md#what-a-request-needs). Nothing in a request says whose bookmarks it means.

| Request | Does |
| --- | --- |
| `GET /v1/dashboard/bookmarks` | Lists all, the newest first, as `{kept, most, bookmarks}`. `kept` is `browser` without accounts, and there is then no list. |
| `POST /v1/dashboard/bookmarks` with `{bookmarks}` | Adds those that are missing. It never changes one that is there, so a press in an old tab can't lose a note. |
| `PATCH /v1/dashboard/bookmarks` with `{places, title?, note?, color?, add_tags?, remove_tags?}` | Changes these places. What is left out stays. |
| `POST /v1/dashboard/bookmarks/remove` with `{places}` | Removes these places |

Each request changes all of its places or none. A body may have 1 MiB.
`409 too_many_bookmarks` means that there is no room, and `429` that the server is busy.

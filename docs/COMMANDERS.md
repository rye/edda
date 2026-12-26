# Several commanders

One installation can keep the journals of several commanders. Each has its own
collector credential, its own journal store and its own state, and nothing is ever
combined. With one commander, nothing changes and no request has to name it.

**Commanders do not belong to accounts.** Whoever may read one commander, with the
reader token or with an [account](ACCOUNTS.md), may read all of them.

## Add a commander

The main settings of `[edd-ingest-api]` describe the first commander. Each further
one is a table named by its ID:

```toml
[edd-ingest-api]
data_dir = "path/to/server-data"
token_file = "path/to/collector.token"
reader_token_file = "path/to/reader.token"
collector_id = "game-pc"
commander_name = "First"

[edd-ingest-api.commanders.second]
name = "Second"
collector_id = "laptop"
token_file = "path/to/second-collector.token"
data_dir = "path/to/second-server-data"
```

- The first commander's ID is `local` unless `commander_id` sets another. An ID has
  up to 128 letters, digits, `-`, `_`, `.` or `:`. Clients remember it and a SQL store
  keeps it, so do not change it later. `name` is only for people and can change.
- `data_dir` must be a directory that no other commander uses, and every token must
  differ from every other. The API refuses to start otherwise.
- Give every collector a `collector_id` of its own. A journal store refuses a collector
  with another ID, so directories that were swapped by mistake are noticed.
- `interest_token_file`, `commander_sql_config` and `journal_parser_version` mean the
  same as in the main settings.
- `commander_sql_config` files may name the same database once it can
  [hold several commanders](COMMANDER-DATABASE.md). The filesystem store needs no
  preparation.
- An installation can have 16 commanders.

Restart the API, then start the second collector with its own token and
`collector_id`. A collector still doesn't name a commander: its credential decides
where its journal goes. Do not point two collectors with different commanders at one
credential.

If a commander's data can't be opened, the API says so in its log and keeps serving
the others. It refuses to start only if none can be opened. `/health/ready` succeeds
while at least one commander is ready.

## Commanders of a paired collector

With [accounts](ACCOUNTS.md#pair-a-collector), a paired collector finds the
commanders in its journal folder and says so. The API then does one of these:

| What the collector reports | What happens |
| --- | --- |
| A journal that the API already has, by the collector's ID and stream | It goes on with that commander. Nobody has to confirm anything. |
| A new commander | Its events stay on the PC until somebody adds it on the **Account** page |
| The first new commander, while the settings describe one for this `collector_id` that has no journal yet | Once added, it is that commander |
| Any other new commander | Once added, the API gives it an ID such as `jameson-1a2b3c4d` |

An added commander needs no table in the settings and no restart. Its journal is a file
store in a directory of its own, `ID`, in `commanders_dir` of
`[edd-ingest-api.accounts]`. The default is a directory beside the first commander's
`data_dir`: `path/to/server-data-commanders` for `path/to/server-data`.

**Back up** that directory yourself, for example with a copy while the API is stopped.
Copy the accounts database at the same time, because it says which journals to open.
`eddington catalog runtime backup` covers only commanders in a SQL store and doesn't
include added ones, which is why their directory can't be inside a `data_dir`.

The limit of 16 commanders includes them. If a journal can't be opened, the API runs
without that commander and tries again when its collector sends something.

Each event goes to the commander who was active when the game wrote it, even if two
play in one journal file. What a collector uploaded **before** it was paired stays
where it is: if two people shared a journal folder until then, the first commander's
history has events of both. That includes lines that the collector had read but not sent.
The other one starts with a complete history of their own.

To give an added commander other settings, such as a SQL store, add a table with its
ID and its directory as `data_dir`. It then needs a `token_file` too. The settings win.

## Choose a commander

`GET /v1/commanders` lists the ID, the name and whether the data can be read. It needs
the reader token. `GET /v1/dashboard/commanders` is the same for the dashboard.

Every private route takes the ID as the query parameter `commander`, for example
`/v1/commander/context?commander=second`. That includes event streams, announcements,
companion files and market history. The searches under `/v1/galaxy/` take it too, and
need it only to start from the commander's position or to use a filter from the
commander's journal. A response about a commander has the ID in the header
`X-Eddington-Commander`.

| Answer | Meaning |
| --- | --- |
| 400 `commander_required` | There are several commanders and the request names none |
| 400 `invalid_commander` | The parameter is there twice or is not valid text |
| 404 `unknown_commander` | No commander has this ID |
| 503 `commander_unavailable` | Its data couldn't be opened when the API started |

A request without a valid credential gets 401 whatever it names, so it can't find out
which commanders there are.

| Client | How to choose |
| --- | --- |
| Dashboard | The list in the page header, shown if there are several. The browser remembers the choice |
| MCP tools | The `commander` argument. `list_commanders` gives the IDs, and each result says whose it is |
| Voice and event client | `--commander` |
| The API's own pages under `/dashboard` | They can't. With several commanders their private views fail, so use `eddington ui` |
| `eddington catalog search` | `--commander`, with `--commander-server` |

`commander` in the `[reader]` table is the default for the MCP server, the event client
and the catalog command. The MCP argument overrides it.

[Event delivery](EVENT-DELIVERY.md) follows one commander, the default one. Its state
directory keeps the objective, the notes and the subscriptions of that commander and
refuses another, so give every commander a directory and a process.

## Upgrade notes

Settings with one commander need no change, and the journal store isn't converted.

1. Update the API and restart it, then update the dashboard, the MCP server and the
   other clients. An older client can't name a commander and gets `commander_required`
   once there are several. An older API ignores the name, and only the MCP server
   notices that.
2. If the MCP server has an `--event-state-dir`, let it connect once before you go on.
   It then records that the objective, notes and subscriptions in that directory belong
   to the first commander. Otherwise they go to whichever commander it follows first.
3. Stop the API and copy `data_dir`, then add the second commander.

To go back, remove the `commanders` table and restart. The first commander's data was
never touched, and the second one's stays in its own directory.

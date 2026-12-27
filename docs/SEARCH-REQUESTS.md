# Search requests

The API counts how galaxy searches near a point end and what they cost. The counts
show how often an answer is complete. [Query performance](QUERY-PERFORMANCE.md)
can't show that: a search that runs out of time after many fast statements has no
slow statement.

Administrators see the report in the dashboard at `/backend/search-requests`.

## What is counted

One sample per request to `/v1/galaxy/search/` for `systems`, `bodies`, `stations`,
`markets`, `trades`, `hotspots`, `materials`, `carrier-materials` and `changes`. A
request that searches again around each result, as `hotspots` with `sell_radius_ly`
does, is still one sample. `searches` says how many searches it ran.

Each request that [continues a partial search](GALAXY-SEARCH.md#continue-a-partial-search)
is a sample too, with the kind and the shape of the first request. So a search that needs
three requests counts as two partial answers and a complete one. If the data have changed,
the request counts as `refused`. A token that doesn't work is not counted.

Not counted: reads of one system or station, market history, `terms`, the directory,
batches, and the searches that construction plans run. Requests that fail
authentication are not counted either.

## Read the report

`GET /v1/dashboard/galaxy/search-requests` returns the last `hours` clock hours (1–24,
default 24, the current one included) and the `limit` most frequent groups (1–200,
default 50). Anything else returns 400 with `invalid_search_requests_query`.

| Field | Meaning |
| --- | --- |
| `window` | The time the counts cover. It never starts before the API did. |
| `samples.dropped_since_start` | Samples lost because the counts were in use at that moment. This covers the whole life of the process, not the window. |
| `samples.turned_away` | Requests refused with 429 before a search began, because others held every place. They are in no other count. The kind is not known, so refused lookups such as `terms` are among them. |
| `samples.without_shape` | Samples that are counted, but in a group with the shape `not_kept`, because the hour had too many groups. |
| `foreground`, `background` | Requests that somebody waits for, and comparisons that nobody waits for. They are never added up. |
| `totals`, `kinds` | Everything, and the same by kind of search. |
| `groups` | Requests with the same kind, shape, strategies and stop reason. `groups_omitted` says how many the limit left out. |

`completion.rate` is `complete` divided by `denominator`. The denominator is every
counted request except refused ones, so failed and abandoned requests lower the rate.
With no requests the rate is `null`. Costs leave out refused requests too.

### Outcomes

| Outcome | Meaning |
| --- | --- |
| `complete` | The answer is `complete`: every search looked everywhere it had to. |
| `partial_with_rows`, `partial_without_rows` | An answer that may lack matches. |
| `failed` | No answer: an error, a timeout of the whole request, or no connection. |
| `abandoned` | The caller went away before the answer. |
| `refused` | The request is not valid, or names an unknown place. |

### Stop reasons

| Stop | Meaning |
| --- | --- |
| `enough_rows` | It had the nearest rows asked for before it reached the radius. |
| `radius_covered` | The walk through the shells reached the radius. |
| `whole_radius` | One statement answered for the whole radius. |
| `budget_exhausted` | The time was up between two statements. No statement was canceled. |
| `statement_timeout` | PostgreSQL ended a statement at its time limit. |
| `statement_canceled` | Somebody canceled a statement. |
| `statement_ended` | PostgreSQL ended a statement, but its message doesn't say which of the two it was. This happens when the server's messages are not in English. |
| `request_deadline` | The limit for the whole request passed. |
| `pool_timeout` | No connection in time. The pool may be busy, the database unreachable, or the [reader audit](READER-SCOPE.md) may have refused the login. |
| `unavailable` | Something else the request needs could not be read. |
| `unexpected_error` | The database failed in another way, a lock timeout included. |
| `abandoned`, `refused` | As the outcomes above. |

A request with several searches gets the stop of its first incomplete one.

### Strategies

`names` looks for systems by the start of their name. `walk` reads shells of map cells
from the inside out. `whole_first` tries the whole radius with one statement before a
walk. `few` and `whole_after_walk` are the attempts after a walk ran out of time.

### Costs

| Field | Meaning |
| --- | --- |
| `latency_ms` | From reading the request to having its answer. |
| `pool_wait_ms` | Waiting for a connection, with opening and checking a new one. |
| `statement_time_ms` | Time in statements as the API sees it, with the network and reading rows. |
| `statements`, `shells`, `searches`, `rows` | Counts per request. Statements that only begin, set up or end a transaction are left out. |
| `searched_radius_share` | How much of the radius asked for the answers cover. A complete answer that stopped at `enough_rows` can cover less than all of it. |

Percentiles are estimates: the upper bound of a time bucket. A cost is `null` when
nothing was measured. The API can't see the server's own execution time, the rows and
blocks it read, plans, or matches beyond the limit, so `not_measured` lists them.

## Privacy

A shape has only fixed words: categories of the filters in use, the order, and bands of
the radius and the limit. No text, number, name, place or identity from a request is
kept. Filters that read a commander's journal are left out entirely, so the report
doesn't say that they were used. A filter without a category shows as `other`. Give a
new filter field one in `category` in `edd-galaxy-search/src/measure/shape.rs`.

[With accounts](ACCOUNTS.md), only administrators can read the report. The reader token
can't. Without accounts it follows the dashboard's access rules, so everyone who can
open the dashboard's data can read it.

## Limits

- The counts are only in the API's memory. A restart clears them, and each API process
  has its own. Nothing is written to a database, so the galaxy login needs no new grant.
- 24 clock hours are kept, with 200 groups per hour plus the few that have no shape.
  That is at most about 10 MB (an estimate).
- A search never waits for the counts. If they are in use, the sample is dropped and
  `dropped_since_start` goes up.

To turn it off, start the API with `--disable-galaxy-search-metrics`, or set
`disable_galaxy_search_metrics = true` next to `galaxy_database` in its settings. The
report's `status` is then `disabled`.

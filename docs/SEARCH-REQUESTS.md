# Search requests

The API counts how galaxy searches near a point end and what they cost. The counts
show how often an answer is complete. [Query performance](QUERY-PERFORMANCE.md)
can't show that: a search that runs out of time after many fast statements has no
slow statement.

Administrators see the report in the dashboard at `/backend/search-requests`.

## What is counted

One sample per request to `/v1/galaxy/search/` for `systems`, `bodies`, `stations`,
`markets`, `trades`, `hotspots`, `materials`, `carrier-materials`, `changes`, `colonies`
and `opportunities`. A request that searches again around each result, as `hotspots`
with `sell_radius_ly` does, is still one sample. `searches` says how many searches it ran. Requests to
[public search](PUBLIC-SEARCH.md) count among the others once they are admitted.

Each request that [continues a partial search](GALAXY-SEARCH.md#continue-a-partial-search)
is a sample too, with the kind and the shape of the first request. So a search that needs
three requests counts as two partial answers and a complete one. If the data have changed,
the request counts as `refused`. A token that doesn't work is not counted.
Only the first request can be selected for a longer comparison. A later step
uses work already done, which a fresh search would have to repeat.

Not counted: [searches in the background](GALAXY-SEARCH.md#search-in-the-background),
reads of one system or station, market history, `terms`, the directory, batches, and the
searches that construction plans run. Requests that fail authentication are not counted
either.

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

## Compare incomplete searches with a longer run

The counts say how often a search ran out of time, not whether that mattered. To find
out, the API can run a few of those searches again with more time and compare the two
answers. This is off by default. Turn it on with a table in the API's settings and a
restart:

```toml
[edd-ingest-api.search_comparisons]
one_in = 20        # 1–1000000: the chance of each incomplete search
seconds = 20       # 5–60: how long the search may take when it runs again
most_per_hour = 6  # 1–60
most_total = 100   # 1–1000, until the API restarts
```

These are the defaults. The API refuses to start with values outside the ranges, with
`disable_galaxy_search_metrics`, or with `galaxy_allow_privileged_login`: the login has
to pass the [reader audit](READER-SCOPE.md).

### What is taken

A search is eligible if it answered, ran out of time (`budget_exhausted` or
`statement_timeout`), names its own `center` or `near_system`, and uses no filter that
reads a commander's journal. The draw happens before the search begins, so it doesn't
depend on how the search ends. Everything else that is not taken is counted in
`sampling`, by the first reason that applies: `other_stop`, `private`, `not_drawn`,
`total_reached`, `hour_full`, `queue_full`. `missed` are those that nobody decided
about, because the counts were in use.

The sample is biased, so don't apply its rates to all searches:

- Requests that failed without an answer, such as with `request_deadline`, are not in it.
- Searches from the commander's own position are not in it.
- Comparisons run only in quiet moments. Busy hours are underrepresented.
- The first searches of an hour are more likely to be taken than later ones.

### How it runs

- The whole search runs again from the start, fallbacks included, with the same code,
  filters and limit, around the same center. Only the time differs.
- One runs at a time, on a connection of its own that only reads, called
  `edd-api-galaxy-comparison`. It is closed afterwards.
- It starts once the API's galaxy connections have been free for two seconds, those of
  [searches in the background](GALAXY-SEARCH.md#search-in-the-background) included. A
  request that waits longer than a minute is dropped (`expired`). At most four wait.
- It ends as soon as somebody else uses the galaxy for more than 0.1 seconds, or uses a
  second connection (`yielded`). It also ends when the API stops (`canceled`).
  PostgreSQL then stops the statement within about half a second. This needs a server on
  Linux, macOS or BSD.
- A comparison is never compared again. The answer that somebody got is not changed or
  delayed for it.

### Read the comparisons

`comparisons` in the report covers the time since the API started, whatever `hours` says.
Its `status` is `disabled` without the table. `ended` counts how comparisons ended. Two
of the results have details, in total and in `groups` by kind and shape:

- **`completed`**: the second search looked everywhere it had to.
- **`cut_off_again`**: it ran out of time as well. `is_lower_bound` is true. An unchanged
  best result here doesn't mean that the first answer was right.

| Field | Meaning |
| --- | --- |
| `best_result` | Whether the first row is the `same`, was `replaced`, `appeared` after an empty answer, or there is `still_nothing`. `same_with_other_details` has another market or trader next to it. With two lists, the greater change counts. |
| `listed_results` | Rows that are `new` in the list, `gone` from it, or have other details, and how many `more` it has. |
| `lists_at_the_limit` | Comparisons whose second list is as long as the request allows. `more` is then not the number of all matches. |
| `all_matches` | Only for the `counted` comparisons whose second list is known to have every match: how many the first one lacked. Never for `trades`, which compare only the nearest stations. |
| `searched_radius_share` | The average share of the radius covered `first` and `again`. |
| `not_farther` | Comparisons in which the second search covered no more of the radius. |
| `cost.first` | The search that somebody waited for, without waiting for a connection. |
| `cost.again_from_the_start` | The whole second search. It repeats what the first one did. |
| `cost.beyond_the_first` | The difference: an estimate of what a longer first search would have cost more. |
| `cost.not_slower` | Comparisons that took no longer than the first search. More time was not what they needed. |

### Limitations

- The two searches don't share a snapshot of the database. `data_changed` counts pairs
  whose answers contradict each other in the part that both searched, or whose rows
  differ. They are left out of the results. Changes elsewhere are not noticed.
- Filters by age count back from the time of each search.
- The first search leaves data in the server's memory, so the second is faster than a
  longer first search would have been.
- A search divides its time between strategies, so with more time it can reach its
  answer another way.
- The load that other programs put on the database, or another API process, is not seen.
  The second search holds ordinary read locks for as long as a statement runs.

### Evaluate on a separate copy

Comparisons add load to the database that the API reads, so try them on a copy first:

1. Restore a copy of the galaxy database to a PostgreSQL server that nothing else uses,
   and give a login there the same grants as your
   [galaxy reader](GALAXY-SEARCH.md#a-login-of-its-own).
2. Write settings for a second API with its own `data_dir`, tokens and port. Point its
   `galaxy_database`, `galaxy_user`, `galaxy_database_host` and `galaxy_database_port` at
   the copy. Leave out `eddn` and `maintenance`, so that the copy doesn't change.
3. Add the table with `one_in = 1`, and higher limits if you need them.
4. Send searches that you made up, one at a time, with pauses for the comparisons. Use
   `center` or `near_system`. Don't copy requests of real people.
5. Read `comparisons`. Repeat with another `seconds`, and restart PostgreSQL between runs
   to see how much its memory matters.

The tests in `edd-ingest-api/src/galaxy/typed/comparison_tests.rs` do this with a small
made-up galaxy. They start a PostgreSQL server of their own:

```sh
cargo nextest run --profile database --run-ignored only -p edd-ingest-api -E 'test(comparison_tests)'
```

## Privacy

A shape has only fixed words: categories of the filters in use, the order, and bands of
the radius and the limit. No text, number, name, place or identity from a request is
kept. Filters that read a commander's journal are left out entirely, so the report
doesn't say that they were used. A filter without a category shows as `other`. Give a
new filter field one in `category` in `edd-galaxy-search/src/measure/shape.rs`.

A request that is taken for a comparison stays in the API's memory until it has run
again, for a few minutes at most. Of its answer only hashes and distances are kept, and
only as long. The report then has counts by shape. The API doesn't log requests, but
PostgreSQL can: with `log_min_duration_statement` it logs the values of slow statements,
and comparisons are slow. Only an administrator of the server can turn that off, with
`log_parameter_max_length = 0`.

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

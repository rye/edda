# Which searches are quick

A radius or a limit doesn't say what a search costs. Two requests that look alike can
differ many times over: the nearest rocky body is found at once, and the nearest one of
a rare class needs the whole radius. This page describes how an operator measures
chosen requests, and how a program asks whether a request is known to be quick before
it runs.

Only [public search](PUBLIC-SEARCH.md) uses the answers, if an operator turns it on. By
themselves they grant no access and change no search.

## Ask about a request

`edd_galaxy_search::qualify::classify` takes the kind of a search, the request as clients
send it, the evidence, the operator's criteria, and what the database looks like now. It
only compares these. It starts no search and reads no database.

| Verdict | Meaning |
| --- | --- |
| `proven_within_bounds` | Measurements of this very question, near this place, still apply and are within the bounds. |
| `expensive` | Such measurements are not. |
| `insufficient_evidence` | Nobody knows. Treat it like an expensive request. |

Only the same question counts. After the defaults are filled in, the kind, every filter
with its values, nested filters, the order, the radius and the limit must be equal. The
center must lie in the region that was measured. A smaller radius or limit is another
question: it can choose [another strategy](SEARCH-REQUESTS.md#strategies).

### Reasons

| Reason | Meaning |
| --- | --- |
| `measured` | Each phase has enough samples within the bounds. |
| `too_slow`, `unfinished`, `too_many_statements`, `too_many_blocks` | Too many samples broke this bound. If they broke several, it is the one that most samples broke first, in the order unfinished, statements, blocks, time. |
| `unknown_search`, `invalid_request` | The search doesn't exist, or would refuse the request. |
| `needs_private_data` | The request has no center, so the commander's position would count, or it uses a filter that reads a commander's journal. |
| `place_not_resolved` | It names a system. Looking that up needs the database, so give a center. |
| `not_measured`, `not_measured_here` | Nobody measured this question, or not near this place. |
| `synthetic_data` | It was measured with made-up data only. |
| `withdrawn` | An operator took the evidence back. |
| `evidence_out_of_date` | The evidence is older than allowed, or from the future. |
| `strategy_changed`, `time_limit_changed` | The program searches in another way, or for another time. |
| `environment_unknown` | Nobody looked at the database, or too long ago. |
| `deployment_changed`, `postgres_changed`, `schema_changed`, `settings_changed`, `size_changed` | The database is not as it was: another deployment name, version, set of migrations or usable indexes, planner or memory setting, or size of a table. |
| `phase_missing`, `too_few_clients`, `too_few_samples`, `work_not_measured` | The run lacks something that the criteria need. |
| `inconclusive` | The samples could come from a question on either side of the bounds. |
| `invalid_criteria`, `unknown_format` | The criteria contradict themselves, or the evidence has another format. |

If several measured regions contain the center, the newest run of each counts. One that
shows an expensive search wins. Otherwise the newest decides, even if it proves less than
an older one.

## What counts as proof

Each sample either is within the bounds or is not. It is within them if the answer is
complete and the time, the statements and the blocks are at most those allowed. A partial
answer, an error, a timeout or a canceled search is outside the bounds, however fast it was.

For each phase an exact binomial test (Clopper-Pearson) then says whether the share within
the bounds is high enough. This needs no assumption about how times are distributed, and it
covers completion, slow outliers and work at once. Without a miss, 95 % confidence in a share
of 95 % needs 59 samples, and in 99 % needs 299. Ten bad samples in a row are enough to
call a question expensive, so a run stops measuring it early.

| Phase | Meaning |
| --- | --- |
| `cold` | A new session after emptying the buffers of PostgreSQL. |
| `warm` | Right after the same request. |
| `concurrent` | Several clients with the same question, sharing fewer connections. Waiting for a connection counts. |

All three phases must pass.

### Criteria

The operator sets every one in a JSON file. There are no defaults.
[The example](../edd-galaxy-search/examples/qualification/criteria.json) is for the made-up
galaxy and suits no real one.

| Field | Meaning |
| --- | --- |
| `max_latency_ms`, `max_statements`, `max_blocks` | The bounds of one request. A block has 8 KiB. |
| `min_share_within`, `confidence` | The share of requests within the bounds, and how sure each phase must be of it. |
| `min_samples`, `min_clients` | Samples of each phase, and clients at once. |
| `max_evidence_age_hours`, `max_environment_age_minutes` | How old a run, and the last look at the database, may be. |
| `max_size_change` | How many times larger or smaller a table may be. Tables below 1 MiB count as 1 MiB. |

## Measure

The made-up galaxy needs only local PostgreSQL programs. It starts a server of its own,
measures 20 questions of all eleven kinds, prints the report and removes the server. It takes
about a minute.

```sh
cargo run -p edd-galaxy-search --example qualification -- fixture [BOOK.json]
```

Its report shows what the samples alone would prove, but every decision is
`insufficient_evidence` with `synthetic_data`. No setting changes that.

Evidence for a deployment needs a copy of its galaxy that nobody else uses, on hardware like
the deployment's. Never point this at a live database: it empties the buffers and searches as
fast as it can. It refuses a server that has other clients. For the cold phase the
copy needs PostgreSQL 18 with the extension `pg_buffercache` in the schema `public`, and a
login that may run `pg_buffercache_evict_all`. Measuring work needs PostgreSQL 18
or newer with `track_counts` enabled. The benchmark requires its own copy URL so
that a shell configured with the application's `DATABASE_URL` cannot accidentally
run the benchmark there.

```sh
EDD_QUALIFICATION_COPY_URL=postgres:///galaxy_copy cargo run --release -p edd-galaxy-search \
	--example qualification -- measure PLAN.json CRITERIA.json BOOK.json
```

The plan lists the questions. `within_ly` is the size of the region around the center, and
each sample starts at a random place in it. The places are the same in every run.

```json
{
	"deployment": "small server", "samples": 299, "clients": 8, "connections": 2,
	"cases": [
		{"kind": "bodies", "within_ly": 20, "request":
			{"center": [0, 0, 0], "radius_ly": 100, "limit": 10, "filter": {"landable": true}}}
	]
}
```

`deployment` names the hardware and its usual load. The program can't see those, so evidence
counts only where the operator gives the same name.

The run is added to the book, and the report says what changed since the last run of
the same question: another verdict, or other plans or strategies. The book has the
questions of the plan and what they cost, never requests of players.

To ask about one request without running it:

```sh
DATABASE_URL=postgres:///galaxy cargo run -p edd-galaxy-search --example qualification -- \
	decide BOOK.json CRITERIA.json "small server" bodies '{"center": [1, 2, 3], "limit": 10}'
```

This reads only the catalogs. The settings are compared, so it opens its session with the same
ones as the API's reader.

## Withdraw evidence

- Add an entry to `withdrawn` in the book. It takes back everything measured up to that
  time. A later run counts again.

  ```json
  {"at": "2026-01-02T00:00:00Z", "scope": {"kind": "bodies"}, "why": "slow this morning"}
  ```

  `scope` is `"everything"`, `{"kind": …}` or `{"question": …}` with a question from the book.
- Measure again. The newest run of a question counts, so a slow one ends an older proof.
- Whoever changes how a kind of search finds its rows raises its number in
  `SearchKind::strategy_revision` in [`kind.rs`](../edd-galaxy-search/src/kind.rs). The test
  `measurements_tell_quick_searches_from_expensive_ones` fails if the statements of a
  measured question change, as a reminder.

[Counts of real requests](SEARCH-REQUESTS.md) can be a reason to withdraw evidence. They can't
qualify anything: their shapes leave out the values of the filters and the place, so a common
and a rare class look the same. The same holds for comparisons of incomplete searches.

## For a policy that relies on this

- A decision is about cost only. It doesn't say that a request is safe to answer for
  everyone. `stations`, for example, adds the commander's own reports of brokers to
  its rows.
- Run what was decided about: `Candidate::find` searches with every default filled in, and
  adds nothing from a journal. `Candidate::request` writes that request out.
- Read `Environment` with the login and session settings that searches use, and
  often enough for `max_environment_age_minutes`.
- Keep the time limits, the statement timeout and the limit on requests at once. A proof is
  about a share of requests, not about each.

## Made-up galaxy, measured

2026-12-27, PostgreSQL 18.7 on a busy laptop, 8 clients over 2 connections, 100 samples in
each phase, or 10 where that settled it. The bounds were 100 ms, 10 statements and 20,000
blocks for 95 % of requests with 95 % confidence. Every answer was complete. These numbers show
that the method tells questions apart. They say nothing about a real galaxy.

| Question | Systems nearby | Cold p99 | Warm p99 | Concurrent p99 | Statements | Most blocks | Samples show |
| --- | --- | --- | --- | --- | --- | --- | --- |
| systems `{}`, 100 ly, 20 rows, Sol | 1229–1240 | 8.9 | 2.0 | 9.0 | 3 | 2,112 | within bounds |
| systems `{}`, 100 ly, 20 rows, sparse place | 11–14 | 12.6 | 5.2 | 20.8 | 6 | 2,150 | within bounds |
| systems `{}`, 100 ly, 20 rows, empty place | 0–0 | 11.5 | 4.9 | 18.0 | 7 | 1,942 | within bounds |
| bodies `{"classes":["earthlike_world"]}`, 500 ly, 1 row, Sol | 1229–1240 | 8.9 | 2.5 | 16.2 | 4 | 1,941 | within bounds |
| bodies `{"classes":["earthlike_world"]}`, 450 ly, 2 rows, Sol | 1229–1240 | 41.6 | 34.9 | 161.5 | 12 | 2,268 | too many statements |
| bodies `{"classes":["earthlike_world"]}`, 500 ly, 1 row, sparse place | 11–14 | 46.1 | 38.1 | 176.1 | 12 | 2,238 | too many statements |
| bodies `{"landable":true}`, 500 ly, 10 rows, Sol | 1229–1240 | 8.6 | 1.8 | 7.7 | 3 | 2,230 | within bounds |
| bodies `{"order":"value"}`, 500 ly, 10 rows, Sol | 1229–1240 | 34.5 | 27.8 | 132.5 | 13 | 2,334 | too many statements |
| bodies `{"landable":true,"order":"gravity"}`, 100 ly, 10 rows, Sol | 1229–1240 | 18.4 | 11.6 | 46.8 | 7 | 11,086 | within bounds |
| systems `{"bodies":[{"like":{"ring_classes":["metallic"]}}]}`, 100 ly, 10 rows, Sol | 1229–1240 | 10.6 | 3.4 | 14.1 | 4 | 4,171 | within bounds |
| stations `{"services":["market"]}`, 100 ly, 10 rows, Sol | 1229–1240 | 9.0 | 2.9 | 10.3 | 4 | 2,107 | within bounds |
| markets `{"commodity":"gold"}`, 100 ly, 10 rows, Sol | 1229–1240 | 10.4 | 1.8 | 8.3 | 3 | 2,298 | within bounds |
| trades `{}`, 30 ly, 10 rows, Sol | 1229–1240 | 11.9 | 6.2 | 32.6 | 5 | 2,459 | within bounds |
| hotspots `{"mineral":"platinum"}`, 50 ly, 10 rows, Sol | 1229–1240 | 13.5 | 10.0 | 22.3 | 5 | 3,735 | within bounds |
| hotspots `{"mineral":"platinum","sell_radius_ly":20.0}`, 50 ly, 10 rows, Sol | 1229–1240 | 25.8 | 18.6 | 75.9 | 16 | 9,840 | too many statements |
| materials `{"materials":[{"name":"polonium"}]}`, 50 ly, 10 rows, Sol | 1229–1240 | 53.4 | 40.6 | 151.5 | 56 | 8,396 | too many statements |
| carrier-materials `{"material":"aerogel"}`, 100 ly, 10 rows, Sol | 1229–1240 | 6.7 | 0.7 | 3.5 | 3 | 1,872 | within bounds |
| changes `{}`, 100 ly, 10 rows, Sol | 1229–1240 | 14.2 | 7.8 | 28.0 | 7 | 4,270 | within bounds |

"Systems nearby" counts a cube of 96 light-years around the place. The two searches for
earthlike worlds near Sol differ by 50 light-years and one row. The smaller radius
costs more, because there is no second one to find. The value ranking includes a check
for the optional `body_value_best` index. The fixture has no such index. Installing it
invalidates the measurements, so measure again on a copy with the index.

## What stays uncertain

- Cold samples start with empty PostgreSQL buffers, but the operating system may
  still have the pages. After a restart of the machine, searches can be slower.
- The share holds for random places in the region. Someone who looks for the slowest place
  in it can find it more often.
- Samples count as independent. A slow minute of the machine can hit many at once.
- With 95 % confidence, about one in twenty questions exactly at the limit would still pass
  a phase.
- Writes and other kinds of searches at the same time are not measured. Leave room for them in
  the bounds, or give the copy a like load.
- The size of tables stands for the amount of data. New statistics can change a plan
  while the size, the indexes and the settings stay the same. Only another run shows that, so
  keep the allowed age short.
- Blocks don't include temporary files, and processor time is not measured.
- Not in a sample: looking up a system by name, checking the reader's login, authentication,
  and sending the answer.

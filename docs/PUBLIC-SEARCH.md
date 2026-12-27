# Public search

People without an account can search the galaxy if an operator allows it. It is off unless
the settings turn it on, and then runs only the requests that the operator has approved and
that [measurements](SEARCH-QUALIFICATION.md) prove to be quick. Everything else keeps the
rules for [accounts](ACCOUNTS.md#what-a-request-needs) and the reader token. The searches of
the dashboard, tools and MCP server don't change.

There is no page for visitors yet. These are routes of the API, which the dashboard server
passes on unchanged.

| Route | Answer |
| --- | --- |
| `GET /v1/public/search` | The approved requests that would run now, each with its defaults and region. Any of them can be sent as it is. |
| `POST /v1/public/search/{kind}` | The rows, as from [`/v1/galaxy/search/{kind}`](GALAXY-SEARCH.md#searches-near-a-point) |

Kinds are the nine searches near a point: `systems`, `bodies`, `stations`, `markets`,
`trades`, `hotspots`, `materials`, `carrier-materials` and `changes`. Names, terms, batches,
history and reads of one system or station have no public route.

## What is admitted

A request runs if all of this is true:

- It has a `center`. The position of a commander never takes its place.
- With its defaults filled in, the kind, the filter with nested ones, the order, the radius and
  the limit equal those of an approval, and the center is in the region of that approval. A
  smaller radius or limit is another question.
- The evidence for this question at this place still proves it within the operator's
  criteria.

This is decided without the database. The request then runs in its normalized form, the one
that was decided about.

Who sends it makes no difference: tokens, cookies and other headers are ignored, and query
parameters are refused. An administrator gets the same answer here as a visitor, and has the
full search in the dashboard.

### What is private

These routes have no access to commanders. Requests that would need their data are refused:
those without a center, and filters with `hide_completed`, `technology_broker_type` or
`max_broker_evidence_age_hours`, also inside another filter. Rows of stations leave out
`technology_broker`, which the private search fills in from the journal.

**Everyone can read the approvals**, with their centers and filters. Don't approve a request
around a place that you want to keep to yourself.

### Refusals

```json
{"error": "public_search_refused", "reason": "not_approved",
	"alternatives": [{"kind": "systems", "within_ly": 20, "request": {}}],
	"all_alternatives": "/v1/public/search"}
```

`alternatives` has at most five approved requests that would run now, those of the same kind
first. An answer never repeats the request, and doesn't say why evidence no longer counts.

| Status | `reason` | Meaning |
| --- | --- | --- |
| 400 | `invalid_request` | It can't be read, makes no sense, or has query parameters. |
| 400 | `needs_private_data` | See above. |
| 400 | `place_not_resolved` | It has `near_system`. Looking that up needs the database, so give a `center`. |
| 403 | `not_approved` | The operator hasn't approved this question at this place. |
| 403 | `not_proven` | It is approved, but the evidence is missing, out of date or withdrawn, or shows that it is expensive. |
| 404 | `unknown_search` | There is no public search of this kind. |
| 503 | `unavailable` | The policy can't be read at the moment. |

Other errors have only `error`: 429 `public_search_busy`, and the 503 codes of
[other searches](GALAXY-QUERY.md#search-errors). 408 and 413 have no body.

### Limits

One public search runs at a time, so one of the two connections to the galaxy stays free of
them. A search keeps its place until it has ended, even if the caller has left. Four bodies
are read at once, each for at most three seconds and 4 KiB.

These limits are for all visitors together. Nothing limits one visitor, or how much many
searches cost one after the other. Until that exists, limit the requests per address in the
proxy in front of the dashboard before you open these routes to the internet. The API
accepts 32 connections in total, which visitors and everyone else share.

## Set up

1. Turn on [accounts](ACCOUNTS.md#set-up). The API doesn't start with public search enabled
   and no accounts: a dashboard server for trusted devices would show everything to visitors.
   Enabling the public routes requires an audited, read-only `galaxy_user`.
   The API refuses to enable them with `galaxy_allow_privileged_login`.
2. [Measure](SEARCH-QUALIFICATION.md#measure) the requests that you want to allow, on a copy of
   the galaxy. Made-up data proves nothing.
3. Write the approvals. They look like the cases of the measurement plan:

   ```json
   [{"kind": "bodies", "within_ly": 20, "request":
   {"center": [0, 0, 0], "radius_ly": 100, "limit": 10, "filter": {"landable": true}}}]
   ```

   Up to 100 are possible. Make `within_ly` no larger than what was measured: nothing runs
   outside of the measured region.
4. Add the table without `enabled`, and restart the API:

   ```toml
   [edd-ingest-api.public_search]
   deployment = "small server"
   approvals = "path/to/approvals.json"
   criteria = "path/to/criteria.json"
   evidence = "path/to/book.json"
   ```

   `deployment` is the name in the measurement plan. Relative paths start at the directory of
   the settings. The API must be able to read the files, and nobody else should be able to
   change them.
5. Review the policy, see below.
6. Add `enabled = true` and restart the API.

### Review

Sign in to the dashboard as an administrator and open
`/v1/dashboard/galaxy/public-search`. It works before the policy is enabled.

| Field | Meaning |
| --- | --- |
| `status` | `ready`, `unusable` with the `problem` of a file, `not_read` yet, or `not_configured` |
| `enabled` | Whether the public routes exist |
| `approved` | Each approval as it would run, with every default written out |
| `approved[].decision` | The [verdict, reason](SEARCH-QUALIFICATION.md#reasons) and measurements at its center. Only `proven_within_bounds` runs. |

Check that every request is one that you want everyone to run, and that nothing in it is
private.

The API reads the files and the state of the database every minute. It logs a line that
starts with `public_search_policy` when the number of requests on offer or a problem changes.
Requests that ran are among the [search requests](SEARCH-REQUESTS.md). Refused ones aren't.

### Withdraw

| To stop | Do | Takes effect |
| --- | --- | --- |
| One request | Remove its approval, or [withdraw its evidence](SEARCH-QUALIFICATION.md#withdraw-evidence) | Within about a minute |
| Every request | Replace the approvals with `[]` | Within about a minute |
| The routes themselves | Remove `enabled = true` and restart the API | At once |

A file that can't be read refuses everything until it is fixed. So does a database that
changed since the measurements, or that couldn't be looked at for `max_environment_age_minutes`.
Set that to several minutes. Searches that are already running end as usual.

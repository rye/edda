# Public search

People without an account can search the galaxy if an operator allows it. It is off unless
the settings turn it on, and then runs only the requests that the operator has approved and
that [measurements](SEARCH-QUALIFICATION.md) prove to be quick. Everything else keeps the
rules for [accounts](ACCOUNTS.md#what-a-request-needs) and the reader token. The searches of
the dashboard, tools and MCP server don't change.

The [page for visitors](#the-page-for-visitors) is `/search` of the dashboard. It uses these
routes of the API, which the dashboard server passes on.

| Route | Answer |
| --- | --- |
| `GET /v1/public/search` | The approved requests that would run now, each with its defaults and region. Any of them can be sent as it is. |
| `POST /v1/public/search/{kind}` | The rows, as from [`/v1/galaxy/search/{kind}`](GALAXY-SEARCH.md#searches-near-a-point) |

Kinds are the eleven searches near a point: `systems`, `bodies`, `stations`, `markets`,
`trades`, `hotspots`, `materials`, `carrier-materials`, `changes`, `colonies` and
`opportunities`. Names, terms, routes, batches, history and reads of one system or station
have no public route.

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

The public routes ignore tokens and cookies and refuse query parameters. Administrators
use the same public approvals and [limits](#limits) as visitors here. They keep full search
in the signed-in dashboard. The API uses the [caller address](#who-a-caller-is) for limits.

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
	"alternatives": [{"kind": "systems", "within_ly": 20,
		"request": {"center": [0, 0, 0], "radius_ly": 100, "limit": 10, "filter": {}},
		"differs": ["radius_ly", "filter.order"]}],
	"all_alternatives": "/v1/public/search"}
```

`alternatives` has at most five approved requests that would run now, those of the same kind
first, and among them those that differ least. `differs` names the fields that an alternative
answers another question with: only `kind` if it is of another kind, and `center` if the place
is outside of its region. It is missing if the request couldn't be read. An answer never
repeats the request, and doesn't say why evidence no longer counts. No alternative runs by
itself.

| Status | `reason` | Meaning |
| --- | --- | --- |
| 400 | `invalid_request` | It can't be read, makes no sense, or has query parameters. |
| 400 | `needs_private_data` | See above. |
| 400 | `place_not_resolved` | It has `near_system`. Looking that up needs the database, so give a `center`. |
| 403 | `not_approved` | The operator hasn't approved this question at this place. |
| 403 | `not_proven` | It is approved, but the evidence is missing, out of date or withdrawn, or shows that it is expensive. |
| 403 | `exceeds_limits` | It costs more than one caller ever gets at once. Waiting doesn't help. |
| 404 | `unknown_search` | There is no public search of this kind. |
| 503 | `unavailable` | The policy can't be read at the moment. The only one of these with a `Retry-After`. |

What may work later is a 429 instead, see [limits](#limits). Other errors have only `error`:
the 503 codes of [other searches](GALAXY-QUERY.md#search-errors). 408 and 413 have no body.

### Limits

Each caller has two budgets, and all callers together have the same two:

| Budget | What it counts | One caller | Everyone |
| --- | --- | --- | --- |
| Requests | Every request: searches, refusals, lists and retries. It is taken before anything else is done. | 30 a minute | 300 a minute |
| Search time | What the search took in its [measurements](SEARCH-QUALIFICATION.md#measure): the slowest 1% without other clients, at least 10 ms. It is taken before the search runs. | 3 s a minute | 12 s a minute |

Callers don't state a cost, and nothing they send changes it. One request includes every
search that it runs around its rows, because its measurement does. If a search takes longer
than that, the rest is taken afterwards, and later requests wait for it. Nothing is given
back for a search whose caller left, because the database goes on with it.

A budget holds one minute's worth and refills steadily. So the searches of any `t` minutes
cost at most `t + 1` minutes' worth, and what the last ones took beyond their measurements.
It makes no difference whether that is one large search or many small ones.

At any moment there is also a limit to how much happens at once:

- One public search runs at a time. It keeps its place until it has ended, even if the
  caller has left. Visitors don't line up for a connection that others need, so at least one
  of the two connections to the galaxy stays free of them.
- A caller has at most two requests open.
- Four bodies are read at once, each for at most three seconds and 4 KiB.

What a limit refuses may work later:

```json
{"error": "public_search_limited", "limit": "caller", "retry_after_seconds": 12,
	"alternatives": [], "all_alternatives": "/v1/public/search"}
```

The status is 429, with a `Retry-After` header. `limit` is `caller` or `everyone`. The error is
`public_search_busy` if only a place was missing. If the search time ran out,
`alternatives` has cheaper requests that would run right now. The other limits leave it out,
because the next request would be refused too.

A caller who is over their own limit takes nothing from the budget of the others. But many
callers together can use up the shared one. Then visitors wait, and signed-in users, tools and
the MCP server don't, because none of these limits is for them. The API accepts 32 connections
in total, which visitors and everyone else share. A proxy in front should limit the
connections per address.

The budgets are in memory. They are full after a restart.

#### Who a caller is

A caller is an IP address, and for IPv6 the first 64 bits of it. The API keeps only a hash with
a random key, until the budget is full again. Beyond 4,096 callers at once, new ones share a
budget.

The address is the one that the connection comes from. **Behind a proxy that is the proxy, so
everyone would be the same caller.** The dashboard server is such a proxy. Name each one in
`trusted_proxies`, for example the loopback address if they run on the same computer:

```toml
[edd-ingest-api.public_search]
trusted_proxies = ["127.0.0.1"]
```

The API then takes the last address in `X-Forwarded-For` that isn't one of them. Everything
before that can be made up by the caller, and nobody else is believed at all. The dashboard
server adds the address that it was asked from. Another proxy has to add it or replace the
header, and must not only pass on what it got. Caddy replaces it by default. For nginx use
`$proxy_add_x_forwarded_for`. Name only proxies there: whoever has one of these addresses can
pretend to be any number of callers.

People behind one address, such as in an office, share a budget.

## The page for visitors

Without a session, `/search` of the dashboard shows the sign-in button, the form and every
approved request that would run now, in words and with a button. Without public search it
shows the sign-in page, like every other page.

- Nothing runs before somebody presses a button, and nothing is repeated.
- The form can ask for anything. After a refusal it keeps the question, and the page lists the
  alternatives with what each one changes, such as nearest first instead of best price first.
  An alternative runs when somebody chooses it. Its results say that they are for another
  search, and lead back to the question.
- The page says whether waiting helps. If it does, "Try again" works once the time is over.
- A system that was found can become the place of the next search, if one is approved there.
- The page doesn't call the nearest result the best one, or the best of several small searches
  the best of all.

It asks for no private data, and nothing in it leads to a page that needs an account. Requests
for `trades`, `hotspots`, `carrier-materials`, `changes`, `colonies` and `opportunities` have no form there, so it leaves them out.
Signed-in users keep the full search.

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
   If the dashboard server or another proxy is in front of the API, add
   [`trusted_proxies`](#who-a-caller-is). The limits can be changed too, see
   [below](#adjust-the-limits).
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
| `approved[].cost_ms` | What it takes from the budgets of search time |
| `approved[].within_limits` | Whether one caller can ever run it. Raise `caller_search_ms_per_minute` or withdraw it if not. |
| `load` | The limits and what they did, see [below](#adjust-the-limits) |

Check that every request is one that you want everyone to run, and that nothing in it is
private.

The API reads the files and the state of the database every minute. It logs a line that
begins with `Public search` when the number of requests on offer changes, and one that begins
with `warning: public search` if it can't use the files.
Requests that ran are among the [search requests](SEARCH-REQUESTS.md). Refused ones are only
counted, in `load`.

### Adjust the limits

The defaults, which are cautious and not measured on any installation:

```toml
[edd-ingest-api.public_search.limits]
caller_requests_per_minute = 30
all_requests_per_minute = 300
caller_search_ms_per_minute = 3000
all_search_ms_per_minute = 12000
```

Each is at least 1, one caller never gets more than everyone, and none is above 60,000. The API
doesn't start otherwise. `all_search_ms_per_minute` is the share of one connection to the
database that visitors may use: 12,000 is a fifth of it.

`load` in the review has numbers since the start of the API, and none about a single caller:

| Field | If it grows |
| --- | --- |
| `since_start.requests`, `lists`, `searches`, `refused` | How much visitors ask for, and how much of it the policy refuses |
| `since_start.limited.caller_requests`, `caller_search_ms` | Single callers are over their limit. That is what it is for, unless most of them are people. |
| `since_start.limited.all_requests`, `all_search_ms` | Everyone together is over the limit. Raise it if signed-in searches stay quick, or approve cheaper requests. |
| `since_start.limited.caller_busy`, `all_busy` | Too much at once. Quicker approved requests help, more budget doesn't. |
| `since_start.beyond_measured_ms` compared with `measured_ms` | Searches take longer than measured. [Measure](SEARCH-QUALIFICATION.md#measure) again. |
| `since_start.abandoned` | Callers leave before the answer. They paid for it. |
| `since_start.untrusted_forwards` | Requests had an `X-Forwarded-For` from an address that isn't in `trusted_proxies`. If nearly all do, a proxy is missing there. |
| `since_start.not_told_apart` | There were too many callers at once to give each a budget |
| `now` | The callers that are remembered, the open requests, and what is left of the shared budgets |

Compare the latency of signed-in searches in the [search requests](SEARCH-REQUESTS.md) before
and after you raise a limit.

### Withdraw

| To stop | Do | Takes effect |
| --- | --- | --- |
| One request | Remove its approval, or [withdraw its evidence](SEARCH-QUALIFICATION.md#withdraw-evidence) | Within about a minute |
| Every request | Replace the approvals with `[]` | Within about a minute |
| The routes themselves | Remove `enabled = true` and restart the API | At once |

A file that can't be read refuses everything until it is fixed. So does a database that
changed since the measurements, or that couldn't be looked at for `max_environment_age_minutes`.
Set that to several minutes. Searches that are already running end as usual.

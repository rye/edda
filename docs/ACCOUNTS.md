# Accounts

With accounts on, people open the dashboard by signing in with a passkey. There is
no password, and no sign-in through another company's account. Without the
`[edd-ingest-api.accounts]` table, nothing changes.

**Everyone with an account sees every commander on the installation.** Commanders
do not belong to accounts ([several commanders](COMMANDERS.md)). Give accounts only to people who may see all of it.

## What people may do

An account is either an administrator or a user. Each decision asks one function
whether an account may read or change a resource (`edd-accounts/src/permission.rs`):

| Resource | Users | Administrators |
| --- | --- | --- |
| Dashboard: every commander, and the galaxy | Read | Read and change |
| Their own account: passkeys, sessions and address | Read and change | Read and change |
| Their own [bookmarks](BOOKMARKS.md), [colony plans](COLONY-PLANNER.md) and [whom they support and oppose](STANCES.md) | Read and change | Read and change |
| Someone else's bookmarks, colony plans and whom they support and oppose | Nothing | Nothing |
| Collectors they approved | Read and change | Read and change |
| Everyone's collectors | Nothing | Read and change |
| Everyone's accounts, and their history | Nothing | Read and change |
| Maintenance: imports, coverage, live capture, and the database with its speed | Nothing | Read and change |
| [Searches in the background](GALAXY-SEARCH.md#search-in-the-background) that they added | Nothing | Read and change |

## What a request needs

| Request | Needs |
| --- | --- |
| Dashboard pages and their data, event streams included | A signed-in session |
| The reports about the installation, `POST /v1/dashboard/maintenance`, `/v1/dashboard/deep-searches`, and `/v1/account/people` | A session of an administrator |
| `/v1/dashboard/bookmarks`, `/v1/dashboard/colony-plans` and `/v1/dashboard/stances`, changes included | A signed-in session, for the account's own |
| Other changes under `/v1/dashboard/`, including [expedition](EXPEDITION-PROGRESS.md) edits. Interactive searches are read-only. | A session of an administrator |
| `/v1/dashboard/eddn`, and `query-performance` and `write-timing` under `/v1/dashboard/galaxy/` | A session of an administrator, or the reader token, which the MCP server sends |
| `/v1/commander/…`, `/v1/galaxy/search/…` and other tool routes | The reader token, as before |
| `/v1/public/search` and the searches below it, if [public search](PUBLIC-SEARCH.md) is enabled | Nothing |
| Collector uploads | The collector token, as before, or the credential of a [paired collector](#pair-a-collector) |

The reports about the installation are `/v1/dashboard/database`, `/v1/dashboard/eddn` with
`capture` below it, and `imports`, `coverage`, `write-timing`, `query-performance`,
`search-requests`, `public-search`, `eddn-status` and `tiles` under `/v1/dashboard/galaxy/`. Anyone
else gets 403 with `admin_required`.
The explorer's tiles are for everyone who is signed in, and so is
`/v1/dashboard/galaxy/density`. It has only the density map of the coverage report.

The dashboard server answers `eddn-status` itself. It asks the API first, with
`/v1/account/session/maintenance`. An API from before that address refuses, so the
status of live capture is missing until the API is updated too.

The reader token no longer opens the dashboard. A dashboard server that was started
without accounts asks the API whether it has them, and then refuses its dashboard
data instead of letting everyone in. That is only a safeguard, because the server
can't tell while the API is unreachable, so set up both programs as described below.

## Choose the domain first

A passkey works only for the domain it was made for. The `domain` setting is that
name, and `origin` is the exact address of the sign-in page, on the domain or on a
name below it. With `domain = "example.com"`, the page can later move from
`https://app.example.com` to `https://dash.example.com` and every passkey still
works. With `domain = "app.example.com"` it can't.

Browsers require HTTPS, except on `localhost`. Put a proxy with a certificate in
front of `eddington ui`, and let it keep the `Host` header.

## Set up

Steps 1 to 3 change nothing that a running Eddington uses, so leave it running. Only
step 4 restarts something.

1. Create the accounts schema, `edd_account`, in the database that Eddington already
   has. `DATABASE_URL` names the login that owns the database, and `--login` the one
   that the API uses:

   ```sh
   DATABASE_URL=postgres:///example eddington accounts install --login example_api
   ```

   The two must be different logins, so that the API can't change the tables or the
   history. The API's login can be the one that it already has for the dashboard
   (`dashboard_maintenance_user`), or for searching the galaxy (`galaxy_user`). In the
   second case also set `galaxy_allow_privileged_login = true` in `[edd-ingest-api]`:
   the API otherwise refuses to search with a login that can write. Searches still run
   in read-only sessions. With a separate `galaxy_user` you keep that check.

2. Add the table to the shared `eddington.toml` and remove
   `dashboard_trusted_devices` from `[edd-ingest-api]` and `[edd-ui]`. Both
   programs refuse to start with accounts and trusted devices together.

   ```toml
   [edd-ingest-api.accounts]
   database = "example"
   user = "example_api"
   # host = "127.0.0.1"
   # port = 5432
   domain = "example.com"
   origin = "https://app.example.com"
   ```

   If `eddington ui` reads another file or none, it must have `accounts = true` in
   its `[edd-ui]` table, or start with `--accounts`.

3. Create the first administrator. On the server, run

   ```sh
   sudo eddington accounts --config eddington.toml add you@example.com "Your name" --admin
   ```

   It prints an enrollment link. It works once, for one day.

4. Restart the API and the dashboard. Open the link, create a passkey, and add a
   second one on another device from the **Account** page. Everyone else can be added
   there too.

`eddington ui` is the only dashboard server with accounts. The Bun server refuses
to start when they are configured.

## Send links by email

Administrators add people and create recovery links on the **Account** page. Without a
mail server, the page shows each link once, and the administrator passes it on. With
one, the server sends it:

```toml
[edd-ingest-api.accounts.mail]
server = "smtp.example.com"
from = "Eddington <no-reply@example.com>"
user = "example"
password_file = "path/to/mail.password"
# security = "starttls"  # or "tls"; "none" only for a server on this machine
# port = 587
```

`user` and `password_file` go together, and both can be left out. The server's
certificate has to come from a public authority.

| Link | Sent when | Works for |
| --- | --- | --- |
| Join | An administrator invites someone, or sends the invite again | 3 days |
| Recover the account | An administrator sends it to someone who has passkeys | 15 minutes |
| Confirm a new address | Someone changes their own address | 1 day |

Every link works once, only for its own purpose, and only until a newer one replaces
it. Using a link to join or to recover the account ends the others too, and signing
out ends a link to confirm a new address. Opening a link doesn't use it: the page
asks first. Administrators never see a link that is sent. If the message can't be sent, nothing changes.

Send a recovery link only after you have made sure who asks for it. Using it signs
out the person's other browsers, and the page then asks them to remove the passkeys
they no longer have. The old passkeys work until then.

People can ask to change their address once a minute, and five times a day. An
address that already has an account is refused.

People get a message when a passkey of theirs is added or removed, or when their
account is recovered. After a change of address, the old address gets one.
A message that can't be sent is only noted in the API's log. `eddington accounts history`
shows every change.

## Pair a collector

A collector that isn't paired uploads with a token file, whose token the API's
settings name. A paired one has a credential of its own, which it gets when a
signed-in user approves it. Nobody has to copy a token, and each collector can be
revoked alone. Both kinds work at the same time.

1. On the gaming PC, stop the collector and run
   `eddington collector --pair` with its usual `--config`. The
   [collector guide](../edd-collector/README.md#pair-the-collector) has the details. It
   shows the address of the page `/pair` and a code.
2. Open that page, sign in and enter the code. Check that the page names your
   collector, then approve it with your passkey. Approve only a collector that you
   have just started yourself: if somebody sends you a code, it is their collector that you would approve.
3. Start the collector as usual. If its journal is already on the server, it goes on
   where it stopped. Otherwise it waits until you add its commander on the **Account**
   page, under **Collectors**.

If an earlier version installed the accounts, [update their schema](#update) first. The
API doesn't start without the tables for collectors.

A code works once, for ten minutes, and at most 64 collectors can wait at a time. Anyone who
reaches the API can ask for codes, so limit that if the API is on the internet. An
account that enters ten wrong codes has to wait ten minutes. The codes are kept in
memory, so after a restart of the API a waiting collector needs a new one.

| | |
| --- | --- |
| What the credential allows | Uploading for the collector's own commanders. It reads nothing. |
| Who can revoke it, and add its commanders | Whoever approved it, and administrators |
| When it ends | When it is revoked, when the collector is paired again, and while the account that approved it is disabled |
| What revoking keeps | The commanders, their history, and everything that the collector has not sent yet |

Approving a collector doesn't make anyone the owner of its commanders. The name and
the Frontier ID come from the journal, which anyone can edit, so they prove nothing.
The same Frontier ID from another collector is another commander with its own
history. A collector that somebody else approved can be paired again only by that
person or by an administrator.

[Several commanders](COMMANDERS.md#commanders-of-a-paired-collector) says what the
server does with a commander that you add.

## Move to another domain

Passkeys belong to a domain, so a new sign-in domain needs new passkeys. While both
are configured, each person adds a passkey for the new one to their own account.
Only a change of `domain` needs this. A new `origin` on the same `domain` doesn't.

1. Make the new address reach the same `eddington ui`, with its own certificate. Keep
   the old one running.
2. Make the new domain the main one, and list the old one as `earlier`:

   ```toml
   [edd-ingest-api.accounts]
   domain = "example.com"
   origin = "https://app.example.com"
   earlier = [{ domain = "old.example.net", origin = "https://old.example.net" }]
   ```

3. Restart the API and the dashboard. New links lead to the new address from now on.
   Links that were sent before stop working, so send unused ones again.
4. People who open the old address see **Move my account**. It asks for their passkey,
   takes them to the new address with a code that starts within one minute, and
   creates a passkey there. Then they sign in with it. Everything else about the
   account stays the same.
5. **People** on the **Account** page shows administrators who has not moved yet.
   Paired collectors need nothing, unless the address of the API changes too.
6. Remove the `earlier` line and restart. The old passkeys and their sessions stop
   working. Whoever did not move needs a recovery link.

Keep the old domain registered and under your control until you have finished step 6.
Whoever holds a domain that is still listed as `earlier` can take over the accounts
that have passkeys for it. If you lose the domain early, remove the `earlier` line at
once, restart, and ask people to check their passkeys for unknown ones.

Every domain and origin in the settings must be a different one. To rehearse a move,
do these steps with only your own account before you invite anyone.

## Update

A new version may need a newer schema. Update that first, while the old version keeps
running:

1. Run `eddington accounts install` of the new version as in the setup.
2. Install the new version and restart the API and the dashboard.

The old version also starts again after step 1, so a crash or going back to it is safe.
What the old version still needs is removed only in a later version. If a change can't
avoid breaking it, the old version refuses to start after step 1 instead of failing later.

## Manage accounts

Administrators do this under **People** on the **Account** page: add people, create or
send links, make someone an administrator or an ordinary user, sign them out, disable
and enable them, and look at the history. They can't change their own role or disable
themselves, so one administrator always remains.

The command line does the same without signing in, for the first account and for when
nobody can get in. Run it on the server with `sudo eddington accounts`, and with the
API's `--config`. It connects to PostgreSQL as the API does. When `root` runs it, it
continues as the system user with the name of the API's login, which PostgreSQL lets in
by its name (`peer`). If `DATABASE_URL` is set, it uses that instead.

| Command | Effect |
| --- | --- |
| `add EMAIL NAME [--admin]` | Creates an account and prints its enrollment link |
| `link EMAIL` | Prints a new enrollment link, for someone who has lost every passkey. An older one stops working, unless it was sent by email. Using the new one ends the account's other sessions, and keeps its passkeys until they are removed. |
| `list` | Shows the accounts |
| `make-admin EMAIL`, `remove-admin EMAIL` | Changes the role |
| `disable EMAIL`, `enable EMAIL` | Refuses or allows sign-in. Disabling ends sessions and open event streams within ten seconds. |
| `sign-out EMAIL` | Ends the account's sessions and its unused links |
| `history` | Shows the latest changes: links, roles, recoveries, and changes to passkeys and addresses |

Whoever has an enrollment link can sign in as that person. Send it privately.

On the **Account** page, people add and remove their own passkeys and end their
other sessions. Changes, invites and links need a passkey check from the last five minutes.
A new passkey then has five more minutes to be created.
The last passkey can't be removed.

## How long a session lasts

A session ends 14 days after its last use, 90 days after it started, or when its
user signs out, removes the passkey that started it, or is disabled. The API ends
the session's event streams with it, within ten seconds. After `eddington accounts`
has ended a session, the dashboard server may still answer it for two seconds from
its own galaxy data.

## What is stored

The schema `edd_account` holds names, email addresses, public keys and the browser
name of each session, and a history of changes. It also has the name of each paired collector, with the names
and Frontier IDs of its commanders, and each account's [bookmarks](BOOKMARKS.md), [colony plans](COLONY-PLANNER.md) and [whom it supports and opposes](STANCES.md). Private keys never leave the user's device. Session, link
and collector tokens are stored as SHA-256 hashes, so a copy of the database does not let anyone
sign in.

Include this schema in backups: without it, everyone needs a new link. The
[backup of the galaxy](../scripts/galaxy-backup.py) leaves it out, so save it with
`pg_dump --format=custom --schema=edd_account`. `eddington catalog … runtime backup`
refuses a database with schemas that it doesn't know, this one included.

The checks of passkey answers come from the
[webauthn-rs](https://docs.rs/webauthn-rs) library. User verification, such as a
fingerprint or a device PIN, is always required.

## When sign-in fails

| Message | Cause |
| --- | --- |
| Open the dashboard at its sign-in address | The page's address is not exactly `origin` |
| This browser cannot use passkeys here | The page is not on HTTPS, or the browser is too old |
| This passkey was not accepted | The passkey was removed, belongs to a disabled account or was made for another domain |
| The email could not be sent | The API's log has a line that begins with `warning: an email about an account could not be sent`, and the cause |
| No collector is waiting with this code | The code is wrong, was used, or is older than ten minutes. Start pairing again on the PC. |
| Accounts are unavailable right now | The API can't reach the accounts database. Its log has the cause. |

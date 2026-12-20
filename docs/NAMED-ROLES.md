# Named service roles

Use the [shared example](../eddington.example.toml) as a starting point. Set
the API storage and credential paths, give the reader and collector different
credentials, and enable the role tables at the end. The CLI reads an explicit
`--config PATH` first, then `EDDINGTON_CONFIG`, `EDD_CONFIG`, or deprecated
`EDDA_CONFIG`, then searches upward for `eddington.toml` or the legacy
`edda.toml`. File paths in component tables are relative to the file.

```toml
[roles]
default = "laptop"

[roles.laptop]
components = ["ingest-api", "ui"]
api_bind = "127.0.0.1:8733"
ui_bind = "127.0.0.1:8740"

[roles.host]
components = ["ingest-api"]
galaxy_profile = "public"

[databases.public]
database = "example_galaxy_db"
user = "example_galaxy_reader"
```

```sh
cargo run -- roles list
cargo run -- run laptop
eddington --config /path/to/host.toml run host
```

Bare `eddington` requires an explicit default. Role names are only resolved
after `run`, so naming a role `ui` leaves `eddington ui` unchanged. Direct
commands use their own flags and need no role definitions.

The first supported components are `ingest-api` and `ui`. Listener overrides
apply to that role alone. Set `[edd-ui].upstream` or `[reader].server` explicitly
to the API origin, including the correct port if you override its listener.
The [dashboard access settings](UI-CLI.md) still apply. A profile supplies
galaxy reader connection options to the API. Keep passwords in PostgreSQL's
credential facilities. The role never creates a database or starts PostgreSQL.

The CLI validates both sets of arguments and rejects duplicate listeners
before starting either service. A service failure or a shutdown signal
requests shutdown of the whole role and waits for both services to return.
Already written application state is retained. On Unix, run the synthetic
lifecycle check with `python3 scripts/check-roles.py /path/to/eddington`
after building the CLI. It owns temporary files and loopback listeners.

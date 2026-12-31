# Eddington journal collector

The collector sends complete Elite Dangerous journal lines and the game's
companion JSON files, such as market prices and cargo, to an Eddington server.
It forwards journal lines unchanged and does not interpret game events. A
[paired](#pair-the-collector) collector also reads the name and the Frontier ID of the
commander, to keep the journals of several commanders apart.

The Windows package includes this file as `COLLECTOR.md`. Its upgrade steps need
only the extracted package and an existing enrollment: no Rust, source checkout
or internet download. To build the program yourself, see
[Build from source](#build-from-source).

| Packaged file | Contents |
| --- | --- |
| `eddington.exe` | The collector and its offline admin command |
| `COLLECTOR.md` | This guide |
| `COLLECTOR-RECOVERY.md` | Rejections, pause and retry in detail |
| `DIRECT-TLS.md` | HTTPS and private certificate authorities |
| `build.json` | Source revision and compiler details |
| `SHA256SUMS` | SHA-256 hashes of the files above |

## Upgrade an existing Windows collector

This replaces only the program. Keep the collector ID, state directory, journal
directory and token file you already use. Keep the server address too: change it
later, as a [separate step](#change-the-server-address).

Run the commands in one PowerShell window, in the extracted folder.

### 1. Check the package

```powershell
$ErrorActionPreference = 'Stop'
$Files = @('eddington.exe', 'COLLECTOR.md', 'COLLECTOR-RECOVERY.md', 'DIRECT-TLS.md', 'build.json')
Get-Content .\SHA256SUMS | ForEach-Object {
  $Expected, $Name = $_ -split '  ', 2
  if ($Name -notin $Files) { throw "Unexpected or duplicate file $Name" }
  $Actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $Name).Hash
  if ($Actual -ne $Expected) { throw "Hash mismatch for $Name" }
  $Files = @($Files | Where-Object { $_ -ne $Name })
}
if ($Files.Count) { throw "Missing hashes for $Files" }
```

Only after the check succeeds, try both commands. The hashes detect damage.
They come with the package, so obtain it from a trusted source.

```powershell
.\eddington.exe collector --help
.\eddington.exe collector-admin --help
```

These commands contact no server and read no collector state. If Windows reports
a missing `VCRUNTIME140.dll`, check for the x64 Microsoft Visual C++ Redistributable.

### 2. Find the settings and stop the old collector

Look at the shortcut, script or scheduled task that starts the old collector.
Note its `--config` path, any other options, and its **Start in** folder. The
settings are in that file or in those options.

Press Ctrl+C in the old collector's window and wait for it to exit. Disable
anything that starts it automatically. For a background task, use End in Task
Scheduler and wait for it to exit. Check that no collector remains.

```powershell
Get-Process edda-collector, edd-collector, eddington -ErrorAction SilentlyContinue |
  Select-Object Id, ProcessName, Path
```

Unsent lines stay in the state directory while the collector is stopped.

### 3. Record and back up the state

Set `$State` to the existing `state_dir`, not to a new folder:

```powershell
$State = "$env:LOCALAPPDATA\Eddington\collector"
$Backup = "$State-backup-$(Get-Date -Format yyyyMMdd-HHmmss)"
.\eddington.exe collector-admin --state-dir $State status
Copy-Item -LiteralPath $State -Destination $Backup -Recurse -ErrorAction Stop
```

Save the status output. You will compare `collector_id`, `stream_id`,
`next_sequence` and `pending_records` later. If the command says that an existing
state directory or snapshot is required, the path is wrong. If it says that
another collector is using the directory, the old one is still running.

The backup contains private journal lines. It is for investigation only:
[do not run a collector from it](#go-back-to-the-old-program). Leave the token
file where it is.

### 4. Write the configuration

Save this as a new file, for example
`C:\Users\YOUR_USER\AppData\Local\Eddington\collector.toml`, in UTF-8. Replace
every value with your existing one. Carry over other options too, including
companion file settings, polling interval and spool limit. Use absolute paths
when moving the file so it still points to the same data.

```toml
server = 'https://eddington.example:8733'
collector_id = 'game-pc'
journal_dir = 'C:\Users\YOUR_USER\Saved Games\Frontier Developments\Elite Dangerous'
state_dir = 'C:\Users\YOUR_USER\AppData\Local\Eddington\collector'
token_file = 'C:\Users\YOUR_USER\AppData\Local\Eddington\collector.token'
# Only for a server certificate from a private authority:
# ca_file = 'C:\Users\YOUR_USER\AppData\Local\Eddington\lan-ca.pem'
```

- Put Windows paths in single quotes. In double quotes, TOML treats `\` as an
  escape character. TOML does not expand `%LOCALAPPDATA%` or `$env:LOCALAPPDATA`.
- HTTPS is required by default. If the existing server uses plain HTTP, keep
  `allow_insecure_http = true` for now. HTTP sends the token and journals
  unencrypted.
- An existing configuration also works. See [Configuration](#configuration)
  for shared files and old names.

### 5. Check the configuration without sending anything

A paused collector reads its configuration, then exits before it reads the token
or journals or contacts the server:

```powershell
$Config = "$env:LOCALAPPDATA\Eddington\collector.toml"
.\eddington.exe collector-admin --state-dir $State pause
.\eddington.exe collector --config $Config --token-file .\no-such-token
```

The nonexistent token file is deliberate. If `state_dir` is wrong, the collector
stops there instead of starting a new stream.

Expect `The collector is paused and sends nothing`, with the `pending_records` value
you saved.
A credential file error means that `state_dir` does not name the paused state.
Correct it and repeat the check. This check does not test the token, the
`collector_id`, the journal path or the connection.

### 6. Start the new collector

Check that `collector_id` in the file matches the saved status, then run:

```powershell
.\eddington.exe collector-admin --state-dir $State resume
.\eddington.exe collector --config $Config --once
```

`--once` sends what is waiting and exits, or stops with an error and keeps
unsent lines. [Check the acknowledgements](#check-acknowledgements), then start
it normally:

```powershell
.\eddington.exe collector --config $Config
```

Finally, point the shortcut or task at the new `eddington.exe`, with the
arguments `collector --config "C:\full\path\collector.toml"`. The old
standalone program did not take the word `collector`. Never enable both the old
and new entries.

## Pair the collector

If the server has [accounts](https://github.com/rye/edda/blob/main/docs/ACCOUNTS.md),
a signed-in user can approve the collector, which then gets a credential of its own
instead of the shared token file.

1. Stop the running collector.
2. Ask for a code:

   ```powershell
   .\eddington.exe collector --config $Config --pair
   ```

   ```text
   To pair this collector, open https://app.example.com/pair
   and enter the code BCDF-GHJK
   ```

3. Open the page on any device, sign in, enter the code and approve the collector.
   The program says `The collector is paired` and exits.
4. Start the collector as usual, without `--pair`. You can remove `token_file` from
   the configuration.

A new collector needs no token file at all. If it has neither a token file nor a
credential, it shows a code when it starts and goes on once it is approved.

Pairing keeps the `collector_id`, the state directory, the position in every journal
file and the lines that are not sent yet. Do the same to pair again after somebody
has revoked the credential. Until then the collector stops with
`the server no longer accepts this collector`, and loses nothing.

**The credential** is the file `collector.credential` in the state directory, which
only your user account can read. It is used instead of `token_file`. To go back to the
token file, delete it. The collector then sends only the commander that the state
directory belongs to.

**Commanders.** The collector sends each commander's lines to that commander only. A
commander that the server doesn't have yet waits:

```text
Commander Jameson (F1234567) is new. Their journal stays on this PC until you accept them at https://app.example.com/account
```

Its lines stay in the game's journal files, so don't delete those. The state directory
belongs to the commander with most of the lines that were sent before. Every other one
has a state directory of its own, `commanders\FRONTIER_ID` inside it, which is what
`collector-admin` needs for that commander. If one commander fails, the others go on without delay.

If the game goes on with a session in another file, that file belongs to the same
commander. Other files that name no commander stay in the journal folder and are not sent. That
happens if the game closed in its main menu. Journals from before 2018 have a name but no
Frontier ID. They are sent if a later file has the same name with an ID.

If journal files that the collector sent before are gone, it may not know whose they
were. It then asks for `--commander` with the Frontier ID of that commander, which you
need only once. The ID starts with `F` and is in the game's journal files.

An old collector program doesn't know about commanders. Do not start one again after
pairing if several commanders share the journal folder: it would mix them.

## Check acknowledgements

The collector removes a line from its queue only after the server confirms it:

```text
The collector is ready. Stream ID: STREAM_ID. Journal lines waiting to be sent: N
The server has stored all journal lines up to number N. Still waiting to be sent: 0
The server has stored Market.json
```

The stream ID must equal the saved `stream_id`. The other lines appear only
when there is something to send, so play until the game writes new journal lines.
`Sending` alone is not an acknowledgement.

To check the saved state, stop the collector and run `collector-admin status`
again. Expect the same `collector_id` and `stream_id`, a `next_sequence` that is
not lower than before, `"blocked": false` and `"pending_records": 0`. These
values describe delivery. They do not prove that every old journal file was
captured.

## If the server refuses the collector

Leave the state directory as it is. Deleting it creates a new stream, which the
server refuses, and loses the unsent lines. Do not edit snapshots or change
`collector_id` to get past an error.

| Message | What to do |
| --- | --- |
| `401` | The server does not accept the token. Check `token_file` with the server operator. |
| `the server no longer accepts this collector` | It was revoked, or whoever approved it lost access. [Pair it again](#pair-the-collector). |
| `this server has no accounts` | Only a server with accounts can pair a collector. Use `token_file`. |
| `its journal belongs to another paired collector` | This state directory is a copy, or was paired under another ID. Ask the server operator. |
| `403` | The server expects another collector ID. Check `server` and `collector_id` against the saved status. |
| `409` | The server is enrolled with another stream. Check that `server` and `state_dir` are the original ones. |
| `state directory belongs to another collector ID` | `collector_id` or `state_dir` is wrong. Use the saved values. |
| `another collector is using this state directory` | Stop the other collector. |
| `the server refused ... journal lines`, or `refused journal lines earlier` | Follow the steps below. |
| `the server refused` a file such as `Market.json`, with another status | The server may be too old for companion files. Upgrade it, or use `--no-companion-files` until then. |

If the values are right and the conflict remains, stop the collector. Give the
server operator the `collector-admin status` output, which contains no journal
lines or token. The operator must resolve the enrollment on the server.

After a durable rejection, `status` shows a report ID and reason codes. Once the
cause is fixed on the server, allow one retry of that exact report:

```powershell
.\eddington.exe collector-admin --state-dir $State retry-rejections --report-id REPORT_ID
```

This keeps the queued lines and their sequence numbers. `COLLECTOR-RECOVERY.md`
has the details.

## Go back to the old program

1. Stop the new collector and disable whatever starts it.
2. Run `collector-admin status`. If `paused` is true, run `resume`.
3. Start the old program with its old configuration and the **current** state
   directory.

Do not restore the backup over the current state or run a collector from it. The
backup does not know what was sent since the upgrade. It would use the same
sequence numbers for different lines and cause conflicts. For the same reason,
never run two collectors from copies of one state directory, on one PC or two.

If the old program cannot read the current state, leave it stopped. Keep the
state and the game's journal files, and investigate before trying again.

## Change the server address

**Verify the destination before sending anything.** An empty filesystem-backed
API can enroll the first stream it receives and acknowledge new lines despite
missing earlier ones. Those lines then leave the local queue. An empty queue
and the local `next_sequence` counter alone cannot prove server continuity.

1. Stop automatic collection. With the old address still configured, run the
   collector with `--once` to drain pending lines. Save `collector-admin status`.
   If delivery fails, the queue is nonempty or the stream is blocked, stop here
   and reconcile with the operator before switching.
2. Keep the collector stopped. Have the operator verify the destination has
   the same journal archive, `collector_id` and `stream_id`. The authenticated
   `GET /v1/commander/context` must show `transport_gap` false and
   `received_through` equal to the saved `next_sequence` minus one. For example,
   if the next line is 5,001, the destination must hold through 5,000.
3. Change `server` and check shortcut overrides. For HTTPS the host name must
   match the certificate. Add `ca_file` if a private authority issued it.
   Remove `allow_insecure_http` and any `--allow-insecure-http` flag.
4. [Check acknowledgements](#check-acknowledgements) after a new journal line.
   The first new `stored all journal lines up to number N` must show at least the
   saved `next_sequence`. If it falls short, stop immediately. Preserve both
   server archives and current collector state for reconciliation. Do not
   switch back to a stale server or restore an earlier collector snapshot.

## Configuration

Always pass `--config` with a full path. The collector then uses that file
regardless of the folder it starts in.

**Standalone file.** The example above has settings at the top level and no
`[tables]`. Files written for the old standalone collector have this form and
the same setting names, so they still work.

**Shared file.** `eddington.toml` can hold settings for several programs. The
collector reads only its own table:

```toml
[edd-collector]
server = 'https://eddington.example:8733'
collector_id = 'game-pc'
journal_dir = 'C:\Users\YOUR_USER\Saved Games\Frontier Developments\Elite Dangerous'
state_dir = 'C:\Users\YOUR_USER\AppData\Local\Eddington\collector'
token_file = 'C:\Users\YOUR_USER\AppData\Local\Eddington\collector.token'
```

The old table name `[edda-collector]` works with a warning. If a shared file has
neither table, the collector looks for an old `config.toml` instead, even when
you passed the shared file with `--config`.

**Overrides.** From strongest to weakest:

1. Options in the command, shortcut or task, such as `--server`. Check old
   shortcuts for these: they win over the file.
2. The file named by `--config`.
3. Without `--config`, the file named by `EDDINGTON_CONFIG`, then `EDD_CONFIG`,
   then the deprecated `EDDA_CONFIG`.
4. Without any of those, the nearest `eddington.toml` or deprecated `edda.toml`
   in the starting folder or its parents.
5. If no collector settings were found, `config.toml` in the starting folder,
   then in its `edd-collector`, `edda-collector` or `apps` subfolders. The
   collector may move `apps\edd-collector\config.toml` to
   `edd-collector\config.toml`.

Environment variables choose only the file; they do not set individual values.
To see which are set:

```powershell
Get-ChildItem Env:EDDINGTON_CONFIG, Env:EDD_CONFIG, Env:EDDA_CONFIG -ErrorAction SilentlyContinue
```

Relative paths in a file start from that file's folder. Relative paths in
options start from the shortcut's **Start in** folder. `--no-config` ignores all
files and the environment, so every required setting must be an option.
`collector-admin` reads no configuration and always needs `--state-dir`.

## Behavior and limits

- **State.** The state directory holds the collector and stream identity, the
  position in each journal file and unsent lines. A lock stops two local
  collectors from sharing it. Current and previous snapshots are kept.
- **Capture.** Complete lines and their positions are saved together, at most
  256 lines at a time, before upload. Queued lines are sent before more are read.
  A partial last line waits until the game finishes it.
- **Delivery.** The collector checks for new lines every two seconds by default.
  Temporary failures are retried with increasing, randomized delays. `--once`
  exits on them instead. Only a matching receipt removes lines from the queue.
- **Size.** `max_spool_bytes` limits a saved snapshot to 16 MiB by default (2 to
  64 MiB allowed). Allow about three times that on disk, plus 64 KiB per snapshot
  for a rejection report. Lines are limited to 1 MiB and batches to 4 MiB. When
  the queue is full, capture waits. An oversized or non-UTF-8 line stops the
  collector with an error; nothing is skipped or cut.
- **Order.** Journal files are read from the oldest to the newest. That includes files
  from before 2022, whose names have another form.
- **Credentials.** The token must be a regular file of at most 4096 bytes, not a
  symbolic link. Keep it and its folder private.
- **Certificates.** `ca_file` adds a private authority for this program only. It
  does not change Windows trust or turn off host name checks.
- **Changed journals.** A file that shrinks, or whose first or last captured line
  changes, is captured again as a new file. An edit that keeps the length and
  those lines can be missed.
- **Lost journals.** Lines deleted before capture cannot be recovered. Keep the
  game's journal files while the collector is stopped, paused or full.

Behavior after a Windows crash or power loss, Windows file permissions and
full-history throughput still need validation.

## Build from source

With Rust installed, run from the repository root:

```powershell
cargo build --release -p eddington --no-default-features --features collector
.\target\release\eddington.exe collector --config C:\full\path\collector.toml
```

A checkout also has `edd-collector/config.toml.example`. To build the package
with its hashes, see the
[Windows build guide](https://github.com/rye/edda/blob/main/docs/WINDOWS-COLLECTOR-BUILD.md).
More detail is in the guides for
[companion files](https://github.com/rye/edda/blob/main/docs/COMPANION-FILES.md),
[collector recovery](https://github.com/rye/edda/blob/main/docs/COLLECTOR-RECOVERY.md)
and [direct TLS](https://github.com/rye/edda/blob/main/docs/DIRECT-TLS.md).

# What a rolling Spansh dump added

The import of a `day`, `week` or `month` dump counts what its records change in
the galaxy tables. Use the numbers to compare the tiers with what they cost.

## Read the report

```sh
"$EDDINGTON" galaxy --root "$ROOT" status
```

If the root has a rolling dump, one line is a JSON object with
`spansh_contributions`. It lists the newest 32 generations, newest cutoff first.
`generations_truncated` says whether there are more. The command reads files of
the root and no database.

| Field | Meaning |
|---|---|
| `tier`, `artifact`, `etag`, `source_url` | Which generation this is |
| `import_complete` | Whether the whole dump is in the tables |
| `measurement`, `reasons` | Whether the numbers are complete, and why not |
| `window` | The time that the dump covers. The `basis` is `observed` if it comes from the records, and `nominal` if it comes from the schedule. `null` if the dump has no usable window |
| `compressed_bytes` | Size of the dump |
| `processing_seconds` | Time to read, merge and measure it |
| `records` | Records by what became of them |
| `added` | What they changed, for `systems`, `bodies` and `stations` |
| `capture` | What is known about live capture in the window |

## What is counted

The unit is an observation: what one record says about one system, body or
station. The same thing counts again in another record. A body that a record only
names as a parent counts too. Each observation has one outcome, and `observed` is
their sum:

| Count | The merge |
|---|---|
| `new` | stored something that was not there |
| `changed` | replaced or removed a stored value |
| `filled` | only added facts that were unknown |
| `refreshed` | only changed times or sources |
| `unchanged` | changed nothing |
| `not_stored` | could not store it, because nothing says where it is |

An observation that fits several rows has the first of them. So one that changes
a value and also fills another is `changed`. `changed_and_filled` says how many
of those there are. It is part of `changed`, and not another outcome.

The counts compare the stored rows right before a merge with those right after
it, in the same transaction. That gives these rules:

- The state before can come from EDDN, an archive, or another dump. Live messages
  are merged between two parts of a dump.
- Zero is a value. A number that was missing and is zero now is `filled`, and one
  that becomes zero is `changed`.
- What a report leaves out stays as it is, and is no change. Some lists are
  complete, such as the factions of a system or the goods of a market. There,
  another entry is `changed`, and so is one that is gone. The first such list is
  `filled`, even if it is empty.
- An older record can still fill what nobody reported. Otherwise it is
  `unchanged`.
- Body IDs are only unique within a system.

A system counts with its factions and powers, a body with its rings and signals,
and a station with its market. These are the tables `system`, `system_faction`,
`system_power`, `body`, `ring`, `body_signal`, `station` and `market`. The counts
leave out history, values derived for bodies, dictionary entries, faction allegiance
and government in `galaxy.faction`, and fields without a place in the model
(`unmapped_fact`).

## What the counts do not say

**A gain does not show that EDDN missed something.** The dump can have a fact
from another source, from before capture began, or from a message that arrived
after the merge. Compare the counts with `capture`, and do not add them up as
lost messages.

- `changed` includes differences in how sources write the same fact, such as
  rounding. Spansh does not report the happiness of factions, so a newer list of
  factions from a dump removes it.
- Live messages that waited for a system or station are merged once a dump brings
  it. Their changes are not counted.
- Generations overlap. What one of them added is `unchanged` or `refreshed` in the
  next one, so the order of imports decides which gets the credit.

## Records and incomplete numbers

`records.read` is the position in the dump. Each record up to there is one of
these:

| Count | Meaning |
|---|---|
| `merged` | It is in the tables |
| `refused` | The database refused its data |
| `unreadable` | It is not a valid record |
| `ignored` | It has nothing for the tables |

Only merged records can have observations in `added`. `unmeasured` counts records
of any of these kinds that `added` leaves out, because an earlier attempt may have
merged them. If the import began before it measured, records from before then are
in `unmeasured` alone.

| `measurement` | Meaning |
|---|---|
| `complete` | The import is complete, and every record was measured |
| `partial` | The numbers are a lower bound. `reasons` says what is missing |
| `unavailable` | There are no numbers, as for imports by earlier releases |

The numbers are saved with the position of the import, in
`ROOT/imports/<artifact>-<scope>.json`, and only for committed merges. An import
that stops cleanly goes on without a loss. After a crash the merges since the last
checkpoint are repeated, and would seem to add nothing. So the import first writes
how far it is about to merge into `galaxy.source_position`, with the source
`measured spansh <artifact>`. The next attempt does not measure records up to
there. Normally the importer deletes this row after saving the completed
checkpoint. A crash between these steps can leave a row behind. It does not
change the completed report.

If an older version crashed after merging records but before saving its first
checkpoint, there is no evidence of that work. On upgrade, a repeated import
can report complete measurements and count those records as unchanged.

Importing a complete generation again changes nothing in the report. If its
checkpoint is lost, the numbers are too.

`processing_seconds` leaves out the download, checking the file, waiting for live
messages, and what a crashed attempt did after its last checkpoint. Measuring adds
reads by key and temporary tables to each merge. It does not read whole tables or
keep records.

## Capture in the window

`capture.evidence` says how much of the window the root's capture log and listener
status cover:

| Evidence | Meaning |
|---|---|
| `none` | Nothing is known, so `interruptions` is `null` |
| `partial` | Interruptions are known only from `evidence_from` to `evidence_until`, or the log has invalid lines |
| `complete` | Every recorded interruption is known. A count of zero means that none was recorded |

`interruptions` has the number that overlap the window, the seconds of overlap,
and the newest eight. Even complete evidence does not prove that every message
arrived, because the EDDN relay does not confirm delivery. The log has times of
receipt, and the window has times of observation, which can be earlier. A root
that captures nothing itself has no evidence.

Full dumps, archives and live messages are not measured, and appear nowhere in
this report.

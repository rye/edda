# Eddington UI

The dashboard has these pages. `/` opens the first.

| Page | Shows |
| --- | --- |
| `/explorer` | Galaxy: the full-screen [galaxy explorer](#galaxy-explorer) |
| `/search` | [Searches](#search) for markets, stations and systems |
| `/system/{address}` | [One system](#systems-and-stations): its factions and their influence, bodies and stations |
| `/station/{id}` | [One station](#systems-and-stations): services, market, outfitting and shipyard, or the progress of a construction site |
| `/bookmarks` | The places that a player [keeps](../../docs/BOOKMARKS.md), to find, sort and change |
| `/commander` | The commander's journal-derived state, material filter and shared voice controls |
| `/backend` | Maintenance: coverage, imports and operational reports |
| `/account` | The signed-in person's [account](../../docs/ACCOUNTS.md), if the server has accounts |

With accounts, only administrators see Maintenance. Anyone else who opens one of its
addresses reads that it is for administrators, and the page requests none of its feeds.
The server [refuses those feeds](../../docs/ACCOUNTS.md#what-a-request-needs) to them too.
Without accounts, everyone may open it.

`/galaxy` was an earlier page. It redirects to `/explorer` and keeps the selected system.

The system inspector on the galaxy map opens the page of the system, and nearby station and
market searches there. Commander links its last confirmed location to the same places, when
its address is known. The [search bar](#search-bar) in the header flies to a system on the map, and opens its
page from anywhere else. Service choices on the station
search replace only the selected services. Adjust pad size, carrier access and
arrival distance, then submit the search.

Maintenance has these sections. `/backend` opens the first, and an unknown section
shows a message with the section links.

| Section | Path | Shows |
| --- | --- | --- |
| Coverage & imports | `/backend/coverage` | [Which days are covered](#coverage--imports), the import of the latest dumps, and the [timeline](#coverage-timeline) of their sources |
| Map tiles | `/backend/map-tiles` | [Which galaxy map is live](#map-tiles), and how to build, check and publish a new one or go back |
| Status | `/backend/status` | [What needs attention](#maintenance-status) in live capture and Spansh updates, and links to the detailed reports |
| Live capture | `/backend/ingest` | [Whether EDDN capture is healthy](#eddn-health), [what became of the messages](#eddn-message-outcomes), and public events near the commander |
| Live events | `/backend/events` | The collector's live event list and inspector, and voice controls |
| Import worker | `/backend/backfill` | [Import progress and Spansh maintenance](#import-worker) |
| Write speed | `/backend/timing` | [Write latency](#write-speed) and throughput by phase for imports and EDDN |
| Slow queries | `/backend/query-performance` | [Findings](#slow-queries), the costliest database statements and the state of the collector |
| Search results | `/backend/search-requests` | [How many galaxy searches answer in full](../../docs/SEARCH-REQUESTS.md), why the others stop, and what they cost |
| Snapshots | `/backend/snapshots` | Totals of the store and import snapshots, the coverage each one recorded, and density |
| Storage | `/backend/storage` | Database sizes, activity and maintenance operations |
| Map sound | `/backend/map-sound` | Tune the galaxy map soundscape in this browser and open the live controls |

Only the open section is mounted, so only its feeds are requested. Live capture
polls its feed every second while it is open, and leaving it clears its retained
events and delivery filter. The collector stream is the exception: it stays open
on every page because voice and Commander depend on it.

`/backfill`, `/events`, `/ingest` and `/storage` redirect to the section of the
same name, and `/next/backfill` redirects to `/backend/backfill`. Both the
server and the client router redirect and keep query parameters.

The pages share one React shell, theme, and authenticated collector
connection. The collector feeds a bounded in-memory list across React route
changes. Freeze holds the displayed rows while intake continues. Clear
removes the retained rows. Leaving Live events resets its filters, freeze,
and selection. The collector stream starts at a live watermark
and does not replay activity missed during a disconnect.

The Live events inspector filters by text, source, and event type and shows
parsed payload fields, payload JSON, or the envelope. Selecting an event moves
focus to its details. Use the back button there to return to the selected row
or, if it has left the list, to the list itself.

Commander has a section for each part of a player's life, in `src/next/commander`.
The open one is in the address as `?tab=`, and what is open inside it as `view`,
`ship`, `kind` or `look`. The names of systems and stations open their own pages, where the game says which ones they are.

| Section | Address | Shows |
| --- | --- | --- |
| Overview | `/commander` | The commander, ship and system, what to do next, balance and the closest promotions |
| Ships | `?tab=ships` | The fleet, stored modules (`view=modules`) and one ship with its modules (`ship=<id>`) |
| Materials | `?tab=inventory` | Materials by grade or as a list, cargo (`view=cargo`) and the ship locker (`view=locker`) |
| Ranks & reputation | `?tab=ranks` | Ranks, reputation, engineers and milestones from the lifetime totals |
| Missions | `?tab=missions` | Active missions, community goals and past missions |
| Exploration | `?tab=exploration` | Unsold data, the survey of the system, bodies worth a visit, the body at hand and pockets of [stars without a scan](../../docs/EXPLORATION-POTENTIAL.md#near-the-commander) nearby |
| Travel | `?tab=travel` | What happened lately, plotted routes (`view=routes`) with what the public catalog lacked before the plot, and the live journal (`view=live`) with a filter and details |
| Colonies | `?tab=colonies` | Plans for systems to colonize with their build order, bodies, economies and shopping list, and the construction sites from the journal. `&system=` with an address starts or opens a plan. See [the colony planner](../../docs/COLONY-PLANNER.md) |

The game's list of a ship's modules has no empty slots. `ship-layouts.ts` has the slots of each type of ship, and `ship-slots.ts`
puts the modules into them. [Owned ships](../../docs/OWNED-SHIPS.md#slots-of-each-ship) has the sources and what happens when the
journal disagrees. Both load with the page of a ship. Add a new ship there when its slots are confirmed. Until then, its symbol
goes on the list in `test/ship-slots.test.ts`, and its page shows only what is fitted.

A section reads only what it shows, once a minute and after the game writes something
that can change it. `changes.ts` has the reads that each event can change, and a test
compares it with the [event table](../../docs/JOURNAL-EVENT-SUPPORT.md). An event
renews a read at most every 12 seconds, and an event that is not in the map renews
nothing. A hidden page asks for nothing.

The server answers only two to four private reads at once and refuses the others with
503. So they all go through `src/next/private-reads.ts`, which has two on the way at
most over the whole page and starts with what it still lacks. It asks again up to three
times, after a growing, slightly random wait, while the old values stay. Factions and past missions
are read a page at a time. The others come with a search or on request, and until then
the page says how many are missing.

A route is in the address as `route`, and a second one to compare it with as `compare`. An
unknown one opens the latest. Its totals and waypoints come from the
[reconnaissance read](../../docs/COMPANION-FILES.md#what-the-catalog-lacked-before-a-plot),
64 waypoints at a time and always for one route ID, so a new plot can't mix with the pages of an older one.

Each part of a section says how old the newest journal entry behind it is. If a read
fails, the section keeps the last answer, says how old that is, and offers another
try. A fact that no journal entry states is unknown and never zero, and a gap in the
journal is said once.

The voice menu on Commander and the controls on Live events share one voice player. Enabling voice on either page
opts in for the current shell session. Trusted-device mode uses the announcement WebSocket,
and token mode uses authenticated announcement SSE.

Bun injects an external bridge into the legacy HTML so its tabs and old
hashes open their React routes.

### Components

`src/next/ui` has the parts that pages are built from. Import them from `../ui`, and charts from
`../ui/chart`, because only some pages need the chart library.

| Part | For |
| --- | --- |
| `Hero`, `StarField`, `Star` | The top of a page about one place or person. A hero is a direct child of the page and spans the window |
| `SystemArt`, `Planet` | A system or a planet as artwork. From `../ui/system-art`, because the looks of planets are not in what every page loads first |
| `Banner` | The top of a page about a person: an insignia, a name and a few facts |
| `Panel`, `Grid`, `Facts` | One subject on its own surface. `look="solid"` is for pages with many numbers, and `look="blue"` for shields |
| `Stat`, `StatStrip`, `Ring`, `Meter`, `Scale`, `FillBox` | Single numbers, shares, values on both sides of zero, and counts |
| `Tabs`, `useTab` | The parts of a page. The open one is in the address, as `?tab=`. With `alone`, each part opens at its top and drops the rest of the address |
| `Choices`, `useChoice` | What a part of the page shows, such as a time span. Also in the address |
| `Segments` | One of a few values in a form, all in view |
| `Tile`, `Button`, `ButtonLink`, `Chip`, `ChipLink`, `Has`, `Field` | Links, actions, filters, services and form fields |
| `Menu`, `MenuItem`, `MenuLink`, `MenuFold` | A button that opens a panel of choices, each with a note about what it does, or of a few settings. A long one can have links, and folds for choices that few need |
| `Table` | Rows that sort. On a phone each row becomes a card. `card` draws every row as a card at any width, and `remember` keeps the sort while people are on another page |
| `Choice` | One of several large choices, each with a few words about it |
| `Verdict` | The one sentence at the top of a page of reports: is it fine, and what is not |
| `LineChart`, `Chart`, `Legend` | Values over time with a legend and a tag at the end of each line, or any other chart in the same look. `named` puts names in the tags, `from` sets the start of the axis, and dots follow `until`, the last report, or fill a series' `assumed`, a time without any. A table can be the legend with `hidden`, `emphasis` and `seriesStyle` |
| `StationIcon`, `StationArt` | A station by its type, small or at the top of a page. `built` draws a part of a construction site |
| `ShipArt` | A wireframe of a ship in its own proportions. An unknown type gets a plain hull. See [Ship drawings](#ship-drawings) |
| `Slot`, `Slots` | Modules on a ship, and empty places with what fits there |
| `Medal`, `Rank`, `MaterialGrade`, `MaterialKind`, `Icon` | Awards, insignia and icons |
| `Empty`, `Loading`, `Notice`, `ErrorNotice` | What to show without data |
| `Ago`, `CopyButton`, `SystemName` | "5 days ago" with the exact time on hover, and names that people paste into the game |

A page that keeps a bar of its own in view sets `--sticky` on `:root` to the height of the bar, for example with
`:root:has(.bar) { --sticky: 3rem; }`, so that what gets the focus stays clear of it. A row that scrolls sideways uses
`useScrollingRow`.

A missing value is unknown. Pass `null` or `undefined` and the part says so; do not pass zero.

Colors, type and spacing are in `src/next/styles/tokens.css`, and component styles use only those. Each
component has a CSS module beside it. Bun bundles them all into the one style sheet that the content
security policy allows, so set no `style` attribute in HTML text. React's `style` property is fine.

General icons are from [Lucide](src/next/ui/icons/LICENSE-LUCIDE), and Eddington's own drawings are
in `src/next/ui/icons/game.tsx`.

#### Ship drawings

`ShipArt` draws every ship from a handful of flat faces, always from the same angle. The shapes are in
`src/next/ui/ship-shapes.ts`, and `ship-model.ts` turns one into lines: it leaves out what the hull hides, adds a line
where two parts meet, and draws big ships smaller than they really are next to small ones. Only the pages that show ships load them.

A shape has the ship's size in meters, its parts and its engines. Places are percentages of that size, from the nose,
the middle and the keel, and every part is mirrored:

| Part | Is |
| --- | --- |
| `body` | A hull on the axis, as cuts from the nose to the tail. `glass` is the same for a canopy that stands out |
| `pods` | A hull on each side, such as an engine |
| `plates` | A flat part on each side, such as a wing or a fin |
| `lines`, `pane` | Markings and a flush canopy. They are only seen from above, and lie on the hull |

To add a ship, give it an entry under the symbol that the journal writes. The cuts of one part have the same number of
corners in the same order. The parts together go from 0 to 100 along the length and the height, and to 100 at the
wing tips, so that the proportions are right. Look at pictures of the ship without added parts, keep what makes it
recognizable, and leave out the rest. Shapes are drawn by hand: don't trace pictures, or copy game files, models or other
people's drawings. `bun run preview components` shows all ships together, and until a ship has a shape it gets a plain hull.

### Preview

`bun run preview` opens every page in headless Chrome with made-up data, and needs no server or
database. It writes screenshots at 390, 768 and 1440 pixels to `.preview`, with an `index.html` that
shows them all, and fails if a page logs an error, breaks the content security policy, is wider
than the window, has text outside of its box, hides what has the keyboard focus, or has notes, a legend, a panel and buttons that overlap beside the galaxy map or lie on the panel about a body in the orrery. Name pages to draw only those, such as `bun run preview components search`, and add `--widths=320,900` for other widths.
Pages that open a menu are also drawn on three small phones, and there a finger has to reach the last choice of the menu.
The `components` page shows every part above. `--serve` keeps the pages open on local ports instead.
An `=` in front asks for exactly that name. The data and the list of pages are in `preview/fixtures.ts`, with systems and stations in `preview/places.ts`,
searches in `preview/search.ts`, and the commander, who can also be `empty`, `old`, `failing`, `down` or `long`, which has only names without a place to break them, in `preview/commander.ts`.
A page can have an `act`, a script that runs before the picture is taken, for example to edit a form.
Coverage & imports is drawn in each of its states, such as `maintenance-coverage-failed`, with the answers in `preview/imports-fixtures.ts`.

The orrery and the flat map of a system have pages of their own, such as `orrery-body`. Their systems are
in `test/orrery-showcase.ts` and `test/orrery-fixtures.ts`. A page with a `share` stops there on the way from the
galaxy map, `0`, into the system, `1`: `orrery-on-the-way` is in the middle of the zoom.

To step through that way picture by picture in a browser of your own, define `window.orreryHeld = { time: Date.now() }`
before the scripts of the page run, for example with `Page.addScriptToEvaluateOnNewDocument` of the Chrome debugger.
Time then stands still, and once a system is selected, `orreryHeld.show(0.4)` goes to that part of the way. Nothing
in the dashboard defines it, and no address can.

### A system

Zooming in on a star of the galaxy map goes on into its system, and zooming out goes back.
On the orrery and the flat map, drag one finger or a pen to pan, flick to glide, tap to select and pinch to zoom.
In the orrery, twist to turn or slide two fingers side by side up toward the horizon or down toward overhead.
Lift before switching between tilt and the other gestures. The flat map keeps its orientation.

`src/next/orrery` has all of it:

- `handoff.ts` says what shows at each part of the way, and `use-orrery.tsx` moves the camera of the galaxy map and that
  of the orrery along it. Both use one real distance, so the bar with the scale is right from light-years to light-seconds.
- The bodies are asked for as soon as a system is selected, before the map moves, and never while somebody pans, hovers or
  zooms past. Until they are there, the way goes on with the star alone, or waits while the drawing code loads.
- `orbits.ts` says where a body is, `scene.ts` what is on the screen, and `sizes.ts` how large. "To scale" draws
  every orbit, body and ring at its real size. A body that is smaller than a few pixels is a point of a fixed size until its
  real disc is larger. "Larger bodies" keeps the distances and draws bodies larger as long as there is room, until their real
  size takes over close up. On the way in they start as points and grow until the whole system is in view. "Compressed"
  (`layout.ts`) moves everything closer together. The browser remembers the choice.
- Two stars that circle each other are a pair (`pair` in `system.ts`), and so are a pair and a third star, or two pairs. The
  first view shows the pair of the main star with both orbits, as much of what orbits both as leaves the two apart, and a
  mark with a name on their barycenter. A pair can be selected everywhere, like a body: in the address it is the number of
  its barycenter. Its facts have a button that picks the speed at which one can see the two move. Two stars that would then
  turn more than once in a second are one point on their barycenter (`setPace` in `scene.ts`), and planets that are too fast
  leave only their orbit. As long as the time is another one than now, each panel has a way back, and phones keep the time bar.
- `looks.ts` decides what a planet and its rings look like, in the orrery and in every small picture. The colors are made up,
  but follow from what is reported: the class, the temperature, the helium and the rotation of a giant, and the class, the
  size and the mass of a ring. `giants.ts` has the palettes and bands, and by hand the four giants of Sol, by their numbers
  in that system. `profiles.ts` turns both into strips of colors once per body, which the shaders and the pictures share. A
  ring that weighs little for its size is a faint veil. `ringSolidity` is how much an ordinary one hides of what is behind it.
  `pictureOf` is worked out once per record of a body and address, and every page asks it, so a planet looks the same
  everywhere. Search doesn't know the rotation and the helium of a giant, so there its bands can differ slightly. It does know what
  the air of the other worlds depends on. A scan that only the commander has comes without a pressure, so its air is a typical one.
- `airs.ts` has the air of worlds of rock and ice, from its gas, its pressure and the temperature: a colored edge for a thin
  one, a haze for a thicker one and clouds without a gap for the thickest. The ground stays in sight wherever ships can land.
- `fires.ts` has the volcanoes: lava, geysers and fresh ice. How much lava there is (`lavaOf`) follows from the reported level
  and the temperature, so cold worlds have a few cracks and hot ones whole fields. Ground that is hot enough glows.
- `worlds.ts` has worlds with seas: their ice, deserts and clouds follow from the temperature and the pressure, and their
  coasts are made up. `earth.ts` has those of Earth, simplified from [Natural Earth](https://www.naturalearthdata.com/), which
  is in the public domain.
- `lights.ts` has the lights on night sides: a dot for each recorded port on the ground of a world where ships can land, and
  the lights of cities on worlds like Earth, by the population of their system. At most eight ports show, the largest ones
  first. Orbital stations, carriers and building sites have no light. A million people show as a few towns, and below some
  hundred thousand there is hardly anything to see. Neither place nor population is recorded for a
  world, so nothing on the page may say how many people live on one.
- `engine.ts`, `renderer.ts` and `shaders.ts` draw it with WebGL 2. They are a [part of their own](#scripts-and-caching), and
  so is what surrounds the drawing (`orrery-layer.tsx`). Both load when a system is selected.
  Three programs draw bodies (`drawnBy` in `shaders.ts`): one for stars and giants, one for rock and ice, and one for worlds
  with a sea. `prepare` in `engine.ts` completes one after the other before anything shows, so that they don't hold up the page
  all at once. A new program needs a body in `sample` there.
- `sharpness.ts` draws fewer pixels while something moves and the graphics card can't keep up, and `engine.ts` draws the
  view in full as soon as it rests. A clock that runs faster than real time moves everything, so on a slow device the view
  stays softer until somebody pauses it. What a screen can show sets the limits, but one with fewer than about 28 pictures a
  second is taken for a busy page and changes nothing. A page that holds itself up for more than 50 ms at every picture gets
  no help, since nobody can time the card then. Names are on a canvas of their own, and what a press hits doesn't depend on
  the number of pixels.
- `hosts.ts` works out the planet of a station in space ([where ports are](../../docs/design/STATION-HOSTS.md)). On the map
  such a mark has a dashed ring.
- `system-map.tsx` is the flat map. It is not to scale, and also stands in when there are no orbits or no WebGL 2. A blue arc
  on it only ever means that ships can land.
- `embedded.tsx` puts both into the "System view" tab of a system's page. There the wheel scrolls the page until somebody
  presses the view, and on a phone so does a finger that goes up or down. The view takes the place of everything above the
  tabs (`instead` of the `Hero`) and exactly as much room, so the tabs stay where they are when somebody changes between
  them. The time and the list of bodies are below the tabs.

The address has the view and the body: `view=orrery` or `view=map`, and `body=` with its number in the system.

### Coverage & imports

`/backend/coverage` answers three questions, from top to bottom: is everything covered, what can
be imported to change that, and where the coverage comes from.

**The last 30 days.** One headline says that all of them are covered, or which are missing. If only
older days are missing, it says that too, with a warning. Each day has a box, and one sentence says
how the time before them is. All of them, and the chart
below, come from `coverageAt` in `src/next/coverage-days.ts`, so they cannot disagree.

- A complete full dump covers everything before its end, from the beginning. Only a gap that
  comes after it is missing.
- A day runs from 22:00 to 22:00 UTC, as in the dumps, and has the date on which it ends.
- The day that ended last is not missing until the next one has ended too, because its dump
  comes out some hours later. A line below the boxes says what is expected next.
- A gap that was recorded as accepted is still shown as missing, whatever the state of the baseline.
- A full dump counts only up to its measured end. Without that, it covers nothing here.
- A day that is only partly missing is always called that, as in "part of Mar 13 and 14".
- Without a report from the worker, the days are from the latest snapshot, and the page says so.

Choose a day to read which imports cover it. The arrow keys move between the days.

**Import the latest dumps.** The 30-day, 7-day and 1-day dump can be chosen in any combination and
requested with one button. Each says its dates, its size, whether this very dump was imported, and
which days it would fill or add. Its dates may be covered already. A dump that was
imported is unavailable, and so is one that the worker or the database login does not support yet,
and the page says which. If the newest dump is imported but ends early, the page says
up to when it has reports, and that the rest of the day is not covered yet.

If no import can be requested, the page says why. A worker of an earlier version takes requests only
between its checks, so while it imports something it is called busy, not stopped.

A dump that starts after the end of coverage would leave days missing, and the worker refuses it.
Its choice then says which longer dump it needs first, and it can be chosen together with that one.
The page sends the longest first, and sends no shorter one that depends on a refused one. If no
dump reaches the end of coverage, [Status](#maintenance-status) has the steps.

**Latest requests** shows what runs, what waits, and how the last requests ended. A failure says
what happened, whether anything was imported, and offers the next safe step. While the server does
not answer, or its last answer is more than 30 seconds old, the page keeps what it knew, says how
old that is, and sends no request.

### Manual Spansh requests

Coverage & imports offers the latest 30-day, 7-day and 1-day dump. Several
can be requested at once. The worker runs them one after another, in the order of the
requests, and between its scheduled checks. A request keeps its place while the worker is
busy, and when it restarts.

A request imports the latest dump of its length, even if all of its dates are covered.
Newer data stays: each stored fact is only replaced by a newer report of it. Only a dump
that was imported before, which has the same ETag, is skipped. A full dump cannot be
requested. A dump that starts after the end of coverage is refused, because it would leave
a gap. The automatic schedule does not change.

#### Ask for a dump

Send `{"spansh":"month","apply":true}`, or `week` or `day`, to the authenticated
`POST /v1/dashboard/maintenance` of the Rust API.

| Answer | Meaning |
| --- | --- |
| 202 `{"status":"queued","tier":"month"}` | The request is queued. The imports feed can repeat an earlier sample for up to 20 seconds. |
| 409 `{"error":"request_pending"}` | A request for this length is queued or running already. |
| 409 `{"error":"request_unavailable"}` | The worker is stopped or has no baseline, the login may not ask, or an earlier worker or schema does not know this request. |
| 503 | Unknown. Read the feed before another try. |

#### `spansh_dumps` in the imports feed

`GET /v1/dashboard/galaxy/imports` has `spansh_dumps`, an array with one entry for each
length, in the order `month`, `week`, `day`. It is absent if this dashboard cannot ask for
dumps. `spansh_worker_ready` beside it is true while a worker holds a current lease and has a baseline.
Times are RFC 3339. The types are in [`feeds.ts`](src/next/feeds.ts).

| Field | Meaning |
| --- | --- |
| `tier` | `month` (30 days), `week` or `day` |
| `state` | See the next table. |
| `can_request` | A request would be accepted now. |
| `requested_at`, `started_at`, `finished_at` | Times of the last request, or null. |
| `reason` | With `failed`: a code from the table below, or null. |
| `latest` | The newest dump that the worker found, whoever asked for it. Null before its first check. |
| `progress` | What the worker does with this length now, for a request or on its schedule. Otherwise null. |

| `state` | Meaning |
| --- | --- |
| `ready` | Never requested. |
| `queued` | Waits for its turn. |
| `running` | The worker checks, downloads or imports it. |
| `completed` | Imported. |
| `unchanged` | The latest dump had been imported before. `latest.imported_at` has the time. |
| `failed` | Nothing more happens until another request. `reason` tells why. |
| `interrupted` | The worker stopped during this import three times. Another request continues it. |
| `expired` | Only with a worker or a schema from before migration 0094: not taken within 15 minutes. It never runs, also not after an upgrade. |

| `reason` | Meaning |
| --- | --- |
| `no_baseline` | Nothing is imported yet that this dump could extend. |
| `month_pending` | A pinned monthly import has to finish first. |
| `gap` | The dump starts after the end of coverage. |
| `check_failed` | The dump site did not answer as expected. |
| `download_failed` | The download or its verification did not finish. |
| `no_space` | The disk reserve or the storage budget has no room. |
| `import_failed` | The import stopped with an error. |

Treat a code that is not listed as a failure with an unknown cause. The feed never has the
text of an error. The worker's log has it, and so does `manual_request` in
`maintenance.json` until the next scheduled check.

`latest` has:

| Field | Meaning |
| --- | --- |
| `artifact` | Its id, as in `imports[].source` and in the generations of the chain |
| `published_at`, `bytes` | As the dump site reports them |
| `window_start`, `window_end` | The dates that it should cover. The import measures the real ones. |
| `checked_at` | When the worker last found it to be the latest |
| `imported` | This very dump is imported. Its dates can be covered without it. |
| `imported_at` | Null if it is not imported, or if the time is not known |

`progress` has a `phase`: `checking`, `downloading`, `held` (an operator
[holds imports](../../docs/GALAXY-SYNC.md#hold-an-import)) or `importing`.

While it is `downloading`, `bytes_received` is how much is on disk, and `bytes_total` is the
size of the dump. The worker updates it about every ten seconds. A resumed download does not
begin at zero. `bytes_received` is null before the first update and with an earlier worker.
When it reaches `bytes_total`, the worker verifies the download.

While it is `importing`, `ordinal`, `source_position`, `source_total`, `eta_seconds` and `observed_at`
are those of the newest sample, and are null or absent before there is one.
`source_position / source_total` is the part that is done.

```json
{
	"tier": "month", "state": "running", "can_request": false,
	"requested_at": "2026-12-26T09:00:00+00:00", "started_at": "2026-12-26T09:00:04+00:00",
	"finished_at": null, "reason": null,
	"latest": {
		"artifact": "5b2e…", "published_at": "2026-12-26T04:39:29Z", "bytes": 9000000000,
		"window_start": "2026-11-25T22:00:00Z", "window_end": "2026-12-25T22:00:00Z",
		"checked_at": "2026-12-26T09:00:05Z", "imported": false, "imported_at": null
	},
	"progress": {
		"phase": "importing", "ordinal": 120000, "source_position": 400, "source_total": 1000,
		"eta_seconds": 5400, "observed_at": "2026-12-26T09:50:00+00:00"
	}
}
```

#### Who can request

With [accounts](../../docs/ACCOUNTS.md), only administrators can request imports.
Without them, everyone with access to the dashboard can, trusted devices included.

The dashboard's login (`dashboard_maintenance_user`) needs the permission to ask.
`migrate` creates the request slots, and gives the permission with this option:

```sh
eddington galaxy migrate --dashboard-login dashboard_login
```

Run it with the root and the database of the maintenance worker, as the owner of its
tables. Nothing has to stop or restart: the worker looks for requests again within a
minute. A worker that uses another login than the owner needs `SELECT, UPDATE` on
`edda_galaxy.spansh_request`.

The option grants `UPDATE (requested_at)` and `INSERT (tier)` on that table. The second is
for the first request of a 30-day dump. Migration 0094 also grants it to the logins that
have the first.

**Don't use the login of the galaxy search (`galaxy_user`)** unless
`galaxy_allow_privileged_login = true` is set in `[edd-ingest-api]`. The search otherwise
refuses a login that can write anything, so it would stop. The login of the accounts can
be used for the dashboard too.

To stop new requests, revoke `UPDATE (requested_at)` on `edda_galaxy.spansh_request`.
Queued requests stay. The
storage page's `ANALYZE` and `VACUUM` need the owner of the `galaxy` tables, so a
login for requests alone cannot run them.

Use the Rust dashboard (`eddington ui`) with an upstream `eddington api`.
Configure the [dashboard database on the API](../../docs/UI-CLI.md#upgrade-notes)
so the UI can read request status and submit requests through the same API.

**The Bun server does not offer the choices yet.** It passes the `POST` on to the
Rust API, but always answers `/v1/dashboard/galaxy/imports` itself, with or without a
database. That answer has no request states, so the page says that it cannot request
imports. The choices need the Rust API's answer to that path. The Rust API's own
embedded page has no buttons either. The file-only imports view cannot offer them.

#### What the worker does

The holder of the lease looks for a request every five seconds between scheduled
checks. It tries again after a database error. Only a lost lease ends maintenance.
It checks the one URL of that length, skips only a dump that was imported before, and
refuses one that starts after the end of coverage. A request does not bootstrap, re-bootstrap,
start archive recovery or move the next scheduled check. A check that comes due
during an import runs after it.

A manual check adds its report to `maintenance.json` as `manual_request`. Errors of
the last scheduled check, archive recovery and the recovery command of a broken
chain stay there and in the status row. A manual import that extends coverage past
the break removes the break. Other errors stay until the next scheduled check.

### Galaxy map sound

On the galaxy map, choose **Options → Map sound** to enable sound and adjust
volume. Audio starts off. The browser fetches the six original audio samples
only when you enable it. As you zoom into a system, the sound clears as
the planets appear. You can also start listening with **Sound** in the
system header. The last sound continues while you visit other dashboard
pages in the same tab. Use **Mute** in the system header, **Map sound** in
the explorer or the speaker button on other pages to stop it. After you
mute from the dashboard header, the same button lets you resume the last
mix until you leave that page. Hiding the tab suspends playback.
Reloading starts with sound off.

Choosing a system plays a short, soft chime, and so does landing there after a
flight. Each system has its own: its address picks one to three notes and their
order, spacing, brightness and place. If the class of the main star is known by
then, cool stars sound warmer, and white dwarfs and neutron stars glassier.
Choosing the same system again keeps the notes and varies only the touch. The
notes are D, E, A and B, which fit every chord of the drone. They are in
`src/next/explorer/audio/chime.ts`.

Tidal adds a slow pulse and sustained harmony inside a system. As a body
fills the view, its chord blends in. On the flat map, selecting a body
brings in its voice. Stars vary by class. Planet and moon voices draw
on composition, rings, life-bearing classes and biological signals.
Herbig Ae/Be, Wolf–Rayet, carbon, S and MS stars, black holes and other
unassigned stellar classes keep the system harmony. Ammonia worlds share
the Stone voice with rocky bodies.

Administrators can choose **Maintenance → Map sound → Tune on the galaxy map**
or **Options → Tune map sound**. Choose **Listen**, select a scale and fly to
its anchor, then adjust the layers while moving the camera. The drone, pan,
rotation, zoom and automatic navigation cues blend between anchors in log
distance. Tuning is local to the browser. Export a mix to keep a separate
copy, or restore Parallax to return to the defaults. Open **Tidal** to
adjust the pulse, harmony, body chords and focus fade. Enter a system
with tuning enabled to adjust these controls below the map as you listen.

### Map tiles

`/backend/map-tiles` shows the live galaxy map and builds the next one. The dashboard only
leaves a request in the database. The [maintenance service](../../docs/GALAXY-SYNC.md#requested-map-tiles)
does the work, with its own login. It always builds format 3.

- **Live map** has the age, the number of systems, the size and the format, and says what an
  older format lacks. The map before it is kept, and **Go back to it** withdraws the live one.
  Older maps are listed with their size, and **Remove** deletes one of them. Nothing removes
  the last two maps of an older format otherwise.
- **New map** estimates time, disk space and memory from a sample, then builds. It warns if the
  server has less free memory than that. A build can
  be stopped and continued. It is never published by itself, except by an automatic build
  that finds nothing wrong.
- The check before **Publish** compares the numbers with the live map. It warns if the new map
  has over 1% fewer systems or over 5% fewer tiles, if the share of systems left out is over
  one percentage point higher, and if no system or every system counts as unscanned.
- **Automatic builds** are off at first. They publish themselves only if the live map has the
  same format and the check finds nothing. Otherwise the new map waits, and **Status** says
  so. After a change to **Never**, a build that is running goes on and then waits too. A build
  that someone began on the command line is never published automatically.

Publishing, discarding, removing and going back ask for a confirmation. All of it needs the
permission to change `Resource::Maintenance`.

#### Ask for map tiles

Send one of these to the authenticated `POST /v1/dashboard/maintenance` of the Rust API:

| Body | Effect |
| --- | --- |
| `{"tiles":"measure","unscanned_check":"bodies","apply":true}` | Estimate a build. `totals` is the quick check. |
| `{"tiles":"build","unscanned_check":"bodies","apply":true}` | Build, or continue the unfinished build with its own check |
| `{"tiles":"stop","apply":true}` | Stop at the next checkpoint. Also withdraws a request that waits. |
| `{"tiles":"discard","generation":"13","apply":true}` | Delete the unfinished build |
| `{"tiles":"publish","generation":"13","apply":true}` | Verify the finished build once more and publish it |
| `{"tiles":"roll_back","generation":"12","apply":true}` | Withdraw this live map, so that the one before it is live |
| `{"tiles":"remove","generation":"9","apply":true}` | Delete an old map that `removable` in the state of the service names |
| `{"tiles":"schedule","every_days":14,"apply":true}` | Build when the map is 7, 14 or 28 days old, or never with 0 |

`generation` is what the administrator saw. If it has changed, nothing is done. The answers
are 202 `queued`, 409 `request_pending` while another request waits, 409
`request_unavailable` if no service takes it, and 503 if nobody knows. After 202, read the
feed: `is_waiting` ends when the service has dealt with the request, and `refusal` says why
it was not carried out.

`GET /v1/dashboard/galaxy/tiles` has `job` (the request, the setting, the estimate and the
state of the service) and `maps` (every published map, the newest first, with `state` `live`,
`kept`, `old` or `withdrawn`). The types and the words for each code are in
[`tiles.ts`](src/next/backend/tiles.ts). Codes say nothing about the server. The log of the
service has the errors.

### Add a Maintenance section

1. Add a component file under `src/next/backend/`. It takes no props and
   fetches its own feeds, for example
   `useFeed("write-timing", useContext(sessionContext))`. Leave out the `h1`:
   the layout renders the label and description.
2. Add an entry with `id`, `label`, `description` and `component` to
   `src/next/backend/sections.tsx`. Its position sets the navigation order. The
   `id` is the path, in lowercase words joined by hyphens.
3. Add the section to the table above, and its id and feed paths to
   `test/backend.test.tsx`, which checks that it requests nothing else.

The navigation and route come from the registry. The server and service worker
need no change, because they serve the shell for any well-formed section path.

## Upgrade notes

The Bun server must be restarted to serve the new routes and bundle,
including `/backend`, `/explorer`, the explorer feeds and `/search`. Restart the Rust API
as well before using `/search`: it serves the two
[dashboard search routes](../../docs/GALAXY-QUERY.md#dashboard-routes). Search
needs no migration. The system and station pages need the restarted API too: an older one has
no construction reports for them and no start of the influence history. The dashboard database login
needs `SELECT` on `edda_galaxy.explorer_generation` and
`edda_galaxy.explorer_tile`, which `migrate` grants to
nobody. The EDDN health and outcomes cards and the
coverage timeline also need `SELECT` on
`edda_galaxy.eddn_worker_status`. Without it the timeline still opens, and shows live EDDN as unknown.

For `/backend/query-performance` the dashboard login needs `SELECT` on the report's
tables. Run this in the galaxy database, with the login's
name:

```sql
GRANT USAGE ON SCHEMA edda_galaxy TO dashboard_login;
GRANT SELECT ON edda_galaxy.query_statement, edda_galaxy.query_component,
	edda_galaxy.query_window, edda_galaxy.query_window_summary,
	edda_galaxy.query_finding, edda_galaxy.query_collector_status TO dashboard_login;
```

The login needs no access to `pg_stat_statements`. Until both are done the section
says which one is missing.

After the restart, open a React route online to register or update the service
worker under the root scope. An updated worker takes over once every open
dashboard tab and app window has closed; until then `/backend` paths may not
open offline. The worker caches the page with its scripts, answers offline page
loads with the cached shell, and leaves private API requests on the network.

The React manifest keeps its app identity, `/events`, and starts at
`/backend/events`. An installed app that still starts at `/events` is
redirected, online and offline. The legacy worker retains its own scope and cache, so a previously
installed app can still open a cached legacy shell while offline.

### Maintenance status

`/backend/status` lists what needs attention first, the most pressing at the top.
**Urgent** is a feed that is not capturing or a broken Spansh chain. **Warning**
covers a feed that falls behind, further warnings on a healthy feed, rejected
messages that are still kept, coverage gaps nobody accepted, a failed check,
failed archive recovery, a schedule that is stopped or was more than 10
minutes overdue when the server read its status, and an [automatic map build](#map-tiles)
that failed or waits for a check. **Unknown** names what cannot be
checked, so a missing or old report never reads as a clean one. A report is old
30 seconds after this browser last received it, whatever the server's clock says.
A page that was hidden shows **Checking…** for up to 10 seconds first.

Every live EDDN worker is checked for warnings, kept rejections and outcomes that
cannot be read. Alerts about outcomes, or about a worker other than the one the
health card shows, name the worker. Rejected messages link to
[Live capture](#eddn-message-outcomes). A broken chain shows the estimated
gap and links to the coverage timeline, and a chain without any
imported data is shown as having no starting point. While the worker is in the
middle of a cycle, the last error is from before its current step. A broken chain
is then a warning without recovery steps, because the cycle may still change it.
The status has no time of its own, so the page also says that it cannot confirm
that a busy worker is still running. The same holds for a worker that was stopped
in the middle of a cycle: its earlier error stays, without recovery steps, until a
later cycle ends. A stopped schedule and gaps nobody accepted are listed beside a
broken chain.

Otherwise a broken chain comes with a recovery command to copy. The page never
runs it. It is one of two fixed templates, for a first import or a
re-bootstrap, and never text from the report. Set `SYNC_ROOT` to the worker's
root, and add the worker's database and resource options. The report does not name
the worker's host.

### EDDN health

`/backend/ingest` opens with one verdict on EDDN capture, the reason for it, and
the numbers behind it. It reads the status that the projection worker publishes
to the database at each checkpoint and at least every 15 seconds. Without a
dashboard database the verdict is Unknown, even when the API reads a local spool
for the event list, because the card needs the published status. The exception is
a failure of capture hosted by the API.

Every worker with a current report is judged, and the card shows the one with the
worst verdict: Not capturing, then Falling behind, Unknown and Healthy. When more
than one is live, the card names the worker it shows. **Details** lists the
others with their verdicts and warnings, and workers without a current report. If no worker is
live, the most recently updated one is shown.

| Verdict | Means | Check |
| --- | --- | --- |
| Healthy | Messages are being saved, and the worker is keeping up or catching up | Nothing |
| Falling behind | Messages are being lost, or processing is well behind live traffic | The worker's log and database load for a growing backlog, the host's load for lost messages, disk space and the queue quota for the spool |
| Not capturing | New messages are not being saved | The listener process and its network, and whether the game servers are down for maintenance |
| Unknown | There is no current evidence either way | What the reason names: the worker, the listener, the dashboard database or its grants |

The first rule that matches decides the verdict. The thresholds are constants in
`src/next/eddn-health.ts`.

| Evidence | Threshold | Verdict |
| --- | --- | --- |
| Capture hosted by the Rust API | Failed, in a response at most 30 seconds old, while no live worker shows messages being saved | Not capturing |
| Worker status | Feed not configured, migration missing, no worker, or no listener report | Unknown |
| This page's last status response | More than 30 seconds ago | Unknown |
| Worker's last report | More than 90 seconds ago | Unknown |
| Spool usage | At least 100% of its quota | Not capturing |
| Last saved message | More than 120 seconds ago, or none in the 120 seconds since the listener was first seen connected | Not capturing |
| Messages lost on receive | Any increase in the last 2 minutes | Falling behind |
| Backlog of 60 seconds or more | Growing, steady, or more than 30 minutes from clearing | Falling behind |
| Spool usage | At least 90% of its quota | Falling behind |
| Backlog of 60 seconds or more | Less than 20 seconds of reports to compare | Unknown, until the direction is known |
| Listener's clock | More than 30 seconds ahead, until the message count settles whether messages are saved | Unknown |
| Anything else | Includes a backlog that clears within 30 minutes | Healthy |

The backlog is judged by age, not by count: the messages waiting divided by the
arrival rate. The rate comes from the reports this browser has seen over the last
2 minutes. Until there are 20 seconds of them, or when the rate is below 5
messages per second, the normal live rate of 25 per second is used. A backlog
that changes by less than 2% of the arrival rate is steady. The trend survives a
change of section and starts over when the worker restarts, the listener's drop
counter falls or a sequence moves backward. A listener that only reconnects does
not reset it.

The age of the last saved message comes from the listener's clock and is compared
with the database's, so the count of saved messages is checked too. A count that
rose in the last 2 minutes proves that messages are being saved, and one that has
not moved for more than 2 minutes shows that they are not, whatever the clock
says. The card then shows an estimated age.

When the worker's report or this page's last response is too old, the figures are
headed **As of the last report** and no longer claim a current backlog or age. A
page that was hidden shows **Checking…** for up to 10 seconds while it fetches
the current status.

From 70% spool usage the card adds a warning without changing the verdict;
40–50% is normal. Usage is the saved bytes over the quota. The spool's file size
stays at its peak and is shown only under **Details**. Spool usage appears only
when the worker reports it. The spool refuses messages that would exceed its
quota, so it can stop capture before it reaches 100%. When nothing is being saved
and usage is at least 90%, the card names the spool as the likely cause.

**Lost on receive** counts only messages dropped because the listener's receive
buffer was full, since the listener started. Messages missed while disconnected
or refused by a full spool are not in it. An old count that no longer increases
does not change the verdict.

When the Rust API hosts capture, **Capture on this server** shows its
connection, restarts, next retry and last error. Those requests back off on
errors and stop if the API returns 404.

The note under **Live messages near you** describes only that list. The list can skip
messages that are no longer kept for viewing or cannot be read by the API. The
worker had already acknowledged each of them, so they do not mean data was lost.

`GET /v1/dashboard/galaxy/eddn-status` is the feed behind the card and the
live messages in the [coverage timeline](#live-eddn-capture). It reports
`not_configured`, `migration_required`, `no_worker_status`, `unavailable`, or
`available` with up to 8 `workers`, most recently updated first. Each worker is
its `edda_galaxy.eddn_worker_status` row, with `ack`, `captured_through` and
`pending` as decimal strings; columns and listener keys added later pass
through. `sample_age_seconds` and `last_durable_age_seconds` are measured with
the database clock. The second is null when the listener reports no valid time
and negative when its clock is ahead.

The read runs in a read-only transaction under a 750 ms statement timeout and a
2 s response deadline. Concurrent requests share one read, and Bun reuses the
result for 2 s with its ages advanced. The dashboard database login needs
`USAGE` on the `edda_galaxy` schema and `SELECT` on
`edda_galaxy.eddn_worker_status`; without them the feed is `unavailable`.

### EDDN message outcomes

Below EDDN health, **What became of the messages** says what the worker did
with them. It opens with whether any message was rejected, what is unhandled and
how many messages are kept for a later [replay](../../docs/GALAXY-SYNC.md). It
describes the worker that the health card shows, reads the same response and
gives no verdict on capture or the spool. Every other live worker that keeps
rejected messages, or whose outcomes cannot be read, has a report of its own
below it, headed with the worker's name.

| Group | Worker's classes | Means |
| --- | --- | --- |
| Handled | `applied`, `duplicate`, `ignored`, `identity_conflict` | Stored or skipped. Conflicting system details prevent a merge, including signal lists whose location contradicts their address |
| Not for live data | `test_message`, `ignored_outside_scope` | Test messages that an earlier listener stored, or outside the worker's area. Capture now discards test messages on receipt, so they are not counted |
| Unsupported | `unsupported_schema`, `unsupported_event` | Of a kind Eddington could not use on arrival, which is normal. They stay here until a replay, also after Eddington supports them |
| Waiting for a known system | `deferred_unlocated_or_ambiguous` | The system was not known or not certain on arrival, or the first outcome was not recorded. They stay here until a replay |
| Rejected | `rejected` | Failed with an error, or with an outcome the worker did not know |

Any other class is a group of its own, under the worker's name for it.

The warning covers only rejected messages that are still kept. It ends once they
are replayed or discarded, although the total still includes discarded ones. If
the list of kinds is full and omits kept messages, the warning says that there may
be more. Workers with `outcomes.rejections` report the exact number still held
independently of that list. **Why messages were rejected** shows up to 12 examples
by descending sequence, with schema, event and the time the ledger recorded the
rejection. This is a sample, not a history of discarded or resolved messages.

The worker recognizes fixed error categories in existing and new held rows. It
checks up to 1,024 held rows per report for additional examples, so older entries
can take many reports to appear in a large ledger. This needs no replay, new login or migration.
Unrecognized errors stay unclassified. To inspect raw errors locally, run this
on the worker's host:

```sh
eddington galaxy --root "$ROOT" replay --errors
```

Totals come from the worker's counters, never from the list of kinds, which holds
at most 64 entries. A full list is marked as possibly incomplete. The totals count
messages since the worker began to record outcomes, each message once. A replay
moves a message to its new outcome, so a total can go down. Fewer messages can be
kept than are unhandled, because an operator can discard kept ones. More can be
kept when a repeated projection could not use a message that was handled before;
such a message keeps its first count. Messages in
the spool without a recorded outcome are stated separately and are in no group.

**Kinds that could not be used** lists schema, event, reason, messages, kept messages and the
last time seen, with rejected kinds first. **Details** has the handled kinds and
the worker's own class names.

The figures need the `outcomes` column of `edda_galaxy.eddn_worker_status`
and a worker that publishes it. No unavailable state shows a zero.

| State | Shown |
| --- | --- |
| `outcomes` is null | Unavailable: the worker predates the totals or could not read them |
| Unknown version, or a value that cannot be read | Unavailable, with that reason |
| No feed or no worker | Unavailable, with a pointer to the health card's reason |
| Worker's report or this page's response too old | The figures, headed **As of the last report** |

### Slow queries

`/backend/query-performance` reads the report that
`edd-galaxy-sync performance report` prints: the last 24 hours, with up to 30
findings and 30 statements. The collector that fills it runs inside
`edd-galaxy-sync maintain`; see [query performance](../../docs/QUERY-PERFORMANCE.md).

The section shows whether the collector is running and what to do if it is not.
Each finding gives its likely cause, the evidence and a next step. Each
statement opens to its full text and an estimated plan. Statement text and plans
hold placeholders, never the values a query ran with. The feed reports
`migration_required` when the tables are missing and `permission_required` when
the login cannot read them.

### Write speed

`/backend/timing` has the only write timing chart. It covers import and EDDN
phases and polls one feed. The latency legend toggles individual series,
whole rows or percentile columns, and remembers the selection in browser
storage. The initial selection shows p99 and Max for the available
`apply`, `commit` and `checkpoint` phases, or the first three phase names
if none are present. It adds the first EDDN phase when none of those come from
EDDN. Colors follow the phase, never its rank or visibility.
The eight most-used phases each own one of eight validated colors, with the
three defaults first. The other known phases (`apply`, `evidence_prune` and the
`record_*` phases) reuse a color and add point markers. Unknown phase names
hash into the eight colors and are also marked. A phase reported by both
sources keeps its color, and `eddn` series draw at reduced opacity. Legend
rows and readout labels always name the `eddn` source, and name `import` when
both sources report the phase, for example `import · commit` and
`eddn · commit`. Their series can be toggled independently. Percentile lines
are steps that hold each window's value back to the previous window end. Use the plot's arrow keys to inspect a time window.

Use **Layout** to switch from the default **Everything in one chart** to one chart
for each family. The browser remembers the layout. Family plots share the time axis
and inspection window, and each uses its own y-range on the selected latency
scale. Hover or use the arrow keys in any plot to inspect that window across
the stack. The same legend controls both layouts. A family collapses to its
title when all of its series are hidden. The latency data table lists each
phase's family.

### Import worker

`/backend/backfill` opens with the last report of scheduled Spansh maintenance and any
[alerts](#maintenance-status) about it, also when that report is missing or old.
Unless the worker is downloading, holding or importing a file, the update shown is
the last one it handled. During archive recovery that is an **EDDN archive**.

Below it are the `active` imports, shown as **Recently active** because the feed
also counts one for 30 minutes after its last sample. Complete, superseded and stopped
imports sit behind **Show finished imports (N)**, where N counts them, and the
browser remembers the toggle. Each card shows its classification and the time
range from its first retained sample to its latest. Imports from a feed without
a classification stay visible. See
[import classification](../../docs/GALAXY-SYNC.md#import-classification).

### Coverage timeline

**Where it comes from** is the chart at the end of Coverage & imports. It reads the live Spansh
chain from the maintenance status in the imports feed. When that is unavailable, it uses the
`spansh_coverage` recorded in the latest coverage snapshot. Live EDDN capture comes from the
`eddn-status` feed, and other EDDN spans from the store snapshot's evidence section. A sentence
above the chart says what it shows. The rows share one UTC time axis:

- **Covered**: what is covered in all. Missing time is red and says **Missing**, and an accepted gap is
  gray.
- **Full import**: everything up to the end of the full dump.
- **30-day**, **7-day** and **1-day imports**: each dump's time, from `window_start` (or its nominal
  window) to its effective cutoff. Complete dumps are solid. Stopped, running and superseded ones
  are pale.
- **Live messages**: what the [capture record](#live-eddn-capture) establishes, and before it the UTC
  days with live observations in the store snapshot, which do not rule out gaps within a day.
- **EDDN archives**: from the first to the last archive observation. Only when a store snapshot reports it.

A bar that fades out on the left goes on before the time shown. The first one that has no beginning
says **From the beginning**.

A solid line labeled **Now** crosses every row. It follows the database's clock, carried forward from
the last response, so a wrong clock in the browser or on the dashboard's host does not move it. When no
worker has reported, it follows the dashboard host's clock. It advances every 30 seconds without a
request, stops while the page is hidden and catches up when the page is shown again.

A dashed line labeled **Next dump** shows the next expected cutoff, the first 22:00 UTC after the
covered end. It is left out while days are missing at the end. When it is close to Now, only Now has a
label.

Point at a bar, or use the arrow keys in the chart, to see its dates and details. The buttons above
the chart switch between everything and the last 90, 30 or 7 days. The legend hides or shows each
source. The browser remembers both. **Show as a table** lists every bar, also those that are too
narrow to see.

If the chain has an `anchor`, which is a complete full dump, everything before
`covered_until` is covered except the chain's `gaps`. `continuous_since` and `baseline_status` do not
change that: a gap after the full dump makes them name only the last part. Without an
`anchor`, coverage begins at `continuous_since`. A gap from before the end of the full dump,
which earlier workers still report, is not drawn.

#### Live EDDN capture

The row shows one worker: the one whose listener has saved a message recently,
else one that still reports, else the last to report. A worker without a listener
report is shown only when there is no other. Ties go by host and spool path. The
row uses the thresholds and evidence of [EDDN health](#eddn-health).

| Worker status | Live messages |
| --- | --- |
| Reported in the last 90 seconds, last message saved in the last 120 seconds | The bar reaches Now |
| Reported in the last 90 seconds, last message saved earlier | The bar ends at the last saved message, and an open capture gap follows |
| Not reported for 90 seconds | The bar ends at the last saved message, and there is **No record** since |
| No response for 30 seconds | The same, with how long ago this page last received a status |
| No usable time for the last saved message | There is **No record** after the last recorded receipt |
| No worker, no listener report, missing migration or no response yet | There is **No record** after the last snapshot day, and its details give the reason |

When the last report is no longer current, a gap that was open in it is drawn up to
that report. When the page is shown again after a pause, it says that it is checking
for up to 10 seconds while it waits for a current status.

`listener.capture` gives the start of the record and its gaps. A worker that does
not report it shows only the time since its listener last connected. Time before
the record that has no snapshot day has **No record** either. The table lists every
such span.

A listener clock can differ from the database's. A last save more than 30 seconds
ahead is not used, and nothing is drawn past Now. When the clock is behind, a
message count that rises while the page is open still shows that capture is
current. Until the page has seen it rise, the row can show a gap. The times of
recorded gaps are the listener's own and are not corrected.

A capture gap is a red mark in the bar. Gaps too narrow to tell apart share one
mark that gives their count, total length and causes. These are gaps in EDDN
capture, not in the Spansh chain, so they do not make a day missing.

## Scripts and caching

`src/bundle.ts` builds the scripts and the style sheet. `edd-ui/build.rs` runs it for the Rust server, with a brotli and a
gzip copy of each file that the server chooses from by `Accept-Encoding`.

The first load has React, the shell and the galaxy map. Everything behind an `import()` is a part that loads when somebody
needs it: Search, Commander, Maintenance with its charts, the pages of systems and stations, and the orrery. Give a new page
in `shell.tsx` a `lazyRouteComponent`. `test/parts.ts` loads all parts before the tests. `page.html` names every
script that the first load needs, so that the browser asks for them all at once, and shows the header until they are there. After 15 seconds it also asks to reload the page. That is text and not a link, which would drop the token from the address of an invitation.

| Path | Kept by the browser |
| --- | --- |
| `/next/<hash>/…` | For a year. The hash covers all files of the build, so each build has paths of its own. |
| Icons, map sounds, web manifest | For a day |
| Pages, such as `/explorer` | Never. Browsers show a kept page without asking when somebody goes back or a tab is restored, and it would name the scripts of an earlier build. |
| `/sw.js`, `/dashboard/session` and API answers | Never. Tiles of the map are the exception, because they don't change within a generation. |

The service worker (`sw.js`) keeps the files of its build for offline use, and answers from there first. It takes what the page
has just downloaded, and gets the other parts once nothing has loaded for five seconds. So a page that stays open during an
update still has all its parts. Without a worker, or before it has them, a page reloads once to get the new build, and the
system view asks for a reload.

## Install and verify

Use **Bun 1.4.5**, pinned in `package.json` and the repository's `mise.toml`;
`mise install` provides it. Run `mise run ui` from any directory in the
repository to check the Bun version, install locked dependencies, typecheck,
and run the fast tests. CI runs the same task. The fast server tests start
loopback fixtures. Startup builds the browser bundle in memory and works offline
after installation.

To run the same commands directly:

```sh
cd apps/edd-ui
test "$(bun --version)" = 1.4.5
bun install --frozen-lockfile
bun run typecheck
bun test
```

From anywhere in the repo, `mise run ui` runs the frozen install, typecheck,
and fast tests from `apps/edd-ui`.

The opt-in parity test builds the Rust API into the checkout's `target`
directory, runs PostgreSQL and both APIs against synthetic data on ephemeral
loopback ports, and cleans up afterward. It compares the coverage, timing,
and import feeds, including database import progress and local checkpoint fallback. Put
`initdb`, `postgres`, and `psql` on `PATH` or set `EDDINGTON_UI_PG_BIN` to their
directory. Run the test as an ordinary user. On macOS,
`EDDINGTON_UI_FIXTURE_BACKGROUND=1` lowers the priority of the build and fixture
processes. The parity check compares `items_per_second` numerically because
Rust can serialize an integral rate as `0.0` and Bun as `0`.

```sh
EDDINGTON_UI_PARITY=1 bun test test/parity.test.ts
```

`test/tile-postgres.test.ts` and `test/eddn-status-postgres.test.ts` run the
explorer and EDDN status feeds against a disposable cluster on a private Unix
socket whenever `initdb` and `postgres` are on `PATH` or in `EDDINGTON_UI_PG_BIN`,
and are skipped otherwise.

CI installs Bun with `mise install`, which checks the download against the
SHA-256 in `mise.lock`, then runs `mise run ui`. The isolated PostgreSQL parity test is local and opt-in.

## Shared configuration

`--config PATH` (or `--config=PATH`) takes precedence over `EDDINGTON_CONFIG`, then
the nearest `eddington.toml` found by walking up from the working directory.
`--no-config` disables environment and discovery and conflicts with `--config`.
This app reads shared tables only. With no UI table, it uses the defaults below.
Other Rust apps recognize the UI table and ignore its contents.

```toml
[edd-ui]
bind = "127.0.0.1:8740"
upstream = "http://127.0.0.1:8733"
# dashboard_dir = "edd-ingest-api/src/dashboard"
# dashboard_sync_dir = "path/to/galaxy-sync"
# reader_token_file = "path/to/reader.token"
# dashboard_trusted_devices = true
# dashboard_database = "example_dashboard_db"
# dashboard_maintenance_user = "example_dashboard_operator"
# dashboard_database_host = "127.0.0.1"
# dashboard_database_port = 5432
```

| Key | Default and behavior |
| --- | --- |
| `bind` | `127.0.0.1:8740`. Use an IPv4 or bracketed IPv6 address and port. |
| `upstream` | `[reader].server`. Use an HTTP(S) origin. Non-loopback HTTP requires `[reader].allow_insecure_http = true`. Without an upstream, proxy routes return 502. |
| `dashboard_dir` | The Rust dashboard source directory in the checkout. |
| `dashboard_sync_dir` | `[edd-ingest-api].dashboard_sync_dir`, then `[edd-ingest-api.eddn].spool_root`. The imports feed scans this directory’s `imports/` checkpoints when the database is unconfigured, needs the migration, or returns no import rows. Override with `--dashboard-sync-dir PATH`. |
| `reader_token_file` | `[reader].token_file`. The Rust API's current reader credential. In trusted mode the server sends it to the API; in token mode it checks requests against it, and without it native reads return 401. |
| `dashboard_trusted_devices` | `true` when `bind` is a loopback address, otherwise `false`. Allows every dashboard action without a token. Enable it for another address only on a trusted network. |
| `dashboard_database` | Database name from the selected database group. |
| `dashboard_maintenance_user` | Existing PostgreSQL login in that group. |
| `dashboard_database_host` | `PGHOSTADDR`, `PGHOST`, a standard local socket directory with a matching socket, or `localhost`. |
| `dashboard_database_port` | `PGPORT` or 5432. |

Relative file and directory values resolve from the TOML file's directory.
CLI flags use hyphens, for example `--reader-token-file`, and take precedence
over TOML values. CLI paths resolve from the working directory. Use
`--dashboard-trusted-devices` or `--dashboard-trusted-devices=false` to
override the trusted mode setting. As in the Rust reader binding, the reader
credential path comes from `--reader-token-file`, then `EDDINGTON_READER_TOKEN_FILE`
(resolved from the working directory), then `reader_token_file`, then
`[reader].token_file`.

When the UI supplies none of the four database keys, the entire database
group comes from `[edd-ingest-api]`. Supplying any key on the UI side selects
the UI group and requires its own database and login. If both groups are
empty, native feeds report `not_configured`. PostgreSQL passwords come from
`PGPASSFILE` or `~/.pgpass` with owner-only permissions, usually mode 0600.
The pool identifies itself as `edd-ui-dashboard`.

## Auth and route ownership

`dashboard_trusted_devices` selects the access mode. It is on by default when the
server listens on a loopback address.

**Trusted mode** allows every dashboard action, including maintenance, to anyone
who can reach the server. It ignores any Authorization header from the browser.
On proxied dashboard routes the server identifies itself to the Rust API with the
token in `reader_token_file`, which it reads for each request, so the API may run
in either mode. Without a readable token the API must be in trusted mode too. If
the API refuses a request, the page stays open and retries.

**Token mode** requires the reader token that the operator enters, which both
clients can remember on the device. Bun verifies it on native feeds and passes it
through on proxied routes, where the Rust API checks it. Use one Authorization
header. Commas are refused on native token auth because Bun can combine repeated
headers into a single comma-separated value. Restart the UI to reload its token
file. For access beyond loopback, put TLS in front of the UI.

**Accounts** replace both modes in the Rust server: people
[sign in with a passkey](../../docs/ACCOUNTS.md). The page asks
`/dashboard/session` for the mode, shows `/account` in the navigation, and
serves enrollment links at `/enroll`. This server refuses to start when accounts
are configured.

In both modes, requests from other sites are refused, so that a page open in the
same browser cannot change anything. Trusted mode checks `Sec-Fetch-Site` and
Origin against Host; changes and WebSockets require a matching Origin. A search is no change. Bun
then rewrites an accepted dashboard Origin to match the upstream Host.

Every dashboard route asks the `Access` policy in `src/access.ts`. Finer
permissions belong in another implementation of it.

Other `/v1/*` routes keep the caller's own Authorization and the Rust API's
audience checks.

Bun serves the legacy shell, assets and session endpoint, the React shell and
bundle, and seven native feeds under `/v1/dashboard/galaxy/`:
`write-timing`, `coverage`, `imports`, `query-performance`,
`eddn-status`, `explorer` and
`explorer/tiles/{generation}/{level}/{x}/{z}`. The snapshot feeds share the
Rust SQL. Native reads preserve the original JSON numeric tokens on the wire. Bun streams other `/v1/*` and
`/health` routes to Rust, including SSE and both dashboard WebSocket streams.
Maintenance and private write routes also stay with Rust.

No feed counts systems or bodies. They read status tables, stored summaries and
tiles.

### Search

`/search` has one tab per search:

- **Commodities** finds markets to buy from or sell to, nearest or best price
  first, through `POST /v1/dashboard/search/galaxy/markets`.
- **Ports** (`mode=stations`) finds stations, ports and settlements, in space, on the surface or both, that offer every chosen service and sell a module
  or ship, by a part of their name or by their material trader, through
  `POST /v1/dashboard/search/galaxy/stations`. A column shows when the services, the
  outfitting or the shipyard were last seen.
- **Colonization** ranks the systems that could be claimed, through
  `POST /v1/dashboard/search/galaxy/colonies`. Four sliders say how much each
  [score](../../docs/GALAXY-SEARCH.md#systems-to-colonize) counts, and each card gives the
  reasons, how completely the system was scanned and what to check in the game.
  `search-colony.ts` describes a result and has its words, and `Actions` in
  `search-colonies.tsx` has the buttons of a card, which also keep a bookmark and open the
  [colony planner](../../docs/COLONY-PLANNER.md) for the system.
  Links from before it had a tab of its own were for Systems. `search-moved.ts` rewrites
  those with `colonizable`. The others, and saved background searches, keep working in
  Systems, which shows their old fields only if they are set.
- **Politics** finds where to help those that a player supports or hinder those they oppose,
  through `POST /v1/dashboard/search/galaxy/opportunities` ([guide](../../docs/POLITICS.md)).
  Both boxes take several names, a field of the kind `names`. `causes` in
  `search-politics.tsx` sorts them into powers, superpowers and minor factions, which are all
  the others. `search-opportunity.ts` describes a result and puts it into sentences.
  `stances/` has [whom a commander supports and opposes](../../docs/STANCES.md). A field with `whose`
  offers those on that list, and `stances/fill.tsx` fills in the form and the presets.
- **Systems** finds the nearest systems by name, main star class, population,
  allegiance, number of bodies and age, through
  `POST /v1/dashboard/search/galaxy/systems`. Unknown values never match a cutoff. A
  blank radius means 100 ly, or no limit with a name.
- **Exploration** finds the nearest bodies with no footfall reported, a high
  estimated scan value, biological signals, of one type of planet or with a mining
  hotspot in a ring, through `POST /v1/dashboard/search/galaxy/bodies`. "No footfall reported" is what a
  public scan of the last 180 days said at the time shown. Bodies with a public
  exobiology scan are left out. Someone may have landed since.

Every search is measured from the commander's last confirmed position unless a
center system is chosen. The result names the center that was used and how old
that position is. The answers and the names that the form suggests come from the
[typed galaxy tables](../../docs/GALAXY-SEARCH.md). A search runs on submit, or
on arrival with a complete link, and never while typing. Editing the form keeps
the earlier results visible with a reminder to search again. Reverting the
edits or submitting the new search clears the reminder. Back and forward show
the earlier answer. Results start in the API's order, and each column header
sorts the rows already loaded. Unknown values sort last.

A search that runs out of time leads with the radius it covered out of the one that was
asked for, rounded down. Its matches and their order count only for that area. If no part
was finished, the page says that coverage was not established. Below that are changes to
try: a smaller radius, and nearest first where the search can rank by something else. They
fill in the form, like a quick pick, and run with "Search again". The page suggests a
larger radius only when the whole area was searched. A full list of the nearest ends a
search early too, but nothing nearer is missing then, so it counts as complete.

"Continue searching" goes on from the radius that was covered, if the server
[can do that](../../docs/GALAXY-SEARCH.md#continue-a-partial-search). The results stay
while it runs, and the longer answer takes their place. "Stop", a new search, another
commander or leaving the page calls it off, and the results stay as they are. If the
search has expired or the data have changed, the page says so and offers to start again.
If it could never go on, the page gives the reason instead of the button. While new
reports are imported that is common. `search-continue.tsx` has all of this.

For administrators there is also "Search in the background", if the server
[has that](../../docs/GALAXY-SEARCH.md#search-in-the-background). The search starts again
from the center and goes on without the page. "Background searches" below the results
lists those of this account, with the radius that is done, what stopped them, and how old
their data are. They can be stopped, resumed if the server still can, run again and
deleted. The page asks for the list every two seconds while one of them waits or runs.
`search-deep.tsx` has all of this.

The URL holds the whole search, with defaults left out, for example
`/search?mode=commodities&commodity=Gold&side=sell&radius_ly=50`. `system` is
the center's address. A link with an unusable value shows the problem and waits
for a corrected search.

Somebody who isn't signed in gets another page there if the API has a
[search for visitors](../../docs/PUBLIC-SEARCH.md#the-page-for-visitors), and the sign-in page
if not. `public-search.tsx` has that page. It uses the same form, with coordinates in place
of the center system. `at` in the URL holds them. For the API's limits per
visitor, this server adds the address that a request comes from to `X-Forwarded-For`, only below
`/v1/public/`.

The form shows the few fields that most searches need. The rest are under "More filters",
and those that are set stay in view as chips that remove them. If a search that worked
before fails, the earlier results stay with their age and the reason.

Each search is a declaration in `src/next/search-modes.tsx`: its fields, request
builder, quick picks and results. `search-form.tsx` has the form, `search-columns.tsx` the
rows and columns, `search-results.tsx` the list and messages, and `search-presets.ts` the
quick picks. The services, genera, atmospheres and types of planets there must be names
in `edd-galaxy-model/src/vocabulary/lists.rs`; a test compares them.

### Search bar

The bar in the header and above the galaxy map finds names, and opens the search that fits.
`/` or Ctrl+K (⌘K) goes to it. It works without MCP or any other service, and does not
interpret sentences. It is in `src/next/find`, and all but the box loads when it is first used.

| Category | Names from | A match opens |
| --- | --- | --- |
| [Bookmarks](../../docs/BOOKMARKS.md), by title, name and tag | The player's own list | The system on the map, or the page of the place |
| Systems | `GET /v1/galaxy/systems` | The system, on the map or as a page |
| Stations, with settlements and carriers by call sign | `POST /v1/dashboard/search/galaxy/names` | The station |
| Bodies | The same route | The bodies of its system |
| Bodies, by type of planet or genus of life | Lists in the page | Search, Exploration |
| Commodities | `terms` of the galaxy search | Search, to buy or to sell |
| Materials | The list of materials in the page | Search, for farming or for a trader. The inventory too, if the commander's journal may be read |
| Modules, with a size such as `6A`, and ships | `terms` of the galaxy search | Search, Ports |
| Engineers | The commander's own journal | Commander, Engineers |
| Port services | Lists in the page | Search, Ports |

A shortcut to a form says nothing about stock or distance. The search it opens does.

**Matching.** Systems, stations and bodies match from the start of their name, and as written.
Everything else also matches from the start of a later word or anywhere in the name, without regard to case,
accents or punctuation. If no name matches as written, one wrong, missing, extra or swapped letter is allowed in a
word of 4 letters, and two from 8 letters. Digits have to be right. The best match comes
first, then the order of the alphabet, so a text always gives the same list.

**Limits.** A lookup of places waits until nobody has typed for 220 ms, and the next one
cancels it. Each takes at most a second in the database and reads indexes only, never the
map. Names of stations and bodies need 2 characters. "Everything" shows up to 5 matches per
category, and one category up to 20. The lists of names are read one after the other, once
per session. No spatial search runs before a search page opens.

**Filters.** The button next to the box has the category and its most used filters, by the
same names, limits and checks as on the Search page. What is set stays in view, and each
can be removed. "Open full search", or Enter in an empty box, opens the Search page with
the text, the filters and the center, and runs the search. Filters that a category or a
shortcut has no place for are listed before anything opens. They do not narrow the
direct matches by name.

**Who sees what.** Each source checks the request itself. The inventory and the engineers are
read only for a text that asks for them, and cached by session and commander. If the API
refuses them, the bar leaves them out. A public source that fails is named with a button to ask
again, and so are the engineers when they are the category. An API without the `names` route finds no stations and bodies by name, and all else works.

To choose a center, the forms keep a picker of their own that finds systems only.

### Systems and stations

`/system/{address}` and `/station/{id}` are in `src/next/places`. They read
`GET /v1/galaxy/system/{address}`, and `history` and `read-station` of the
[galaxy search](../../docs/GALAXY-SEARCH.md). `?tab=` is the open part of the page, `?days=`
the time span of the influence chart, `?show=` the bodies or offers to bring out, and `?where=` the ports to list, `space` or `ground`.

`whereabouts.ts` decides for every page whether a port is in space or on the ground, and has the words
for both ([where ports are](../../docs/design/STATION-HOSTS.md)). `usePorts` gives the ports of a system with their
bodies, also those that are worked out. Such a port has a `guess`, and whatever shows its body has to say so.

The influence chart draws stored changes as steps, because a value holds until the next one.
Eddington stores changes and not every report, so a steady line can also be a time without any,
and the chart says so. The first change of a faction stores the value before it as well, with
the time of the report that had it. A line begins at that value, and one of a faction that never
changed at the first change stored for the system. It has dots until the next known report, which
can be years later, and again after the last one. It stops when the faction leaves and goes on if
it comes back. The list of factions is the legend.

What a construction site needs comes from the commander's own journal, through
[construction queries](../../docs/CONSTRUCTION-QUERIES.md). The page says when the commander
saw it, and that others may have delivered more since. A report that lists no requirements does
not mean that everything was delivered. A site that the commander has not
visited shows no progress. Only the game's own report makes a site finished.

These private reads share a few places in the API with everything else that reads the journal, two
with a database and four with files, and the API refuses a read at once when all are taken. So `src/next/private-reads.ts` sends two at a
time over all parts of the page, and none from a window that nobody sees. A tab asks only for what
it shows. Queries with `whenBusy` ask a busy server again three
times, with a longer wait each time, before the page says that something failed.

`system-map-slot.ts` holds what the "System view" tab shows: the orrery and the flat map of
[a system](#a-system), from the answer that the page already has.

### Galaxy explorer

`/explorer` fills the window below the dashboard header. It
switches between a top-down 2D map and a 3D orbit view, and keeps the view in
the URL (`m`, `t`, `d`, `yaw`, `pitch`, `age`, `layer`, `system`) so a link
restores it. Mouse drag pans in 2D and orbits in 3D. Shift-drag or right-drag
pans in 3D. The wheel zooms about the pointer. With a finger or pen, tap to
select, drag to pan or flick to glide. Touch to stop. Reduced motion disables
gliding. Pinch to zoom and twist in 3D to turn around the moving midpoint.
Slide two fingers side by side up to tilt toward the horizon or down to look
more directly at the plane. In 2D this pans. Lift before switching between
tilt and other gestures. At the closest view, spread two fingers over the
selected star to enter its system. Pinch back out to return to the galaxy.
Turn on **Map buttons** in
**Options** to show zoom in either view and turn and tilt in 3D.
The same switch is in the orrery options and next to Names on the flat map.
Hold a button to repeat. Zoom out past the system to return to the galaxy.
The browser remembers the choice. On small screens, close the facts panel to make room for the buttons.
In 3D, drag the height grip to move vertically or use Page Up and Page Down. Double-tap the grip to return to the galactic plane.
With the map focused, arrows pan, `+` and `−` zoom, `Q`/`E` turn,
`R`/`V` tilt, `2` and `3` switch projection, `0` resets, `F` toggles full
screen, `H` hides or shows the legend and scale, `Shift+H` the toolbar and the header, `T` opens the nearest targets, `[` and `]` step the age threshold,
and Enter selects at the center ring shown with keyboard focus. Escape closes
the selection. Use `/` to search for a system and fly to it.

The toolbar has the projection, the search and three menus: the color reading,
**Fly to** and **Options**. Escape, a press outside and moving the focus away
close a menu. Choose **Options**, **Help** or press `?` with the map focused to
see the controls and legend.

The legend at the bottom left shows the title, the colors and the marks of the current reading.
Press it to fold it to its title and colors, or **Explain the legend** for the sentences in the help.
The scale, the position, the number of systems and the date of the map are at the bottom right.
**Hide legend** in the toolbar or `H` hides and shows all of this, and the browser remembers both choices.
Notices and the loading message, both at the top left, stay. In windows narrower than 52rem an open panel has the legend's
place, and the button then says **Hide scale**. In windows narrower than 40rem the legend is only in the help, and the
switch and the way there are in **Options**. For the people who maintain the store, **Options** ends with the
generation, tiles and points of the map.

**Options**, **Hide toolbar** or `Shift+H` gives the map the whole window, without the toolbar, the page's header and,
on a phone, the links at the bottom. The key works wherever the focus is, except in text fields, lists of choices and
dialogs, such as the search over the map. A round button stays at the top right, and its menu has the options and what
was in the toolbar, with **Show toolbar** first. The first time, a notice says so. It has a button to close it, and
goes by itself after 15 seconds. `/` or **Quick search** then opens the search bar over the map. A choice, Escape or a
press outside closes it. The browser remembers the choice for the map, and other pages always have their header. A
system keeps its own header. The legend and full screen have their own switches.

A drag that starts on the map selects no text, wherever it goes. What is in a panel can be selected there, and
the names of systems and bodies and the coordinates of a system have a copy button. If the browser refuses, the button says so.

**Fly to**, **Commander** and `C` check the commander's last confirmed location in
`/v1/dashboard/commander/context` and fly there. The notice gives the age
when known and flags missing journal data. If a refresh fails, it says when
the flight used an older position. A refused read hides the position.
The choice is off when there is no location, and says so.

Enable **Options**, **Orbit selection** in 3D to zoom toward the current selection or
the next system you pick. After a 1.2-second approach the camera turns
3° per second around the system. Moving the camera, clearing the selection
or switching the option off stops the orbit. The option starts off.
With reduced motion enabled, the camera goes straight to the system and
stays there. A click can drift up to four CSS pixels without moving the map.
The starting position determines which system you pick.

**Fly to**, **Targets** and `T` open the nearest targets. **Find** has these groups:

- Explore: bodies with no footfall reported, with biological signals, or valuable to map.
- Sell discoveries: ports with Universal Cartographics or Vista Genomics.
- Materials: places to farm a raw material, and raw, manufactured or encoded material traders.
- Services: a large pad with repair and refuel, technology brokers and Interstellar Factors.
- Mining: rings with a hotspot of a mineral.

Each is a search of the [Search page](#search) with its form filled in
(`src/next/explorer/targets.ts`), so both send the same request, and **Open on the Search
page** goes there with the same choices. To add a target, add its fields to that list.

The distances are measured from the commander's last confirmed position, the selected
system or the view center. The list groups the results by system, with the age of each
report. The map numbers the listed systems, the name of a system flies to it, and each
result has a [bookmark](../../docs/BOOKMARKS.md) button. For a raw material, the farms that
players reported come first, with their sources, and then the nearest bodies whose scans
report it. "No footfall reported" is what one public scan said at that time, not proof that
nobody has landed. A search that ran out of time says how far it got.

The map is a density cloud with individual systems drawn over it as points
where they are far enough apart on screen to tell from one another. The
analytical views show systems per square light year of the view on a fixed
brightness scale. The color menu chooses what the hue shows: one hue, how long
ago systems were last seen, or the share not seen within the "Not seen in"
threshold. In both age readings yellow means recent or none stale, purple means
old or all stale, and gray means no known date. The legend names the current reading.

**Exploration potential**, the last choice in the color menu, shows the stars of which nobody shared a scan.
Brightness shows how many there are, and the color their share of the known stars. Its panel lists the
nearest ones to the commander or to a spot that somebody presses.
[What counts and how to read it](../../docs/EXPLORATION-POTENTIAL.md). It needs tiles of format 3. Older ones
only know the stars without a dated visit, and the panel says so.
**Estimate unlisted systems** in that panel draws cubes with an estimate of the systems that nobody reported. It needs
`boxel-estimates` and `boxel-gaps` in the Rust API, and asks for them only while it is on.
**Plan expedition** orders the known survey targets of the area into a trip, for a start,
a jump range, a fuel rule and an optional return. Its jumps are lower bounds, and areas without
a confirmed system stay apart from it. [How it chooses](../../docs/EXPEDITION-PLANNER.md).
**Start this expedition** hands the plan to the API.

The **Expedition** panel follows a trip, with or without a plan: the next stop, the aim and how to change it, what each leg
brought, the trail, and apart from that what is confirmed as added to the public records. The map has the trail as a solid
line and the plan as a broken one. An active trip shows folded on every map. The flag in the toolbar, **Fly to → Expedition**,
the card on **Commander → Travel** and `?trip=open` open it. [What counts](../../docs/EXPEDITION-PROGRESS.md).

**Grand Tour**, in **Fly to** and in the Expedition panel, plans stops for the time that a player has and hands them to a trip. It
needs `grand-tour` in the Rust API. `?trip=plan` opens it. [How it plans](../../docs/GRAND-TOUR.md).

When a tile generation is available, the explorer draws tiles by level of
detail, up to 128 tiles per frame with four concurrent view requests.
A notice warns when the view is missing detail because a tile failed or the
map has been still for eight seconds with tiles still loading.
The ordinary point budget is 300,000. Realistic 3D on WebGL allows
360,000 at rest. The browser can reuse immutable tiles for a year. Each
in-memory cache keeps up to 640 decoded tiles or 128 MiB of tile buffers,
whichever comes first, plus any tiles the current view still needs.
Clicking a drawn system opens the inspector. Without a
generation, it draws the coverage snapshot's galaxy grid as one flat layer of
cells. Everyone reads that the detailed map is not ready, and administrators also read why.
People who are not administrators may not read that
snapshot, so for them the map comes from `/v1/dashboard/galaxy/density`. Clicking a cell in either source lists up
to 50 of its systems through `GET /v1/galaxy/systems`.

"Not seen in" colors the map by the share of systems older than the chosen
threshold and lists matches for the current view or a drawn box. With tiles, the list is
the nearest stale systems from a best-first tile search of at most 48 tiles
per step. With the snapshot, it lists the most stale cells at the snapshot's
30-day, 90-day, 1-year and 3-year edges. Changing the threshold recolors
loaded data without a request.

#### Realistic 3D and profiling

**Auto** uses WebGL2 for all color modes in 2D and 3D when
floating-point rendering is available. The CPU takes over if WebGL2
fails. Use **Profile → Renderer** to force the CPU for any view.

In **Realistic 3D** the haze runs from cool to warm with increasing density.
The legend adjusts with distance and pitch to keep detail visible through
the disk. On [format 2](../../docs/design/GALAXY-EXPLORER.md#tile-format-2)
tiles the haze follows counts in 24 measured height bands. Positions within
a band are approximate. On format 1 the viewer estimates the distribution
from the mean height and spread. Only format 1 adds fine specks to the
distant WebGL disk, anchored to the root tile as detail loads.
They fade out on approach. Individual 3D stars appear only at measured
system positions. They fade near the tile refinement limit, and more
can appear when new tiles arrive. Stars gradually replace haze over a
spacing of 3 to 14 CSS pixels. As Realistic 3D approaches from 250 to
80 ly, the stars brighten and a soft blue glow appears toward the
galactic plane. This background is illustrative and independent of
the measured density.

During substantial camera moves, Realistic 3D on format 2 draws up to
120,000 points at 650 ly and beyond. The limit rises in steps to 200,000
points on approach. Format 1 uses the 120,000-point limit only beyond
250 ly. During these moves WebGL halves the haze resolution along each axis.
Stars and labels stay at device resolution. The map lets existing tile
reads finish and starts new ones only while fewer than two are in flight.
A busy response (HTTP 503) pauses the view queue for one second.
Transiently failed tiles still needed by the view are eligible for
retry after two seconds, even if the camera stays still.
The last moving view stays fixed as reads complete. After 200 ms at rest,
the map restores normal detail and request concurrency, blending into the
new detail even on a cache hit.

In both Realistic views, newly loaded detail blends in over 160 ms
when the camera is still. Moving the camera cancels the fade. Reduced
motion and drawing buffers larger than 4096 × 2160 pixels in area skip
it. In 3D, scrolling close to the horizon zooms around the pivot to
avoid large sideways jumps.

Within 250 ly of the camera target, the settled Realistic 3D tile view
asks `POST /v1/dashboard/search/galaxy/systems` for up to 100 nearby classified
systems within 250 ly of that target. Only matching leaf addresses receive
class colors. Hover for the reported main star class. Size and glow suggest
relative brightness by class and distance. They are illustrative. Unknowns
keep ordinary markers and Density retains its population colors.

Open **Options**, **Performance** and run **Disk sweep** to tilt from overhead through 60°
and 45° to 12° and back in 14 seconds. **Star sweep** takes 36 seconds to
zoom from 6,000 ly to 12 ly around Sol and another 36 seconds to retrace
the same path. Use it to check star positions across tile changes.
For a custom path choose **Record camera**, move
around, and **Save track**. The most recent recording stays in this tab
across reloads when session storage is available. A recording stops at
60 seconds or 7,200 poses. It records camera motion only. Moving the
camera during playback or hiding the tab stops the run.

**Landings · 4 views** runs three curved moves with 4.1 seconds of motion.
It waits at each waypoint for the view to settle, including the starting
view and the return to it. The middle views look down on the disk and
across it from another location. An unresolved view stops the run after
30 seconds. Expand the settling summary or download **Stops CSV**.
The latest manual landing also appears in Profile.

Each time starts at the first draw of that camera pose. **Detail** is
the first draw at the settled budget, **ready** is the first such draw
with no more requested tiles, and **total** includes the final blend.
The times are cumulative. Updates count changes in drawn tile keys or
quadrants after the detail draw. Peak pending counts wanted tiles,
including queued work. A capped selection can finish. The clock excludes
unrelated traffic, labels and nearby classification queries. As with
draw times, completion means submission to the renderer.

For a comparison, warm the tile cache with one pass. Keep the window size
and color layer fixed and repeat with **Auto** and **CPU**. The last two
runs show the actual renderer, average FPS, 95th percentile and worst
intervals. The graph shows the slowest frames along the path with a
16.7 ms guide. Download **CSV** for individual intervals, camera pitch,
distance, item counts, leaf system counts, tile counts, pending requests
and CPU draw time.
Intervals measure elapsed time between consecutive camera draws after
the initial pose, including application and frame scheduling delays.
CPU draw time includes submission and overlay work. Neither measures GPU
execution time directly. Tile selection and arrivals remain live.

To measure tile impact separately, build the
[pixel diagnostic](test/explorer-impact.browser.ts) with
`bun build test/explorer-impact.browser.ts --minify --outfile /tmp/impact.js`.
Run that bundle as a DevTools snippet on a local Explorer with public
tiles. In the console, `await window.measureTileImpact(0)` measures
the starting view. Use 1 or 2 for the other two positions, or pass a
3D camera object with `mode`, `target`, `distance`, `yaw` and `pitch`. Each call
reads up to 800 distinct tiles and renders at 1280 × 661, DPR 1.

The diagnostic starts from a fully loaded moving view. It adds one tile
at a time and redraws the fixed camera without a fade. The first row
isolates the change of rendering budget. Each later row names the tile
that triggered the change, including any resulting changes elsewhere in
the selection. `mean` averages the largest absolute RGB channel change per
pixel on a 0–255 scale. `lumaDelta` is the signed change in mean image
brightness on that scale (positive means brighter). `percent` counts the share of pixels changing by
at least eight levels. `remaining` measures mean difference to the final
map. Compare `rows` (current order) with `byArea` (experimental projected
area order). Check for identical final pixels and compare the number of
loads as well as the error along the way. GPU readback and serialized
loads make this unsuitable for measuring latency.

For a WebGL motion regression check, run these commands from the UI directory.
Open the printed local file in a WebGL2 browser and look for `PASS`.
The test measures a rendered star against the camera projection on every
frame and compares 72 pairs of views across a synthetic tile pyramid.
It checks that a tall cell has structure at low pitch and returns to
the same pixels after a tilt.
It also checks Density, Last seen and Stale share pixels in both projections,
including a mix of known and unknown ages. Both renderers draw the
[age color fixtures](test/explorer-age-colors.ts): recent, old, mixed and undated
systems in haze and snapshot cells, and the unmixed ones as points. Their
expected colors are written out rather than read from the palette.
The CPU and WebGL tests also use the same two eight-system profiles at 89.9°, 60°, 30°, 15° and ±5°, then reverse
the sweep. They verify the input weight before applying the same 10,000×
exposure to both profiles so a single sparse root cell is visible in 8-bit
pixels. The test compares the midplane and checks the return strip exactly.
Both renderers also sweep across X and Z tile boundaries at four locations,
checking for missing stars on either side and abrupt brightness changes
through small turns under two different point budgets.

```sh
out=$(mktemp -d)
bun build test/explorer-motion.browser.ts --outfile "$out/motion.js"
printf '%s\n' '<!doctype html><body><script src="motion.js"></script>' > "$out/motion.html"
printf 'file://%s/motion.html\n' "$out"
```

For an offline comparison of the two formats, use the same commands with
`test/explorer-height-benchmark.browser.ts` as the entry point. Keep the tab
in front until `PASS`. The test builds both pyramids from the same 100,000
seeded systems and preloads the entire decoded cache. Each renderer warms up
for one Disk sweep and measures 71 frame intervals at 800 × 450, DPR 1.
It samples the 14-second track every 200 ms of track time, advancing one pose
per animation frame with the moving budget. This includes selection, frame
packing and rendering, excluding network, React, labels and CPU canvas copy.

One headless Chrome 159 run gave the following results. Samples count items
in the shared frame after merging. GPU cloud instances include the format 1
three-way split, excluding the separate star and decorative speck passes.

| Format | Peak decoded bytes | Peak samples | Peak GPU cloud instances | CPU median / p95 (ms) | WebGL2 median / p95 (ms) |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 | 7,643,353 | 31,110 | 66,176 | 16.7 / 17.8 | 16.7 / 18.5 |
| 2 | 15,967,401 | 51,484 | 51,484 | 16.7 / 17.2 | 16.7 / 18.2 |

These intervals include browser scheduling. They do not predict performance
on a populated store or establish a speedup. The [budget test](test/explorer-height.test.ts)
uses the fully occupied Rust fixture. A parent and four children occupy
5,427,360 decoded bytes. All four children together would need 393,216
samples, so the viewer keeps the parent's 98,304 samples and all four
quadrants under every Realistic 3D budget.

### Galaxy explorer tiles

`GET /v1/dashboard/galaxy/explorer` reports `not_configured`,
`migration_required`, `not_built`, `available` or `unavailable`. When
available it returns the highest numeric compatible `ready` generation from
`edda_galaxy.explorer_generation` with its decimal string ID, `format`,
`started_at`, `completed_at` (RFC 3339 UTC) and stored manifest. Omit
`formats` for format 1 only. Explorer and the fine density map request
`?formats=1,2,3`. The endpoint accepts any set of these three, each once. Invalid or
repeated parameters return 400 with `invalid_formats`. An older server answers so for a format that it does not
know. A new page then asks for `1,2`, and then for `1`, but one that already has tiles of a newer format keeps them. No matching generation yields `not_built`
and lets the viewer use its snapshot fallback.

Setting the JSON boolean `withdrawn` to true in a ready generation's manifest
excludes it from every discovery query. Its immutable tile URLs still work
for GET and HEAD. The server shares in-flight reads and caches responses
for 5 s separately for each format set. Explorer normally polls every 30 s.
Allow for both delays during rollback. The read runs in a read-only
transaction under a 750 ms statement timeout and a 2 s response deadline.

`GET /v1/dashboard/galaxy/explorer/tiles/{generation}/{level}/{x}/{z}` returns
one stored gzip payload from `edda_galaxy.explorer_tile` unchanged, with
`Content-Encoding: gzip`. Path parts are canonical decimal integers: the
generation from 1 to 2^63−1, the level from 0 to 13, and `x` and `z` from 0
to 2^level−1. Other paths return 400. Each request is one primary-key read in
a read-only transaction under a 750 ms statement timeout. Only tiles of a
`ready` generation are served; a missing tile, a generation that is absent or
still building, or a missing table returns 404. With 16 reads outstanding, further requests
return 503 with `Retry-After: 1`, as do reads that fail or exceed the 2 s
deadline. `HEAD` checks that the row exists without reading the payload. A
tile never changes within its generation, so a 200 response carries
`Cache-Control: private, max-age=31536000, immutable`. Every other response
is `no-store`.

Bun enumerates the checkpoint directory eagerly, while Rust reads a bounded
number of entries. Bun examines at most 256 entries and reads at most 64
checkpoint files. A scan that takes longer than two seconds returns
`unavailable`; subsequent requests return `busy` until the scan settles.

## Switch over and back

1. Leave the running Rust API on its current port, for example 8733.
   Point `[edd-ui].upstream` (or `[reader].server`) to that API. Match trusted
   mode on both servers, or configure their common reader credential.
2. From the repo root, run
   `bun run --cwd apps/edd-ui start --bind 127.0.0.1:8740`. Open
   `http://127.0.0.1:8740/`, then check the feeds and streams before
   directing dashboard users to the new port.
3. To keep the old public dashboard address, during a planned restart move
   the Rust API to a different bind address first. Point Bun's explicit
   `upstream` to the new Rust address and bind Bun to the old dashboard port.
   Update callers that need a direct Rust connection as appropriate.
4. To switch back, send browsers directly to the Rust dashboard and stop Bun.
   If you swapped ports, stop Bun first, then restore the Rust listener and
   any changed caller addresses.

A rejected upstream WebSocket handshake surfaces as
a generic 502 at the bridge. The UI has no separate TLS listener or reader
credential overlap file.

Bun normalizes dot segments before route dispatch. The static allowlist and
filesystem checks apply to the resulting path, so normalization can resolve to
a public asset but cannot read files outside the allowed directories and types.

### Galaxy density maps

`/backend/snapshots` shows the store and import maps side by side. Select the detail or galaxy-wide grid and choose all systems or
populated systems. Scroll or pinch to zoom around a point, drag to pan, and
Shift-drag to fit a box of cells. Focus the map and press **+**, **−**, or an
arrow key to navigate. The focused map reads the center cell. Press **Escape**
to cancel a box selection. Press **0** or select **Reset view** to fit the full grid.
Changing grids also resets the view. Point to a cell to see its X/Z bounds in
light-years and both counts. The caption shows the zoom, total, and peak for
cells visible in the current view.

Choose Log, Square root, or Linear and apply lower and upper clips in systems
per cell. Counts outside the clips use the corresponding end of the color bar.
Leave the upper clip blank to use the grid peak (or one above the lower clip
when the peak is lower). Scale and clip settings are shared by every density map
and saved in the browser. When the store map can resolve more detail than the
snapshot, the browser reads the stored tiles of the [galaxy explorer](#galaxy-explorer)
that cover the view, at most 256 cells per axis and down to 1 ly per cell. Fine
cells halve the snapshot cell one or more times and start on its lattice, so they
nest inside snapshot cells. Snapshot cells
fill the view while the first fine cells load, and the previous ones stay
in place while a panned or zoomed box loads. The caption reports whether finer
cells are loading or unavailable. Tiles and snapshot come from the same build, so
both are as old as the time under the map. Only snapshots of schema 3 have cells
that match the tiles. Import snapshots show their own cells at every zoom.

Schema 2 and 3 snapshots add a smaller comparison map alongside the density map.
Both maps share zoom, pan and a color scale. Use **Last observed** to show any
age or select a threshold: 1 to 60 months in store snapshots (schema 3), and 7, 30
or 90 days, 1 year or 3 years in import snapshots (schema 2). **Older than**
includes the threshold and **Newer than** excludes it. Unknown ages only match
**Any**. The comparison and age distribution count all systems in the viewport;
highlighted distribution bars are the buckets the filter includes. Ages are
measured from the snapshot's age reference, shown above the distribution.
Schema 1 snapshots still display their density map with **Age data unavailable**
and disabled age controls.

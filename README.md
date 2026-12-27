# schoolboard

A glanceable school board: today's classes, what's due, course mail and the dining hall's menu on one page, built for
a phone and an always-on screen.

One Rust binary that runs on very old hardware (a 2009 Core 2 Duo, 3.6 GB of RAM): no runtime to install, no JS
framework, no webfonts.

## Running it

```
cargo build --release  # target/release/schoolboard
schoolboard serve      # the web board
schoolboard today      # today's classes in the terminal
schoolboard sync       # pull Canvas and ingest mail now
schoolboard status     # config and sync state
schoolboard meals      # the dining hall's menu, fetched now
schoolboard selftest   # render the page across the whole term
schoolboard connect --token-file FILE    # add a Canvas token
```

Run it without arguments for every command. It keeps its files in `~/schoolboard`, or in `SCHOOLBOARD_DIR`.

It listens on `127.0.0.1` and the tailnet address only, never `0.0.0.0`: shared networks pass unicast between
clients. A second localhost-only port serves a tunnel with password login.

## Configuration

Two files, neither committed:

- `schedule.json`: the term timetable, term dates, no-class days and timezone. Start from `schedule.example.json`.
- `config.json`: tokens and site settings, over the defaults in `src/config.rs`.

| Key | What | Off when |
|---|---|---|
| `canvas.base_url`, `canvas.token` | the school's Canvas and a personal access token | either is empty |
| `course_sites` | `[{"course": "CS 1000", "url": ...}]`, public course pages for prep material | empty |
| `dining.site_id`, `dining.location_id`, `dining.name`, `dining.url` | a Dine On Campus hall | `location_id` is empty |
| `ics_feeds` | published calendar `.ics` URLs | empty |
| `desk.log_dir`, `desk.live_file`, `desk.since` | a presence radar's log folder, its current state, and the Unix time to count from; see below | `log_dir` is empty |
| `notify.telegram_env` | KEY=value file with `TELEGRAM_BOT_TOKEN` and `TELEGRAM_CHAT_ID` | `notify.enabled` is false |
| `timezone` | the campus timezone | empty = `schedule.json`'s, else UTC |

## Where the data comes from

| Source | Freshness | Notes |
|---|---|---|
| Class timetable | static | `schedule.json` |
| Canvas | 15 min | assignments, quizzes, discussions, announcements |
| Course mail | 30 min | pushed from another host; see below |
| Course sites | 6 h | the public page's prep material for each class |
| Dining hall | 3 h | three days of menus from Dine On Campus |

**Canvas** uses a personal access token: scraping an SSO login with push MFA is fragile in a way a token is not.

**Dining** is the JSON behind a Dine On Campus page, which needs no login. It lists each day's meals but no meal
times, only opening hours, so when the board moves from breakfast to lunch to dinner is `dining.meal_from`: a guess,
never shown as the hall's time.

**Desk time** comes from a presence radar's daily logs, `rec-YYYYMMDD.jsonl` or `.jsonl.gz`. Only the lines where a zone
changes count: `{"t": 1790000000.0, "zone": "desk", "present": true}`. The live file says who is there now
(`{"ts": ..., "zones": {"desk": {"present": true}}}`); when it is stale, a session that is still open ends with it.

**Mail** comes from Microsoft Graph, but the OAuth credentials stay on another host: a Graph refresh token rotates on
every refresh, so two clients sharing one invalidate each other. That host runs `schoolboard-mail-push`, which exports
recent metadata and drops `mail.json` here. Relevance is decided on this side against `schedule.json`.

## Two things it is careful about

**The host clock can be wrong.** Every time on the board is computed in the configured campus timezone, never the
host's.

**An arrival time is not a deadline.** Announcements and mail carry a timestamp, but it is when they showed up, not
when anything is owed. `store::NOT_WORK` keeps them out of "Due soon"; otherwise every announcement would render
as overdue.

## Checks

`./check.sh` runs rustfmt, clippy and the tests, and CI runs it on every pull request. The main test starts the board on
invented data and, through `selftest`, renders it across every day of the term at different hours: a page that changes
with the clock has to be tested against a clock that moves.

## Not in git

`config.json` (tokens), `schedule.json`, `mail.json` (real mail), caches and `*.db` are ignored.

More projects: [milescoviello.com](https://milescoviello.com)

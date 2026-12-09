# AGENTS.md

**Reread this file often and never drop a rule from it.** This repository is public: write everything (code,
comments, docs, commits, issues, PRs) as neutral project text for any reader. No personal names, schools, rooms,
private hosts or IPs, tokens, local setup details, or "you" addressed to a maintainer. Site settings live in
`config.json` and `schedule.json` (never committed), not in defaults in the code.

A glanceable school board. See [README.md](README.md).

## Check before every push

`./check.sh` (unit tests, plus `selftest.py` when a `schedule.json` exists) must pass. CI runs it on every PR.

## Rules

- Standard library only: the board runs on an x86-64-v1 machine with 3.6 GB of RAM. No pip packages, no JS
  framework, no webfonts.
- Never bind `0.0.0.0`. Auth is decided by which socket accepted the connection, never by a forwarded header.
- Every time is computed in the configured campus timezone (`config.timezone_name`), never the host clock's.
- An arrival time is not a deadline: announcements and mail never count as due work.
- A failing source (Canvas, mail, dining, a course site) loses its card, never the page.
- Real mail, tokens and schedules never go into the repo or test fixtures; tests use invented data.
- Every bug that reached the live board gets a regression test; anything that changes with the clock is tested
  across a matrix of times, not at the current one.

## Code

- Every function does what it says or fails with a clear error. No fake success, no silent fallback.
- Short functions and files, clear names, comments only where useful. No dead code. No TODOs: open an issue.

## GitHub workflow

- An issue for every task and bug. One branch per topic, one PR per branch with `Fixes #N`.
- Label every issue and PR (type, area, priority p0-p2) and put it in a milestone.
- Conventional Commits for commits and PR titles. PR body: What, Tested, checklist.
- Merge your own PR once CI passes and the diff review is clean.
- Docs change in the same commit as the code. Few, short markdown files; notes and logs go in the PR or issue.
- Author `milescoviello`. No emojis.

# Jira

Connect in settings to Jira Cloud (site, email and API token) or a self-hosted Jira Server / Data Center (its address,
e.g. `jira.company.com` or `company.com/jira`, and a personal access token), then choose a Jira board. That makes
a new board in Tiny Kanban, named after it and with its columns; your other boards stay as they are. Choosing a Jira
board that already has one opens it.

- **What it shows:** the Jira board's columns and its issues (the active sprint, or for kanban what isn't done or
  changed in the last two weeks), by default only the ones assigned to you. Each is its key and a few words of the
  summary; hover for all of it. The filter searches the whole summary and the key.
- **Moving a card moves the issue.** If Jira doesn't allow the move, the card goes back and says why.
- **Logging time** (off by default): when a card's clock stops, a bar at the bottom shows the time and asks. Change it if
  it isn't right (`1h 30m`, `45m`, `90`), then **Log** or **Don't log**; × asks again when the card has tracked more or
  the app restarts. Nothing is logged without your answer. Clocks run in every column that tracks time while the app is
  open and the computer awake, evenings included, so do check.
- **Syncing:** every two minutes, when you come back to the window, and on ↻. After errors it tries less and less often;
  after a refused login it stops until you reconnect or press ↻, so it can't lock your account. A red dot on the cogwheel
  means syncing has stopped or keeps failing.
- **Hidden columns** (the eye in settings) still sync.
- Disconnected, a linked board is an ordinary board until you reconnect.

## What it can and can't do in Jira

It can move issues and log time, only on issues assigned to you: before each change it asks Jira who the issue belongs
to. It never sends anything that creates, edits or deletes, and archiving or deleting a card never touches the issue.
This is enforced in the Rust part of the app (`src-tauri/src/jira.rs`), whatever the page asks for, and tested there.

The login is in `jira.json` in the app's data folder: readable only by your user account on macOS and Linux, and on
Windows with the token encrypted for your account. It's only sent to the address you connected to; redirects aren't
followed. *Disconnect* removes it from the computer; to end it for good, revoke the token in Jira.

## Developing

- Everything that isn't about Jira is made on `develop`, released from `main`, and comes here by merging `main` into
  `jira-sync`. Never the other way round.
- What makes it a separate app (name, identifier, no self-updates) is in `src-tauri/tauri.{linux,macos,windows}.conf.json`,
  which Tauri lays over `tauri.conf.json`, and `SELF_UPDATES` in `main.rs`.
- After a merge, run `cargo test` in `src-tauri` and `npm run test:jira`.
- To get installers, run the **Build** workflow on `jira-sync`.

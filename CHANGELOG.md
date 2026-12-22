# Changelog

What's new and fixed in each version of Tiny Kanban, newest first. Installers for every version are on the
[Releases](https://github.com/datorkar/tiny-kanban/releases) page.

## Unreleased

## 0.4.0 (2026-12-21)

### New
- Dropdowns have type-to-find, and dropdowns and checkboxes look the same on every system.
- Esc cancels a drag.

### Improved
- Faster: less work for every change, and long archives load in steps.
- Small grey text is easier to read.

### Fixed
- A board file that can't be read for a moment (locked, or no permission) is no longer replaced by an empty board.
- A failed save now tells you, and no longer stops the window from closing.
- A failed update can be tried again.
- Board names that Windows reserves (`con`, `nul`, `com1` and so on) are refused.

### Security
- Dropping a file or link on the window can't replace the app's page.
- Card text is escaped in Linux notifications.
- Stricter content security policy, and `serde_json` updated for three security advisories.

## 0.3.12 (2026-12-04)

### Security
- Updated `cookie` and `url` for security advisories (RUSTSEC-2026-0594 and RUSTSEC-2026-0592).

## 0.3.11 (2026-11-18)

### New
- Archive a whole column with the trash can near its bottom-right corner: click twice to confirm. One undo brings
  every card back.

## 0.3.10 (2026-11-17)

### New
- Rename and delete boards from settings. A deleted board's file is kept, so it can be recovered.

## 0.3.9 (2026-11-13)

### New
- Multiple boards: pick or create one at the top of settings. The last one you used opens at startup.

## 0.3.8 (2026-11-12)

### Improved
- Deadlines accept times without a colon, such as `1700`.

## 0.3.7 (2026-11-10)

### New
- Deadlines, set in the same field as timers: type `25` or `1h30` for a timer, or `15:00`, `fri`, `tomorrow 9` or
  `14/11` for a deadline.
- Cards show the time left or the deadline. Passed deadlines stay red until cleared or the card reaches the last column.

### Fixed
- Rows in the timer popup that should have been hidden were showing.

## 0.3.6 (2026-11-10)

No changes to the app itself: updated build tools, and better protection for the key that signs updates.

## 0.3.5 (2026-11-10)

### New
- For IT departments: updates can be turned off by policy or at install time. See [docs/it.md](docs/it.md).
- Releases come with a list of dependencies (SBOM) and proof of where they were built.

### Improved
- Opening the app twice brings the running window forward instead of starting a second copy.
- Efficiency mode no longer affects programs opened from the app, such as your browser.

### Fixed
- Safer saving. A damaged board file is kept, and the daily backup is opened instead.

## 0.3.4 (2026-11-08)

### New
- Undo with Ctrl/Cmd+Z, up to 50 steps.
- Keyboard controls: arrows select a card, Shift+arrows move it, Enter edits, Delete archives, N adds a card, T opens
  the timer.
- Quick filter with Ctrl/Cmd+F or `/`.
- Web addresses in cards are clickable and open in your browser.
- The timer popup shows a card's tracked time, with a button to reset it.

### Improved
- Locking blocks only the mouse, so the keyboard controls keep working.
- The move-to-mouse shortcut also gives the window keyboard focus.

## 0.3.3 (2026-11-07)

### Improved
- Uses less memory on Windows.

## 0.3.2 (2026-11-07)

### New
- Set a timer on any card: a faint clock shows when you hover over it.

### Improved
- The sound system is only active around a timer's ping, and Windows runs one process fewer.

## 0.3.1 (2026-11-06)

### New
- Card timers: click a card's clock to set one. You get a notification when it's done, and timers survive restarts.

### Fixed
- The clock and × are centred on cards with several lines.
- A stopped clock's hand returns to 12 o'clock.

## 0.3.0 (2026-11-06)

### New
- Accent colours: blue, terracotta, forest green and soft magenta.

### Improved
- Thin scrollbars and more even spacing in settings.
- The lowest opacity is now 30%.

### Fixed
- Card text could run under the clock.

## 0.2.8 (2026-11-06)

### Improved
- Uses less power while the window isn't focused, and far less while it's locked.

## 0.2.7 (2026-11-06)

### New
- Settings menu, with opacity and columns you can rename, add, remove and reorder.
- Time tracking: cards in columns you choose show a running clock. Time while the app is closed or the computer sleeps
  isn't counted.
- Archive: × archives a card instead of deleting it, and settings can restore it.
- Light, dark or system theme.
- Global shortcuts to lock the window and to move it to the mouse.
- Launch at login, and the window opens where you left it.

### Improved
- Right-click shows the normal system menu again.

## 0.2.6 (2026-11-05)

### Improved
- Mini mode text is slightly larger, with fonts that are sharper at small sizes on Windows and Linux.
- Thin scrollbars that don't take width from the cards.

## 0.2.5 (2026-11-05)

### New
- In mini mode, the card under the mouse pops out at full size over the board.

### Improved
- The window can be made much smaller, down to 140×70.

## 0.2.4 (2026-11-05)

### New
- Always on top, with the pin button.
- Clicks pass through the window while it's locked (not on Wayland).

## 0.2.3 (2026-11-05)

### Fixed
- The opacity setting didn't fade the window's background.

## 0.2.2 (2026-11-05)

### New
- Lock button, so the board can't be changed or moved by accident.
- Opacity slider for a see-through window.

## 0.2.1 (2026-11-05)

### New
- Mini mode: the dot in the header switches the board to small text.

## 0.2.0 (2026-11-05)

### New
- Updates itself from GitHub Releases, with signed updates.
- Spell check, and autocomplete from words already on the board.

### Improved
- A slim header instead of the system title bar, and a more compact layout.

## 0.1.0 (2026-11-05)

First version: a small kanban board for Windows, macOS and Linux.

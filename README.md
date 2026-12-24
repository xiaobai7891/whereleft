# whereleft

[中文](README.zh.md)

A small Windows tool that does three things:

- **Recent folders**: lists the folders you last worked in with Claude Code. Press Enter to open one in a terminal.
- **Overview**: every open terminal on one page, as a live picture. Click one to switch to it.
- **Restore**: remembers which programs, terminal folders and File Explorer windows were open before a shutdown. After signing in again, one click brings them back, all or only some of them.

![Recent folders](docs/images/recent-en.png)

![Overview](docs/images/overview-en.png)

![Restore](docs/images/restore-en.png)

A single exe. No installer, no administrator rights, no network access.

## Getting started

Download `whereleft-windows-x64.zip` from Releases, put the `whereleft.exe` in it somewhere it can stay and run it. The first time, it asks whether to start with Windows: it can only remember what was open while it is running in the background.

The program is not code-signed, so SmartScreen may stop it. Choose "More info", then "Run anyway", or build it yourself.

Closing the window leaves whereleft in the notification area. Right-click the icon to pause recording or to quit.

| Key | Recent folders | Restore |
|---|---|---|
| Just type | Search | |
| `Enter` or double-click | Open the current row | Start the current row |
| `Space` | Tick | Tick |
| `Ctrl+Enter` | Open everything ticked | Restore everything ticked |

The star in front of a name makes a folder a favorite: it stays at the top, however long ago you used it. Click the note column to write a note, which the search finds as well.

The buttons above the list tick a whole batch at once: your favorites, what you used in the last hour, 24 hours or 7 days, what you use often (on 5 or more of the last 30 days), or everything on display. Another click takes the ticks away.

Works with Windows Terminal (new window or new tab, any profile), PowerShell 7, Windows PowerShell, cmd and Git Bash. You can also enter a terminal of your own with its arguments, where `{dir}` stands for the folder.

## Overview

- Each picture is one terminal window. Above it are the folders open in it, your notes, and what Claude Code is working on.
- Click a picture to switch to that terminal, drag it to move it.
- Choose a layout at the top right:
  - **1 to 4 columns**.
  - **One large**: the terminal you are working in, with small pictures of the others to the right or below. Click a small one and it trades places with the large one. The border between them can be moved.
  - **Free grid**: start from a template and change it to your liking. Drag borders to resize. Drag a terminal onto the middle of another to swap them, or close to one of its edges to put it there. Every folder keeps its place until you choose a template again, so a terminal you close and open again is back where it was.
- "Arrange on desktop" fills the current monitor with all terminals, side by side.
- With "Embed terminals" turned on at the top right, Windows Terminal windows leave the desktop and the taskbar for the overview, and you can type in them there. With one large terminal, the small ones are only pictures: make one the large one to type in it. They go back to the desktop when you turn it off, when you quit and when whereleft itself crashes. **But if you end whereleft in the Task Manager, the terminals inside are lost.** That is why it is off by default. If a terminal hangs, whereleft hangs along with it: wait for it to recover instead of ending whereleft.

## What can be restored

| What | How |
|---|---|
| Programs with a window | Started again |
| Programs hidden in the notification area | Started again, not ticked by default |
| Chrome, Edge | Only the browser is opened. It restores its own tabs if "Continue where you left off" is turned on, and asks first after a power failure |
| Terminals running Claude Code | A terminal in the same folder. Claude Code itself is not started |
| Other terminals | A terminal in the folder it was started in, not ticked by default |
| File Explorer windows | Opened again |

Every item is checked once more right before it is started, so nothing that is already open is started twice.

**What cannot be restored**: unsaved documents, the state inside a program, commands running in a terminal, window positions, and Microsoft Store apps.

## Data and privacy

- Settings and records are kept in `%LOCALAPPDATA%\whereleft`. They contain paths of programs and folders and the notes and arguments you typed in yourself, never window titles or command lines. The pictures in the overview are shown by Windows itself, whereleft neither reads nor saves them.
- The folder list comes from `history.jsonl` in the `.claude*` folders of your user profile. These files are only read, and only for the folders and times in them.
- While recording, whereleft looks at the command lines of programs with a window, to leave out browsers started by scripts, and reads the memory of shells and Claude Code to find the folder they are in. Command lines are never saved.
- Nothing is sent anywhere.

## Uninstall

1. Turn off "Start with Windows" in the settings.
2. Quit from the icon in the notification area and delete `whereleft.exe`.
3. Delete `%LOCALAPPDATA%\whereleft`.

If the exe is already gone, this removes the startup entry:

```
reg delete HKCU\Software\Microsoft\Windows\CurrentVersion\Run /v whereleft /f
```

## Build

Requires Rust and the MSVC build tools.

```
cargo build --release
```

`whereleft.exe --demo` shows made-up data. It does not read your history and does not write anything.

## Requirements

64-bit Windows 10 or 11. Tested on Windows 10 only. Not tested yet: Windows 11, and shutting down with Fast Startup turned on.

## License

[MIT](LICENSE)

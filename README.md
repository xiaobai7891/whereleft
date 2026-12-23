# whereleft

[中文](README.zh.md)

A small Windows tool that does two things:

- **Recent folders**: lists the folders you last worked in with Claude Code. Press Enter to open one in a terminal.
- **Restore**: remembers which programs, terminal folders and File Explorer windows were open before a shutdown. After signing in again, one click brings them back, all or only some of them.

![Recent folders](docs/images/recent-en.png)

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

- Settings and records are kept in `%LOCALAPPDATA%\whereleft`. They contain paths of programs and folders and the notes and arguments you typed in yourself, never window titles or command lines.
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

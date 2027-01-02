# whereleft

[中文](README.zh.md)

A small Windows tool that does eight things:

- **Recent folders**: lists the folders you last worked in with Claude Code. Press Enter to open one in a terminal.
- **Overview**: every open terminal on one page, as a live picture. Click one to switch to it. Browsers that sessions start can be hidden.
- **Reminders**: a notification when a session of Claude Code, Codex or agy (Antigravity CLI) needs approval or a reply, and a Telegram message when nobody reacts.
- **Restore**: remembers which programs, terminal folders and File Explorer windows were open before a shutdown. After signing in again, one click brings them back, all or only some of them.
- **Search**: finds files on your drives by name, path or content, those of your projects first. A shortcut opens it from within any program.
- **Launch**: the programs and folders you use often, in groups, one click away. A panel at the edge of the screen shows them as well.
- **Workspaces**: saves the terminals, programs and folders that are open, along with where their windows are. One click opens what is missing and puts every window back into its place.
- **Isolated terminals**: Claude Code, Codex and others run under an account of their own. They can change the project you have opened, but no other files, and cannot get at your other programs.

![Recent folders](docs/images/recent-en.png)

![Overview](docs/images/overview-en.png)

![Restore](docs/images/restore-en.png)

A single exe. No installer, and no network access unless you turn on Telegram messages. Administrator rights are only needed to create and delete isolated environments, to change the rights of some files for them, and to turn on the change journal of a drive.

## Getting started

Download `whereleft-windows-x64.zip` from Releases, put the `whereleft.exe` in it somewhere it can stay and run it. The first time, it asks whether to start with Windows: it can only remember what was open, and tell you about sessions, while it is running in the background.

The program is not code-signed, so SmartScreen may stop it. Choose "More info", then "Run anyway", or build it yourself.

Closing the window leaves whereleft in the notification area. Right-click the icon to pause recording or to quit.

Moved close to an edge of the screen, the window snaps to it. Move on and it comes off again.

Right-click an icon on the left to hide it, or to choose the size of the icons, which pages are there and in which order. The same is under "Sidebar" in the settings.

| Key | Recent folders | Restore |
|---|---|---|
| Just type | Search | |
| `Enter` or double-click | Open the current row | Start the current row |
| `Space` | Tick | Tick |
| `Ctrl+Enter` | Open everything ticked | Restore everything ticked |

The star in front of a name makes a folder a favorite: it stays at the top, however long ago you used it. Click the note column to write a note, which the search finds as well.

"Already open" or "Waiting" in front of a path means that there is a terminal in that folder. Click it to go there. Behind the path is the git branch.

The buttons above the list tick a whole batch at once: your favorites, what you used in the last hour, 24 hours or 7 days, what you use often (on 5 or more of the last 30 days), or everything on display. Another click takes the ticks away.

Works with Windows Terminal (new window or new tab, any profile), PowerShell 7, Windows PowerShell, cmd and Git Bash. You can also enter a terminal of your own with its arguments, where `{dir}` stands for the folder.

## Overview

- Each picture is one terminal window. Above it are the folders open in it, Codex or agy when they are running there, the name of the session, the git branch, your notes, and what is being worked on.
- Click a picture to switch to that terminal, drag it to move it. The selected one has a blue frame, or an amber one while it is waiting for you.
- The arrow keys select the picture next to it, and `Enter` switches to that terminal. While you are typing in an embedded terminal the keys belong to that terminal.
- Choose a layout at the top right:
  - **1 to 4 columns**.
  - **One large**: the terminal you are working in, with small pictures of the others to the right or below. Click a small one and it trades places with the large one. The border between them can be moved.
  - **Free grid**: start from a template and change it to your liking. Drag borders to resize. Drag a terminal onto the middle of another to swap them, or close to one of its edges to put it there. Every folder keeps its place until you choose a template again, so a terminal you close and open again is back where it was.
- "Full screen" makes the overview cover the whole screen, with only a low bar at the top. Click it again to leave, or press F11 or Esc. While you are typing in an embedded terminal the keys belong to that terminal, so use the button there.
- "Arrange on desktop" fills the current monitor with all terminals, side by side.
- With "Embed terminals" turned on at the top right, Windows Terminal windows leave the desktop and the taskbar for the overview, and you can type in them there. With one large terminal, the small ones are only pictures: make one the large one to type in it. They go back to the desktop when you turn it off, when you quit and when whereleft itself crashes. **But if you end whereleft in the Task Manager, the terminals inside are lost.** That is why it is off by default. If a terminal hangs, whereleft hangs along with it: wait for it to recover instead of ending whereleft.
- With that turned on, a terminal you open while working in whereleft moves in right away. One you open while working in another program stays on the desktop until you go to the overview.
- In columns, the mouse wheel scrolls what is in the selected terminal while the pointer is on it, and the page everywhere else. Click an empty part of the page and it scrolls the page there as well, until you click a terminal again.

## Browsers started by sessions

Browsers that a session controls, with Playwright or through a debugging port for example, are listed at the bottom of the overview with a live picture, the folder of the session and the title of the page. Without any, there is nothing to see.

- "Hide" makes all windows of a browser fully transparent and takes them out of the taskbar and Alt+Tab. Pages go on as before, there is no need for headless mode. When the browser comes to the front, the keyboard goes back to the window you are working in.
- "Show" brings them back to the desktop and to the front, for signing in or having a look.
- With "Hide automatically" turned on, whatever browsers sessions start from then on are hidden right away. It is off by default, and in the settings as well.
- All of them come back when you quit whereleft. If it is ended by force, they go on running out of sight until you start whereleft again and show them.
- Browsers you have opened yourself, and those in which a session shows you a page or a document, are neither listed nor hidden.

**Limits**: works with Chrome, Edge and Chromium. Dialogs of Windows, like the one for choosing a file, are not hidden. Browsers that a script has put outside of the screen are only listed, without a picture. "Show" moves them to the desktop. An empty window can be seen for a moment as a browser starts, for less than 0.2 seconds: 5 out of 111 times when tested on Windows 10, and 28 out of 33 times on Windows 11. A browser that was started without `--disable-backgrounding-occluded-windows` stops drawing while other windows cover it completely, hidden or not. Playwright always uses that switch.

## Reminders

![Notification](docs/images/notification-en.png)

- When a session needs approval or a reply, it is marked in the overview, in the list of folders and on the icon in the notification area. After 3 seconds there is a notification with a sound. Click it to go to that terminal.
- There is none for the terminal in front. A full-screen program is not disturbed, the notification comes when it ends. Every wait is announced once.
- "Next waiting" in the overview goes from one to the next, beginning with the one that has been waiting longest. It is in the menu of the icon as well, next to "Do not disturb for 1 hour".
- Click next to the name of the folder to give a session a name, which tells several sessions in one folder apart. The tabs of one window share a name.
- "Notifications" is where you choose the events, the sound and the Telegram messages.

**Telegram**: create a bot with @BotFather, send it any message, and enter its token and your chat ID under "Notifications". A message is sent when a session has been waiting for 2 minutes, or at once when mouse and keyboard have not been used for 3 minutes or the computer is locked. Both times can be changed. HTTP and SOCKS5 proxies are supported.

**What is supported**:

| Program | Where the state comes from | Limits |
|---|---|---|
| Claude Code | Its records in the `sessions` folder | None |
| Codex | The title of the terminal | With several tabs in a window, only the one on display. Not when the status has been removed with `/title` |
| agy | `conversation_summaries.db` | With several of them in the same folder, only those that do not share a window with other tabs, and only that they wait |

Nothing has to be set up in these programs. Only sessions in terminals on this computer count, not those in WSL, in the background, or without a user like `codex exec` and `agy -p`. The question whether to trust a folder is not noticed. The files of Claude Code and agy are not documented, so an update can break the reminders. The overview tells you when it finds a status it does not know. Everything else keeps working.

## Search

![Search](docs/images/search-en.png)

The first time, click "Build index" on the search page. From then on, files that are created, deleted, renamed or moved are taken care of.

- The best matches come first: names that are exactly what you typed, then those that begin with it, then those that contain it. Among equals, files you have opened from here, files in the folders you worked in and files that were changed lately come first.
- What is found in folders of Windows and of programs, in `AppData`, `node_modules` and the like is listed at the end, under "Other places". Which places these are can be changed under "Search" in the settings.
- Chinese names are found by their pinyin or its initials.
- Click "Name", "Path", "Size" or "Modified" to sort by it. The buttons above show one kind of file only, and the list at the top right limits the search to a folder. The size of a folder is that of everything in it.
- The arrow at the end of the search box, or `Alt+↓`, offers what you searched for before. You can also save the current search there, or export all results to a CSV or TXT file.
- Drag results to File Explorer or another program to copy or move the files.
- A single file is deleted without a question. It can be restored from the Recycle Bin. USB drives and network folders usually have none, so Windows asks before anything there is deleted for good.
- "Search with WhereLeft" can be added to the context menu of File Explorer, under "Search" in the settings. In Windows 11 it is under "Show more options".

| Type | To find |
|---|---|
| `order json` | Both words, at least one of them in the name, the others in the name or the path |
| `json \| yaml` | Either of them |
| `config !test` | config, but not test |
| `*.pdf`, `report-??.xlsx` | Wildcards: `*` for any characters, `?` for one |
| `"order form"` | A name with a space in it |
| `D:\projects\` | What is in this folder |

**Conditions** can be combined with words, as in `order ext:pdf;docx dm:last7days`. The menu "Conditions" next to the search box has the most useful ones, and "Syntax" in it lists all of them.

| Condition | Meaning |
|---|---|
| `ext:jpg;png` | Extensions. Kinds of files: `doc:` `pic:` `video:` `audio:` `zip:` `exe:` |
| `file:`, `folder:` | Files only, folders only |
| `size:>100mb`, `size:1mb..5mb` | Size |
| `dm:today`, `dm:last7days`, `dm:2026-05`, `dm:2026-05-01..2026-05-15` | When it was modified |
| `regex:^IMG_\d+` | A regular expression |
| `case:README`, `ww:app` | Match case, whole words (`_` and `-` separate words) |
| `startwith:`, `endwith:`, `len:>50` | How the name begins and ends, how long it is |
| `path:src`, `parent:D:\docs` | Somewhere in the path, right in this folder |
| `child:*.mp3`, `childcount:>100`, `empty:` | Folders with such a file in them, with so many items, with none |
| `dupe:`, `sizedupe:` | The same name or the same size more than once. Together: both are the same |
| `content:timeout` | Files with this text in them, see "File contents" |
| `<a b>\|c`, `!<a\|b>` | Groups |

This is mostly the syntax of Everything. What is different: folders have a size, so `size:` finds them too (`file:` leaves them out). Several words can be spread over the name and the path. `D:\a\*.exe` is about this folder only, not about those in it. A condition that does not exist is pointed out instead of being looked for as text.

| Key | |
|---|---|
| `Enter` or double-click | Open |
| `Ctrl+Enter` | Open file location |
| `Ctrl+T` | Open its folder in a terminal |
| `Ctrl+C`, `Ctrl+Shift+C` | Copy the file, copy its path |
| `F2`, `Delete`, `Alt+Enter` | Rename, move to the Recycle Bin, properties |
| `F5` | Update the index of USB drives and network folders, and search the contents again |

**File contents**

![Searching file contents](docs/images/search-contents-en.png)

`content:` looks for text in files, as in `content:timeout ext:rs;toml`. Each result shows the first line with it, and in text files also its number.

- It reads text and code (UTF-8, UTF-16, GBK), `docx`, `xlsx`, `pptx` and PDF files. There is no text in scanned pages, so they are not found.
- Unless you say where, only the projects under "Recent folders" are searched. For other folders, choose a drive or a folder at the top right or type the path, as in `D:\docs\ content:contract`. Files in "Other places" like `node_modules` are not read, unless you choose that folder.
- Text with a space or `|` in it needs quotes: `content:"max retries"`. It can be combined with `case:`, `ww:` and `regex:`, as in `content:regex:"fn \w+_test"`. `!content:todo` finds files without that text.
- The files are read each time, there is no index of what is in them. A few thousand files take about a second, a whole drive can take minutes, and results are shown as they are found. PDF files are slower, about 60 per second. Of those with very many pages, only what can be read in 8 seconds is searched.
- Files of more than 10 MB are not read, or more than 100 MB if there is a condition with `size:`. Files that are only in the cloud are not downloaded. How many were left out is shown at the bottom.
- Nothing is read again when you sort by another column. The results do not follow changes in the files, press `F5` to search again.

**USB drives and network folders**

Open the list of places at the top right and choose "Add a USB drive or network folder". This is also the way to add drives with exFAT, FAT32 or ReFS.

- They can still be searched while they are disconnected. The results are marked as offline. A USB drive is recognized when it gets another letter.
- These places have no change journal. Their index is updated when they are connected again, and in the background when you search and the last update is more than 5 minutes ago (longer if there are many files). Press `F5` to update it now.

**Command line**

```
whereleft --search "ext:pdf dm:thisyear" --sort time-desc --count 20
```

This writes one path per line. `--json` writes a JSON object per line instead, with path, type, size and time, and for `content:` the line and its number. `--in <folder>` limits the search to a folder, and `content:` needs one. `--utf8` writes UTF-8 instead of the encoding of the console, where letters that it does not have become `?`, with a note about that. Exit codes: 0 found, 1 nothing found, 2 not understood, 3 no index, 4 could not write. It uses the index that is there, so whereleft need not be running. When you type this in cmd, the prompt may come before the results; add `| more` to avoid that.

**The search window**

![Search window](docs/images/search-window-en.png)

`Ctrl+Alt+F` opens it from within any program. The same keys or `Esc` close it. You can choose other keys in the settings, or none. They do nothing while a program fills the whole screen.

**Limits**:

- Files in WSL are not supported.
- Folders that your account may not read are left out. Folders that you have excluded under "Search" in the settings do not count towards the size of the folder they are in.
- Windows has to keep a change journal for the drive, as it does for the system drive. If another one has none, the search page tells you. Click "Turn on" there and confirm as administrator.
- If a lot has changed since whereleft was last running, the index is built again by itself. Until that is done, the old one is used. Building pauses while a program fills the whole screen.
- The list shows the first 10,000 results, and how many there are in all.
- Files whose names end with a period or a space, such as a `report.` made in WSL, are found, but cannot be opened, renamed or deleted.

## Launch

![Edge panel](docs/images/panel-en.png)

- Drag programs, folders, shortcuts or any other files there from the desktop or File Explorer, or choose "Add". Icons and names are found for you. What a shortcut points to is saved together with its arguments and folder, so it can be deleted afterwards.
- Click to run a program or to open a folder. Drag an icon to move it, onto the name of a group to put it there.
- Right-click an icon to rename it, to set its arguments, the folder it starts in and its rights, or to show where it is. Folders can be opened in a terminal. Right-click the name of a group to rename, move or delete it, or to sort it by use.
- "Run as administrator by default" is for all programs, and each of them can have a setting of its own.
- Whatever no longer exists is gray. Click it to choose another file.

**Edge panel**: with this turned on, the page is also a panel at the top, left or right edge of the screen.

- It comes out when the pointer stays at the middle of that edge for 0.3 seconds and goes away when the pointer leaves. The time can be changed in the settings.
- It also comes out when files are dragged to that edge, and takes them.
- Drag the empty space next to the groups to move it, and its borders to resize it. It cannot be where two monitors meet.
- It never takes the keyboard from what you are doing. It stays away while you move a window or select text, after a click at the edge, and while a program fills the screen.

## Workspaces

![Save this desktop](docs/images/workspace-en.png)

"Save this desktop" at the top of the launch page lists the windows on this desktop. Take the ticks away from what you do not need, give it a name and save it. Click its name whenever you want to have it back, on the launch page or in the edge panel.

- What is open already is not opened again but put back into its place. What is missing is started. All other windows stay as they are.
- The size, the place, maximized or minimized, and which window is in front of which are saved. When a screen is missing or has another size, the windows are adjusted to the ones there are.
- A window you drag in the meantime stays where you put it. Once you click or type somewhere, the keyboard stays there.
- Terminals open in their folder, in the terminal chosen under "Recent folders". A window with several tabs gets all of them. No command is run in them, and Claude Code is not started.
- Programs that are on the launch page as well are started with the arguments, the folder and the rights set there.
- Right-click a workspace to put back only what is open, to update it from the desktop as it is now, or to edit, rename, move or delete it. An update keeps what belongs to the workspace, open or not, and offers the new windows without a tick.

**Limits**: one window is saved for each program. Documents and browser tabs are not saved. Terminals embedded in the overview and windows on other virtual desktops count as open, but stay where they are. Windows of programs that run as administrator can only be moved if whereleft does so too. Microsoft Store apps are not listed; on Windows 11 these include Notepad and Paint. If a File Explorer window has several tabs (Windows 11), only one folder is saved.

## Isolated terminals

![Isolated environment](docs/images/isolation-en.png)

Create an environment under "Isolated" below the recent folders, which asks for administrator rights once. From then on the folders you have chosen it for open in isolated terminals. The choice is remembered for each folder and can be taken back at any time. The overview, reminders, workspaces and restoring work with isolated terminals too.

**Isolated terminals are there to prevent mistakes. They do not replace a virtual machine: do not run programs in them that you do not trust.**

Every environment is a standard account of its own on this computer that does not appear on the sign-in screen. This is what programs in there can do:

| What | Access |
|---|---|
| The project you have opened | Read and write. It is drive W: by default. `.git\hooks` is read-only |
| Other projects of the same environment | Read only |
| Your user folder (documents, desktop, `.ssh`, sign-ins of other programs and so on) | None, except for "Tools" |
| Other folders | Like any standard user of this computer, so most can be read. You can close them |
| Clipboard, screen, other windows, what you type elsewhere, your programs | None. Pasting into the terminal works as usual |
| Network | Not limited |

- The first terminal in a project has to wait until its files have been given the rights. With many files you can see how far it is, and cancel.
- Sign in to Claude Code, Codex and so on once in each environment. If the browser does not open by itself, hold Ctrl and click the link in the terminal to sign in with your own browser.
- The usual tools are found automatically. Add others that are installed in your user folder to "Tools" on the page of the environment.
- You can set the language and region, the time zone, environment variables (saved encrypted) and more folders to write to. The time zone is the variable `TZ`, which Node.js and others understand. Python, Git and Git Bash show UTC instead.
- Everything that was started in a terminal ends when it is closed.
- A Git repository made in an isolated terminal belongs to the account of the environment, and your own Git refuses to work with it. Once you trust what is in it, right-click the folder in the list and choose "Change the owner of the repository".

**Browsers**: sessions can work with pages and take pictures of them, but their windows are not shown. To see them, turn on "Allow windows" on the page of the environment. Programs in there can then capture the screen and control other windows as well, so only do that for projects you trust. The sandbox of Chrome and Edge does not work inside an isolated terminal, they need `--no-sandbox`. Playwright uses it by default.

**What this does not protect from**:

- Any file of the project can be changed, including the scripts in `package.json`, build settings and `.git\config`. Look at the changes before you run anything of the project in an ordinary terminal, Git included.
- Between terminals of one environment only mistakes are prevented, they are not fully isolated from each other. Use different environments to keep them apart.
- Whatever you sign in to in an environment can be read by the programs in it.

**To delete an environment**, choose "Delete environment" on its page. That removes the account with its sign-ins and takes back all rights. Projects are not touched.

**Limits**: projects have to be on a local drive with NTFS or ReFS. Network locations, whole drives, and folders with settings and sign-ins such as `.ssh` and `.claude` are not possible. Instead of a terminal of your own, PowerShell is used. Files that are shared with something outside the project (hard links, such as packages installed by pnpm) can only be read. To update them, delete `node_modules` in an ordinary terminal first and install the packages in the isolated one.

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

**What cannot be restored**: unsaved documents, the state inside a program, commands running in a terminal, window positions (save a workspace for these), and Microsoft Store apps, which include Notepad and Paint on Windows 11.

## Data and privacy

- Settings and records are kept in `%LOCALAPPDATA%\whereleft`. They contain paths of programs and folders, what is on the launch page, workspaces with the positions of their windows, and the notes, names and arguments you typed in yourself, never window titles or command lines. The pictures in the overview are shown by Windows itself, whereleft neither reads nor saves them.
- The folder list comes from `history.jsonl` in the `.claude*` folders of your user profile. These files are only read, and only for the folders and times in them. The state of the sessions comes from the `sessions` folders next to them, the titles of terminals and the database of agy, of which only the state, the folder and the time are read. None of that is changed. The git branch comes from `.git/HEAD`.
- While recording, whereleft looks at the command lines of programs with a window, to leave out browsers started by scripts, and reads the memory of shells, Claude Code, Codex and agy to find the folder they are in. If a browser is controlled by a script, the ID of the session is read from its environment variables, to find out which session has started it. Neither command lines nor these IDs are ever saved.
- Once you have built an index, the folder `index` contains the names, places, sizes and dates of all files on your drives, but nothing of what is in them. Files are only read when you search with `content:`, and nothing of that is saved or sent anywhere. It takes about 30 MB for a million files. The last 1,000 files you have opened from the search are kept in `searched.json`, to list them first. The last 50 searches and those you have saved are in `searches.json`. The history can be cleared, and turned off in the settings. Turning the search off in the settings deletes the index, the list of opened files and the history.
- With isolated environments, `isolation.json` contains their settings, the names of the accounts, and their passwords and variables, encrypted by Windows so that only your user account can read them. For the reminders, whereleft reads the state of the Claude Code sessions of these accounts.
- Nothing is sent anywhere by default. With Telegram messages turned on, whereleft connects to `api.telegram.org` and nothing else. A message contains the name of the folder, the name of the session and what it needs, never commands, questions or pictures of the terminal. The bot token is encrypted by Windows, and only your user account can read it.

## Uninstall

1. If you have isolated environments, delete each of them on its page first. Otherwise their accounts and rights stay in Windows.
2. Turn off "Start with Windows" and "Show an entry for searching in File Explorer" in the settings.
3. Quit from the icon in the notification area and delete `whereleft.exe`.
4. Delete `%LOCALAPPDATA%\whereleft`.

A change journal that was turned on from the search page belongs to Windows. It stays and does no harm. To turn it off, run `fsutil usn deletejournal /d D:` as administrator, with the letter of the drive.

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

64-bit Windows 10 or 11. Tested on Windows 10 21H2 and Windows 11 26H2. Not tested yet: shutting down with Fast Startup turned on. Telegram messages need the `curl.exe` that comes with Windows 10 version 1803 and later.

## License

[MIT](LICENSE). `whereleft.exe` contains `OpenConsole.exe` by Microsoft, the console of the isolated terminals, also under the [MIT license](licenses/OpenConsole/LICENSE) ([notices](licenses/OpenConsole/NOTICE.md)). The pinyin data comes from [pinyin-data](https://github.com/mozillazg/pinyin-data), under the [MIT license](licenses/pinyin-data/LICENSE).

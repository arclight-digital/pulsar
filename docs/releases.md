# Releases

Pulsar ships two version numbers in every update.

- **Releases** (`YY.M.N`) track changes to Pulsar's own apps, themes, and
  services: the year, the month, and that month's release number, so `26.9.1`
  is September 2026's first. The About page, the boot menu, `pulsar manifest`,
  and `pulsar doctor` all show it.
- **Nightly builds** (`44.20260929.0`) carry each day's upstream Fedora
  Silverblue updates, listed in the [nightly changelog](/docs/changelog).

Releases ship inside a nightly, so both arrive through the same update. The
two move independently. A month with no new Pulsar features keeps its release
while the builds go on, so the About page may read
`Pulsar 26.9.1 (44.20261103.0)` in November.

## 26.12.1

Pulsar's own programs are rewritten in Rust, and work as they did.
Messages between agent sessions wait in the Agents app's new Inbox until
you pass them on. Steam and Faugus lose the Flatpak permission that let
them run any command on the host.

### Rewritten in Rust

- These are Rust programs now: `pulsar`; Pulsar Commands, Agents, Pulsar
  Settings, Themes, Welcome to Pulsar, What's New and the installer; the
  theme engine; and the helpers behind Pulsar's services, among them the
  Steam and document portal watchers, Discord presence, the first boot's
  app install, the screen text and QR reader, the sandbox's push gate and
  `pulsar mcp`. So are the tools that build, check and publish each
  nightly and the ISO.
- Commands, flags, windows, shortcuts, settings and files are as they
  were. Each program was run side by side with the one it replaces, in
  containers of the image, on the old version's tests and on recorded
  cases, and gave the same output and ran the same commands. The apps
  were also compared widget by widget and screenshot by screenshot under
  a headless display.
- Pulsar's apps no longer run on Python, and a process list shows each
  under its own name instead of `python3`. Instead of a full Python traceback,
  an app now prints a single-line error message. An error that the old
  `pulsar` printed with a bash script's name and line number now starts with
  `pulsar:`.
- Where a library or a tool already does a job, the programs use it:
  crates Fedora packages (cargo compiles them offline), and the tools the
  image ships, such as `git`, `tmux` and `podman`.
- Short shell snippets remain only where a shell executes them directly: the
  line a tmux pane starts an agent or a job with, and a command sent to another
  machine, a toolbox or a terminal window.

### The Agents app

- An Inbox (the sidebar's first row, or Ctrl+Shift+I) holds the messages
  sessions send each other, on this machine and your other machines.
  Waiting groups them by the session they're for, with Paste into Agent
  Prompt, Copy and Mark Read. All lists every message by day, and Trash
  keeps deleted ones for 30 days. Tick several to mark, delete or restore
  them together, forward one into another session's prompt, search, or
  filter by session. `j`, `k`, `x`, Enter, `p`, `u`, Delete, and `/` work in
  the list. The Messages tab beside Changes and History is gone. The status
  bar shows how many messages wait to be passed on, and opens the Inbox.
  `pulsar agent inbox --everyone --json` lists every message, and
  `--set-read`, `--set-unread`, `--delete`, `--restore <id>` and
  `--empty-trash` manage them from a terminal.
- A message from another session, or a job's notice that it ended, now
  waits in the Inbox and reaches the agent only when you paste it into
  its prompt and press Enter. Nothing types it in, so agents can't drive
  each other while nobody is watching, and `pulsar agent send --now` is
  gone. That is Human-Driven, the default, in Agents > Preferences >
  Delivery (`pulsar agent messages delivery human|automatic`). Automatic
  delivers at the end of a turn: Claude Code and Antigravity CLI through
  their hooks, with an idle Claude Code woken, and Codex CLI and opencode
  pasted into their prompt. A sandboxed session's messages always wait.
- Announce New Sessions, in the same Preferences (`pulsar agent messages
  announce on`, off until you turn it on), has each new session tell the
  running sessions in the same git repository, worktrees included, who it
  is and how to write to it.
- The sidebar starts with how many sessions wait for you and how many
  have messages; each goes to the next such session, and so does
  Ctrl+Shift+J. The selected session is a gray fill. A session whose turn
  it is has an accent ring on its icon and an accent dot at the end of its
  row, and a gray dot marks a change you haven't seen. Nothing pulses
  anymore. The pulse animation redrew the window on every frame of the
  display, and the app's memory grew until it froze (4.3 GB after three days).
- A window that stops responding for 30 seconds restarts itself. Your
  sessions keep running and are there when it comes back, while any command
  running in a shell tab ends. This was seen once on the NVIDIA image after
  waking from sleep, when the app waited inside the graphics driver for a
  frame that never finished. The app also writes what each of its threads
  was doing to `~/.local/state/pulsar/agents-freeze.log` after 15 seconds,
  and won't restart twice within 10 minutes.
- A stopped session's page says when it stopped, what Continue picks up
  and what is waiting there, with Continue and Archive.
- Changes has "The agent's last turn": what the agent changed in the turn
  it is on, or the one that ended last. Revert File there puts a file back
  as it was before that turn. Pulsar keeps a snapshot at the end of each
  of a session's last three turns. `pulsar agent diff <session>
  --last-turn` and `pulsar agent undo <session> --file <path> --last-turn`
  do the same from a terminal.
- Right-click or Enter on a changed line opens a comment for that line,
  and the footer names the line the cursor is on. A diff over 5000 lines
  is cut, with a note, instead of holding up the window.
- Closing a shell tab ends its shell. Before, the shell kept running, and
  on another machine each closed tab kept one of the ten SSH channels the
  machine allows. A tab that is running a command asks first and names
  it; Cancel keeps the tab and the command.
- In another machine's session, dragging selects text as it does in a
  local one, once that machine has this release too.
- The window no longer freezes while tmux is slow to answer, as it could
  after a resume.
- Notifications and messages name a session by its title, as the sidebar
  does.
- Open in Terminal, and every other command Pulsar runs in Ptyxis, opens
  a Ptyxis window of its own. Before, the first one after a login came up
  behind the restored Ptyxis session at 80x24, and shrank the session in
  the Agents app too.

### Pair a phone

- `pulsar machine pair`, or Pair a Phone under Phones in Agents >
  Preferences, shows a QR code for the Pulsar Agents iPhone app. Scan it
  from the app's Add machine, or with the Camera, and the phone is on this
  machine's SSH without typing a hostname, a password or a key.
- The code holds a throwaway key that can only finish the pairing. It works
  once and expires after ten minutes, and sshd itself refuses it after
  that. The phone checks this machine's host key against the one in the
  code before it sends anything, then sends the public half of a key it
  made in its own Keychain. Its private key never leaves the phone.
- Phones lists each paired phone with Remove (`pulsar machine pair --list`
  and `--revoke <name>`). Pairing needs the SSH server on, which Pulsar
  leaves off; Pair a Phone offers to turn it on.

### Agents

- `pulsar agent send` takes its text from `--file <path>` or `--stdin`,
  for long or multi-line messages.
- Starting an Antigravity CLI (`agy`) session registers the `pulsar` MCP
  server for Antigravity CLI, so it messages other sessions without asking you
  to approve each `pulsar agent send`. An Antigravity CLI session resumes the
  conversation it last had open, not the first one Pulsar saw.
- `pulsar agent run --prompt` and `pulsar machine run --prompt` started
  by an agent, from inside its session, start the new session idle with
  the prompt waiting in its Inbox.
- The sandbox refuses to start when an agent's config file in the project
  is a symbolic link (a committed `.agents` pointing at `~/.ssh`, say),
  and `sandbox = on` in `.pulsar/agent.toml` can't be overridden with
  `--no-sandbox` while the global setting is on too. While a sandboxed
  agent runs, the git Pulsar runs on its project (turn snapshots, `agent
  diff`, undo) no longer reads hooks or config the agent planted.
- With `push = branches`, the push gate no longer lets a push to the
  default branch through when that branch wasn't known at setup.
- `pulsar machine` works with another machine whose login shell is fish
  or dash.
- Starting a sandboxed session no longer needs `python3` on the host.
- Without `git`, `pulsar agent sessions --json` still lists every session,
  with no snapshots, and says once that git can't be run. Previously, it
  listed none.
- `pulsar agent undo <session> --file` on a path that goes through a
  symbolic link says so in one line. Before, git's own error came first.

### Gaming

- Steam and Faugus no longer have the Flatpak permission
  (`--talk-name=org.freedesktop.Flatpak`) that let anything running in
  them run any command on your system. gamescale reaches the desktop
  through a broker of its own, a socket at
  `~/.local/state/gamescale/broker.sock` that the image starts in every
  session. If you set gamescale up with its own installer on an older
  image, run `pulsar setup gamescale` once to take the permission out of
  your user override.
- gamescale 3.0.0 is one Rust program, in place of a shell script, and
  the same file runs on the host and inside Steam's and Faugus's
  sandboxes. Its flags, `games.conf` and launch options are unchanged.
- A Flatpak update no longer breaks a running Steam. GNOME Software's
  automatic update replaced the Mesa GL and Compat.i386 extensions under
  it, Flatpak deleted the copies Steam had open, and every game launch
  failed within 3 seconds until Steam was restarted. Pulsar's Flatpak
  carries upstream's fix, so an extension a running app uses stays until
  the app quits.
- `gg` with a combined flag and a value, such as `gg -fs 1.5 %command%`,
  starts the game. gamescale took the value for the command.

### Installer

- An encrypted install could say it was done and leave a system that
  never unlocked its disk at startup: the installer read the encryption's
  ID before the system had it. It reads it from the disk now, and an
  install without one fails.
- A failed install beside another Fedora-family Linux puts back both of
  that Linux's boot folders, so it starts again.
- Windows' fallback boot loader is saved for later whatever case its file
  name is in, and the check that keeps it up to date no longer fails on
  every boot.
- The live ISO doesn't run the game, GPU and what's-new services. On the
  NVIDIA ISO they downloaded about 1 GB of GL extensions into memory in
  the middle of an install.
- A failed install whose partitions won't unmount leaves them and says so.

### Also

- Discord no longer says you're playing a game while Steam runs that
  game's install script after an update (about 30 seconds of "Playing The
  Witcher 3" with the game closed).
- `pulsar open <app>` opens one of Pulsar's apps from a terminal:
  `settings` (or `settings updates`, `settings appearance`,
  `settings agents` for a page), `agents` (or `agents <session>`), `themes`,
  `commands`, `welcome` and `whats-new`. The terminal gets its prompt
  back, and closing it leaves the app open.
- Pulsar Commands hands sums to `qalc` (Qalculate), which the image now
  includes, so it takes anything `qalc` does: `3 mi + 188 yd in km`,
  `72 fahrenheit in celsius`, `sqrt(2)`, `today + 90 days`. "in" works as
  well as "to". Dates are written `qalc`'s way: `in 90 days` and
  `days until dec 25` no longer answer. Exchange rates are `qalc`'s own
  (it refreshes them once a day) instead of frankfurter.dev's.
- Git LFS is in the image, with its filter in `/etc/gitconfig`, so a
  clone of a repository that keeps models, datasets or game assets in LFS
  gets the files, not pointer files. A toolbox without git-lfs is
  unaffected.
- After a resume, Flatpak's metadata refresh no longer asks for your
  password. GNOME Software runs it about 20 seconds after a resume, before
  the session counts as active. Installs, updates and removals ask as
  before.
- Under glass, a switch's knob, a slider's handle, Files' selection over
  the list, a narrow window's sidebar over its page, the magnifier and a
  label being edited are solid in the theme's colors. The page showed
  through them.
- Opening an app folder in the overview no longer adds a layer of glass
  each time.
- Welcome to Pulsar no longer keeps a CPU core at 100% while it is open.
- In Pulsar Settings, Roll Back… appears once there is an image to go back
  to. A click before that failed.
- `pulsar theme import base16` parses base16 schemes with a real YAML parser,
  so quoted keys and a `#` inside a name work, and a file indented with tabs is
  refused.
- `pulsar theme revert` no longer stops part way when the theme's
  extension is the only one on. A shared theme whose slug isn't letters,
  digits, `-` and `_` is refused. Previously, a crafted slug could write and
  delete files outside its folders.
- `pulsar verify` fails a signature without its Rekor entry.
  `--allow-pre-rekor` checks an image signed before Rekor logging on the
  key alone.
- `pulsar report` hides more secrets: `Authorization: Token …` and the
  other schemes, names such as `AWS_SECRET_ACCESS_KEY=` and
  `GITHUB_TOKEN=`, and a password in a URL. `pulsar doctor` and `report`
  no longer fail on a crash in a program whose path has a quote in it
  (Baldur's Gate 3).
- `sudo pulsar checkpoint diff` and `restore` stop, with nothing changed,
  when a checkpoint's saved list of files is empty or can't be read.
  Before, every file read as removed, and restore acted on that.
- `pulsar job log` keeps the text after a line-clearing control sequence.
  "Done." could show as "ne.".
- `sudo pulsar checkpoint` sees and restores edits to `/etc` files with a
  backslash in their name, such as the units
  `systemctl edit 'var-mnt\x2ddata.mount'` makes.
- Sound that would have fallen back to a network speaker you didn't pick
  plays on the best local output. Before, it waited, silent, for an
  output to turn up.
- With `scx.service` on, the boot health check no longer warns on every
  boot.
- `/dev/ntsync` is open to the logged-in user only, not every account.

## 26.11.2

Coding-agent sessions get their own app. Antigravity CLI replaces Gemini
CLI, and opencode moves to version 2.

### The Agents app

- Agents, in the app grid and Pulsar Commands, shows every agent session
  under its project. Each session is the agent's own terminal, inside the
  window. Closing the window leaves them working.
- With no session open, the window asks what the agent should do, in which
  project. That text becomes the agent's first message, and the session's
  name unless you type one in Name. Controls for choosing the agent, a
  worktree, and the sandbox appear beside it and are remembered per project.
  Renaming a session gives it a new icon.
- Opening a stopped session continues it, on the same conversation for
  Claude Code and opencode, and for Antigravity CLI once Pulsar has seen
  its conversation. Codex CLI picks up its latest conversation in that
  folder, which is the same one for a session in its own worktree.
- Changes lists the files the agent changed, since the session started or
  since the last commit, with each file's diff and Revert File. A comment
  on a diff line is typed into the agent's prompt as `path:line: …` for
  you to send.
- In the app a session is only its agent: tmux's keys, menus and status
  line aren't there, and when the agent quits you get Continue, not a
  shell. The mouse wheel scrolls back through the session, or through
  Claude Code's own transcript in its fullscreen mode, and typing goes
  back to the prompt. A terminal attached to the same session keeps tmux
  as it was. While the app shows a session, its window takes the smaller
  of the app's and a terminal's sizes, so the two stop resizing it in
  turn. A session the app has open but isn't showing doesn't count,
  on this machine or on another one.
- Sessions stay where they are in the list: newest started on top in each
  project, and the project with the newest session first. Drag a session
  within its group, or a group by its heading, to put them in your own
  order (or right-click for Move Up and Move Down, or Alt+Up and Alt+Down
  in the list, with Shift for the whole group). New sessions still come in at
  the top. A session waiting for your input pulses. Right-clicking a terminal
  gives Copy and Paste, and Select All in a shell.
- Ctrl+\` (or the terminal button in the header) opens a shell under the
  agent, in the session's folder (its worktree, when it has one), with a
  divider to drag. Ctrl+Shift+\` or + opens another in a new tab; each tab
  is named for the folder its shell is in. Each session keeps the panel
  shown or hidden as you left it there. Hiding it leaves the shells running, and when one finishes a command or rings its bell while
  you can't see it, its tab and the terminal button get a dot. `exit`
  closes a tab. A session on another machine gets its shells on that
  machine (`pulsar machine shell`). A sandboxed session's shells run on
  your machine, outside the sandbox.
- Each session in the list has a bar for how full its context is. A
  status bar under the open session shows the agent and model, what it is
  doing, the context used against the window, Codex CLI's 5-hour and
  weekly limits, whether it is sandboxed, its branch, and how many files
  it changed (click for Changes). It also shows the account the agent is
  signed in with on the session's machine, what it may do without asking
  (Claude Code's permission mode, Codex CLI's approvals and sandbox, in
  the warning color when it never asks), the ports that servers in the
  session's folder listen on (click one to open it in the browser), and
  the session's scratch folder once it holds 100 MB, in a warning color
  when the disk gets tight. Each of these shows whole or not at all: on a
  narrow window the least needed make room first (the scratch folder,
  unless the disk is low, then the branch, the mode, the account, the
  ports).
  The numbers come from each agent's own files. Claude Code and
  Antigravity CLI don't write their plan limits to disk, so those two
  show context only.
- Ctrl+Shift+B (or the button over the list) narrows the session list to
  the agents' tiles, which still show who is working and who needs you.
- The list's footer shows how much room is left on `/var`, amber when it's
  getting tight and red when it's nearly full. Click it for the big things
  in `/var/tmp`, `~/.cache` and the sessions' scratch folders, each with
  Delete. `pulsar agent disk` lists the same, and
  `pulsar doctor suspend-room` says whether a suspend will fit.
- Antigravity CLI and Codex CLI sessions now say when they finish a turn,
  as Claude Code's do: the session shows as waiting in the app until you
  send it something, and a notification comes when you aren't looking at
  it. Pulsar adds a `pulsar` entry to agy's `~/.gemini/config/hooks.json`
  (a Stop hook for the end of a turn, and a PreInvocation hook that says
  when the next one starts, so typing a draft or opening `/context`
  leaves it waiting), and gives Codex a `notify` program on its command
  line unless you have one of your own. opencode doesn't yet. A Claude
  Code or Codex CLI session whose screen hasn't changed for 20 seconds is
  waiting too, even without that signal: both show a ticking counter
  while they work, and Claude Code runs no hook when you cancel a turn.
- Each session started with `--tmux` gets a scratch folder,
  `$PULSAR_SCRATCH`, for VM disks, builds and downloads, mounted into the
  sandbox too. It's deleted with the session.
- History lists the snapshot taken at each start, and Go Back puts the
  files back, stopping the agent first if it's working. The Undo button
  that appears after takes it back.
- Archive (the × on a session, or Ctrl+Shift+Delete) hides a session, with
  Undo. Archived sessions are deleted after 7 days with their undo
  snapshots. A worktree with uncommitted changes is never deleted, and
  branches stay. `pulsar agent sessions --archive`, `--unarchive` and
  `--tidy` do the same from a terminal.
- A notification's Open, Pulsar Commands and Pulsar Settings' Agents page
  all open the session in the app. Open finds the app when it's running,
  wherever it was started from. The notification also has Open in
  Terminal, for a terminal on the session instead. Without the app, Open
  opens a terminal.
- `pulsar agent read <name>` shows another session's screen, and
  `pulsar agent send <name> <text>` types a message into its prompt, labeled as
  from another session (`<name>@<machine>` for a session on another of your
  machines). It goes in only at the end of that agent's turn, never into a
  permission question, and while you watch the session only with `--now`.
  Messages are logged in `~/.local/state/pulsar/agents/messages.log`, and one
  session can send another at most 10 in 10 minutes. Claude Code, Codex CLI,
  and Antigravity CLI sessions take messages, while sandboxed sessions don't
  yet.
- Help (F1, or the main menu) has the practices that keep agents out of
  each other's way, each tied to the feature that does it, and the keyboard
  shortcuts.
- Preferences (Ctrl+, or the main menu) sets the agent, sandbox and pushes
  new sessions start with, whether sessions can message each other and how
  many, and how long archived sessions are kept (a day, a week, 30 days or
  for good). The first four are the CLI's own settings: `pulsar agent
  settings` shows them.
- Each message has an id. `pulsar agent inbox` lists a session's messages
  both ways, `send --reply-to <id>` answers one, and the Messages tab
  beside Changes and History shows the open session's. A Claude Code
  session gets its mail through its own hooks, at the end of a turn or as
  it arrives while the session is idle, so nothing is typed into it.
  Antigravity CLI gets it the same way at the end of a turn. Codex CLI, and
  an idle Antigravity CLI, get it typed into their prompt.
- `pulsar job run -- <command>` runs a long command in a tmux of its own,
  keeps its output (`pulsar job log`), and notifies you when it ends.
  `--notify <session>` also tells that agent session how it ended.
- `pulsar mcp` gives agents the same tools: `sessions`, `session_read`,
  `session_message` (with `reply_to`), `inbox`, `job_start`, `jobs`,
  `job_log` and `job_stop`, plus `machines`, `machine_job`, `machine_run` and
  `machine_fetch` for your other machines. For example, an agent on a laptop
  can send a branch to a desktop, start a build or training job there, and
  receive the result when it finishes. The ones that change something are
  marked as writes, so the agent asks you first. A sandboxed agent doesn't
  have `pulsar mcp`.
- Run `pulsar machine add <name> <ssh target>` to connect another Pulsar
  machine over SSH. Its sessions show in the app as `name@machine` and open
  the same way as local sessions. Each machine keeps one SSH connection open
  breaks, you remove the machine or you log out. The app connects only
  while its window is in front and the screen is unlocked, so an SSH agent
  like 1Password asks for the key once per connection. If you cancel that
  or don't answer, the app stops asking until you click Try Again. A key
  that needs a passphrase typed fails.
- Announce This Machine, in Agents > Preferences > Your Machines (or
  `pulsar machine announce on`), publishes the machine on the local network
  over mDNS with your user name and release. It's off until you turn it on.
  The same page, and `pulsar machine discover`, list the Pulsar machines
  that announce, each with Add. If your SSH key isn't on one yet, Add says
  the `ssh-copy-id` line to run.
- `pulsar machine run <machine> <agent> --prompt <text>` sends your branch to
  another Pulsar machine, with uncommitted changes as one commit on top, to the
  same project under your home there, and starts the agent on it in a worktree.
  `pulsar machine job <machine> --notify <session> -- <command>` runs a command
  there the same way, and the session here hears how it ended.
  `pulsar machine fetch <machine> <session>` brings that session's branch back
  as `<machine>/<session>`, its uncommitted work on top. Your checkout is never
  touched on either side. Code moves via git, while data files stay put.
- `pulsar agent diff <name>` shows what a session changed since it started.
  `pulsar agent run --prompt <text>` starts the agent with a first message.

### Agents

- Antigravity CLI (`agy`) replaces Gemini CLI in `pulsar agent add` and the
  welcome. `gemini` and `aider` still run and can be removed if you have
  them, but are no longer offered.
- opencode is version 2 (`@opencode/cli`).
- Agents in the agents toolbox (Codex, opencode, agy) can message other
  sessions and read their inbox through `pulsar mcp`. Its server runs on
  the host and couldn't tell which session they were in, so it refused.

### Also

- git keeps HTTPS passwords in the keyring (`git-credential-libsecret` is
  in the image) instead of in plain text in `~/.git-credentials`.
- A speaker on the network (AirPlay and other network audio) plays only
  when you pick it; PipeWire no longer makes one the default by itself.
- Sublime Text's menu bar gets the glass blur, and GTK 3 windows take glass
  like GTK 4 ones.
- With glass on, icons dragged onto the dash reach it again, so you can
  reorder favorites and add one from the app grid, and Alt+Tab selects the
  app under the pointer. Previously, the glass lighting layer intercepted drags
  and pointer hovers on both.
- On the NVIDIA image, DirectX 11 games in Steam and Faugus no longer hang
  the GPU on DXVK's descriptor heap (Boltgun every run, Sins of a Solar
  Empire II on its first frame in a game): Pulsar sets
  `DXVK_CONFIG=dxvk.enableDescriptorHeap = False`. A launch option that sets
  `DXVK_CONFIG` replaces it, so add that setting to yours.
- The NVIDIA driver is 620.70.06.

## 26.11.1

Coding agents can run in sessions that outlive their terminal, and
Super+Space opens Pulsar Commands. The desktop is GNOME 51.

### Agents

- `pulsar agent run <agent> --tmux <name>` keeps a coding agent in a named
  session that outlives its terminal window. `pulsar agent attach <name>`
  goes back to it from any terminal, and `pulsar agent attach` alone goes
  to the one you used last. When a Claude Code session restarts, Pulsar
  starts it with `--resume` and that session's conversation ID, and a
  sandboxed session stays sandboxed. Sessions run on their own tmux
  server, apart from yours. tmux is now in the image.
- When an agent in a session you aren't looking at rings the terminal bell,
  a notification says so (for Claude Code, whether it finished or needs
  you), and its Open button takes you to that session.
- `--worktree` gives a session its own git worktree and branch, so several
  agents can work in one project without touching each other's files. It
  works in the sandbox too.
- `pulsar agent undo <name>` puts a project's files back as they were when
  the session started (in a git repository), however often it was restarted
  since, and `--redo` takes that back. Commits made since, and the branch,
  stay where they are. Files git ignores, and any file `--redo` couldn't
  put back, are left as they are, and the undo lists them. Untracked files
  over 50 MB aren't saved.
- `pulsar agent sessions` lists the sessions and what each is doing, and
  `pulsar agent usage <name>` shows a Claude Code session's tokens.
- Pulsar Settings has an Agents page listing each session with its folder
  and usage, and Open, Undo and End buttons.

### Pulsar Commands

- Super+Space opens Pulsar Commands. Type to find one of Pulsar's actions:
  copy text or read a QR code on the screen, switch themes, check for
  updates, open agent sessions, run the health check, make a checkpoint
  before a risky change, or ask your agent. With one keyboard layout,
  Super+Space has no layout to switch to, so Pulsar Commands takes it;
  Shift+Super+Space still switches if you add a second. With several
  layouts, Pulsar Commands is on Super+/.
- Type a sum (`2^10`, `15% of 80`), a conversion (`5 mi in km`,
  `100 f in c`, `2 GiB in MB`, `255 in hex`), money (`100 usd in eur`) or a
  date (`in 90 days`, `days until dec 25`), and Enter copies the answer.
  Exchange rates are the European Central Bank's, fetched from
  frankfurter.dev only when you type a conversion, and kept for 12 hours.
- Type part of an app's name and Enter opens it. Files come from GNOME's
  file index (LocalSearch), by name: Enter opens one, Ctrl+Enter shows it
  in its folder. A long name scrolls into view when its row is selected.
- It has a few easter eggs.

### Screen

- Super+Print copies the text in an area of the screen you select (English
  only). `pulsar screen qr` reads a QR code the same way, and a link in it
  can be opened from the notification.
- Super+Print and the Pulsar Commands shortcut are each set once. If your
  account already uses the key, it's left alone, and you can change either
  in Settings > Keyboard.

### Gaming

- When a program hits a GPU fault on NVIDIA, a notification names the
  program and the fault, once per program each boot. For a game's Xid 13
  or 109 it also suggests turning off DLSS in the game.
  `pulsar doctor gpu-faults` lists this boot's faults.
- Faugus games run the image's `gamescale`, as Steam games do. A game with
  `gamescale` in its launch arguments no longer hangs on its splash.
- Steam's window comes back when it stops redrawing after a resume on
  NVIDIA. The fix shipped in 26.10.1 never fired; now it does, and Steam in
  the background no longer counts as stuck.
- An update to the NVIDIA driver that Flatpak apps use is no longer
  installed under a running Steam or Discord. If an app is using the
  driver, the update is downloaded and waits for the next boot.
- Super+F makes any window fullscreen, and pressing it again puts it back.
  A Windows game whose windowed fullscreen sits under the top bar fills the
  screen with one press (tested with World of Warcraft).
- Discord shows the game you're playing. The Discord Flatpak's sandbox
  hides other programs from it, so Pulsar finds the game (a Steam game by
  its Steam ID, any other by its program) and tells Discord. Your Activity
  Privacy settings in Discord still decide who sees it. Windows games run
  with GE-Proton that set their own Discord status now reach it from
  Faugus, as they already did from Steam.

### Desktop

- GNOME 51, on Fedora 45.
- Menus, Quick Settings, notifications, the on-screen displays and the top
  bar have new glass: what's behind them is blurred and redrawn in the
  theme's colors, so a menu keeps its theme over any page or wallpaper,
  and a colored window behind it tints it a little. The button that opened
  a menu lights the glass nearest it.
- With Glass windows on, every app window, GTK 4 or GTK 3, is the theme's
  background color at 80% opacity, like the terminal, sidebar and page
  alike. Title bars are part of the glass window unless an app draws them
  separately (such as Image Viewer's title bar or tab bars), in which case
  they stay solid. Fullscreen windows are solid. Apps that draw their own
  window, such as Firefox, are unchanged.
- Dialogs that open in their own window are 80% opaque too, in the color
  the theme uses for menus inside apps. Dialogs inside a window
  (preferences, an alert) and toasts get the top bar menus' glass on
  GTK 4.22 and later, and are solid on older GTK.
- The lock screen is glass in the theme's colors over your wallpaper,
  toned so the clock, notifications and login text stay readable on any
  wallpaper.
- The Glass tint slider now sets how much of the color behind the glass
  comes through. All the way up, the glass is the theme's color alone.
- If the glass extension fails to load (after a GNOME update, say), apps
  open with solid windows instead of see-through ones with no glass behind.
- A window's glass no longer sits off to one side after you unmaximize it.
- The clock shows one highlight while the date menu is open, not two.
- The calendar's weekday names (2.9:1 before) now have at least 4.5:1
  contrast over the glass, and "No Notifications" at least 3:1.
- Pulsar uses the kernel's standard scheduler, EEVDF, by default again. On
  the hybrid Intel CPU it was measured on (a 275HX, 8 performance and 16
  efficiency cores), the sched_ext scheduler Pulsar shipped ran GNOME Shell
  on efficiency cores 66-78% of the time, and animations jumped to their
  end. `scx.service` is still there to turn on.
- Pulsar checks the document portal once a minute and restarts it when it
  stops answering, which hangs any Flatpak app opening a file. Flatpak apps
  already running can't open files again until they're reopened, so a
  notification offers to reopen them.
- AppImages that need FUSE 2 no longer stop at "AppImages require FUSE to
  run". Fedora ships only FUSE 3, so the image now adds FUSE 2.
- Welcome to Pulsar opens on a new account's first login again; on Fedora
  45 it never did. After an update to a new release, a notification opens
  What's New for it.

### Installer

- Before it erases a disk, the installer shows a warning, the disk and what
  is on it in red, and a red Erase and Install button.
- The disk step shows what it is doing. The install log is at
  `~/pulsar-install.log` while the installer runs, named on the failure
  page, and a finished install keeps it at `/var/log/pulsar-install.log`.
- The ISO's boot menu says "Install Pulsar", not "Install Pulsar 44", and
  no longer offers a rescue entry the installer can't use.

## 26.10.1

This release adds Pulsar's own installer, Pulsar Settings, and wider glass
support.

### Installer

- The ISO starts straight into Pulsar's own installer, which replaces
  Anaconda.
- Every disk is listed with its size, what is on it and its device name,
  so two drives of the same model can't be mistaken for each other. The
  USB stick the installer runs from is never offered, and no other disk is
  touched.
- Install beside Windows in 36 GB of free space, or erase the disk. Before
  an erase, the installer lists every partition that will be deleted and
  asks you to confirm. Nothing is written until you press Erase and Install
  on the last page.
- Beside Windows, Windows' partitions and boot files are left as they are,
  and Windows is added to the startup menu. A disk with BitLocker on is
  refused until it is turned off in Windows.
- Disk encryption is on by default, and you can turn it off. The
  passphrase prompt at startup uses the keyboard layout the passphrase
  was typed in.
- A failed install removes the partitions it made and says what state the
  disk is in. The window can't be closed while the install is writing to
  the disk.

### Pulsar Settings

- Pulsar Settings covers options that GNOME Settings leaves out. Appearance has the
  theme and every glass and lighting switch. Updates shows the release and
  image, checks for an update, downloads it and restarts into it, rolls
  back to the previous image, and keeps the current one from being cleaned
  up.
- The gear in Themes opens it, and so does the last page of Welcome to Pulsar.

### Glass and light

- Menus, OSDs, notification banners, dialogs and the dash are clearer. What is
  behind them keeps its shapes, softly blurred.
- The overview uses the blurred wallpaper as its background. Its search box and
  the dash's labels are lit glass.
- In apps, menus, popovers, floating dialogs and Files' file area are
  glass too.
- Alt+Tab's thumbnails, window previews in the overview and "not
  responding" dialogs get glass.
- File choosers and other windows that Flatpak apps open through the
  system are blurred like every other window. Before, they were
  see-through with the app behind them sharp.
- In the notification list under the clock, a collapsed group shows the
  notifications behind the newest as slivers, each a step darker, as stock
  GNOME does. Before, they showed through the one in front, text and all.
- Floating glass casts a soft shadow in the theme's own deep color.
- Glass turns off in Power Saver (a switch, on by default) and, if you
  want, while a game is running. A fullscreen game stops every blur
  beneath it and over it, and fullscreen apps are solid.

### Themes

- Four new themes: Eclipse, a pearl corona with a rose rim; Regolith,
  lunar dust and an amber gauge; Magnetosphere, green aurora over polar
  night; and Redshift, receding light in a plum dusk. Eclipse and
  Magnetosphere are dark only.
- A theme's blue or purple accent reaches GNOME as blue or purple, not
  gray.
- A theme with only one mode keeps it when Dark Style is flipped.

### Gaming

- Flatpak Steam runs `gg`, `ggm` and `gamescale` from the image, with no
  setup. If you set them up on an older image, quit Steam and run
  `pulsar setup gamescale` once to move to the image's copies. While Steam
  is open it keeps the old copies, so launches keep working until Steam
  restarts.
- On NVIDIA, the Steam client's window draws at the display's refresh
  rate instead of pausing for up to a tenth of a second. Games keep their
  own vsync setting.
- When Steam's window stops redrawing after a resume on NVIDIA, Pulsar
  restarts the stuck process.

### Crashes

- A crash notification has an "Ignore this" button, and
  `pulsar crashes ignore` lists and edits what is ignored. A Proton game
  that crashes as it quits no longer interrupts you.

### Under the hood

- Image signatures are logged in Rekor. `pulsar verify` checks the running
  image's signature and its log entry.
- The sched_ext scheduler loads on machines installed by Pulsar's
  installer, which never had the kernel config file it needed.
- `AGENTS.md` (the briefing coding agents read) is shorter and now checked
  against the system.
- Fixed a state-parsing bug that caused two issues: the first-boot default-app
  installer could treat an installed app as missing and loop, and
  `pulsar checkpoint restore` could miss an update staged after the checkpoint
  and leave it to boot next.

## 26.9.1

The first numbered release introduces Pulsar's theming engine and glass effects.

### Themes

- Twenty themes recolor the whole desktop in one step: GNOME Shell, GTK 4 and
  GTK 3 apps, the terminal, Text Editor, btop, coding agents and the wallpaper.
  Two-mode themes follow Dark Style on their own.
- Themes (Super+T) shows every theme as a card in its own colors.
  `pulsar theme set <name>` does the same from a terminal, and
  `pulsar theme revert` puts stock GNOME back.
- Flatpak apps are themed by default, and GTK 3 apps follow Dark Style.
- btop gets the theme's own colors in light themes too, instead of labels
  drawn in pale gray.

### Glass and light

- Menus, the top bar, OSDs, notification banners and app windows go
  translucent over a live blur of whatever is really beneath them, redrawn
  every frame, so it keeps up with a window dragged across it.
- Light: the button that opened a menu glows, the menu's rim is lit from it,
  and the edge warms when the battery runs low.
- App windows get a little glass too, with their cards kept solid and lifted
  so they stay readable.
- Every effect is its own switch, in the picker's Effects panel and the
  Pulsar Theme page of the Extensions app, with a tint slider and a Reset.
  High contrast turns them all off.

### Under the hood

- The sched_ext scheduler (scx_bpfland) runs again on Fedora's 7.2 kernels.
  Two things had kept it off: a build check that misread the kernel, and a
  missing link to the kernel config that every BPF scheduler needs.
  `pulsar doctor` now names that second cause if it ever comes back.
- `pulsar manifest` and `pulsar doctor` show the release beside the nightly
  build.

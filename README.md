# tveee

🔴🟠🟡 Warning slopcoded - made to operate my own TV YMMV  🟡🟠🔴

This is a rust port of [tv.sh](https://github.com/stuaxo/tv.sh) with more functionality.

Formerly called tvbee.


Command-line remote for Android TV over ADB. So far it has only been tested
on a Philips Android TV (Android 8). A Rust port of the `tv` bash script
(`~/.local/bin/tv` + `~/.local/lib/tv/*.sh`).

![tveee ui: live TV, the programme guide, the command palette, the log, the Ambilight and system panels, options, the menu, help and the apps, then searching YouTube and playing the video it finds](docs/tveee-ui.gif)

*`tveee ui`: live TV with the TV's load and free memory along the top, the
guide (sliding through time, programme details, filtering, the Favourites
and Radio tabs), the command palette (`:`) finding Ambilight actions and
the log of what tveee did lately, the Ambilight and system panels, options,
the menu, help, the apps (F2), then searching YouTube for a video, playing
it in remote mode, and seeking.*


## Dependencies:

You will need adb.
You will need to have enabled developer mode on your tv.

For screen mirroring scrcpy is required.


## Install

Download from the [releases page](https://github.com/stuaxo/tveee/releases):

- **Debian / Ubuntu / Raspberry Pi OS**: `sudo apt install
  ./tveee_<version>-1_<arch>.deb` (`amd64`, `arm64`, or `armhf` for 32-bit,
  which runs on every Raspberry Pi), which also pulls in `adb` (and suggests
  `scrcpy` for `tveee mirror`).
- **Other Linux** (any distribution, a NAS such as a Synology, ARM boards):
  unpack `tveee-<version>-<target>.tar.gz` and put `tveee` on your PATH. The
  Linux builds are static (musl), so they don't depend on the system's C
  library. Targets: `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`
  (64-bit ARM), `arm-unknown-linux-musleabihf` (32-bit ARM, any Pi) and
  `armv7-unknown-linux-musleabihf` (32-bit ARMv7 and later). tveee still
  needs `adb` (and `curl` for the Philips JointSpace commands) from the system.
- **Windows**: unzip `tveee-<version>-x86_64-pc-windows-msvc.zip`, and install
  Google's [platform-tools](https://developer.android.com/tools/releases/platform-tools)
  so that `adb.exe` is on your PATH.

The release builds include the full-screen remote (`tveee ui`). From source:

    cargo install --git https://github.com/stuaxo/tveee              # plain
    cargo install --git https://github.com/stuaxo/tveee --features ui

The plain build needs Rust 1.89 or newer (rustup.rs), and a C compiler for the
bundled SQLite that tveee caches the TV's guide in (`build-essential` on
Debian and Ubuntu); `--features ui` needs Rust 1.90 or newer.

On the TV, turn on network debugging (Developer options). `tveee findtv` finds
it on the network; point tveee at it with `TV_IP` (see below) and accept the
prompt on the TV the first time. `tveee diagnose` checks the whole setup:
adb (on PATH, `$ADB`, or under `$ANDROID_HOME` / `$ANDROID_SDK_ROOT`),
scrcpy, `TV_IP`, and the connection.

On Windows a few things are more limited: `status --watch` and `nowplaying
--watch` need a Unix terminal (use `tveee ui` instead), `logs <pattern>`
matches plain text rather than a regex unless `grep` is installed, and `time`
compares the clocks without checking the time zone.

## Compatibility

Most commands use plain Android TV / ADB features and should work on any
Android TV with network debugging on. Some parts are Philips-specific:

- the `philips` plugin (the JointSpace API), enabled only when detected
- the iPlayer, Arte and Dailymotion aliases (Philips NetTV web apps), and the
  `livetv` alias (Philips' TV app)
- input switching by keycode (`tveee input hdmi1`), which depends on the
  TV's firmware

Reports from other TVs are welcome.

## Commands

A few examples:

    tveee findtv                      # look for TVs on the network
    tveee diagnose                    # check adb, scrcpy, TV_IP and the connection
    tveee np                          # what's on: app, title, progress bar, link
    tveee details                     # channel, chapters, description (YouTube, via yt-dlp)
    tveee goto history                # a place in the app; 'tveee goto' lists them
    tveee goto chapter 3              # seek to a chapter of the video
    tveee guide                       # now/next on live TV (from the over-the-air guide)
    tveee guide bbc two               # one channel's programmes today
    tveee watch more 4                # switch live TV by channel number or name
    tveee fav add more 4              # add a favourite (synced with the TV)
    tveee status --watch              # the same plus power, volume, memory, storage; live
    tveee launch youtube
    tveee home --set projectivy       # choose the default home app (see --list)
    tveee search youtube cat videos   # or: tveee search livetv news
    tveee open https://youtu.be/...   # links go to the app that claims them
    tveee vol 20
    tveee seek 50%
    tveee ui                          # full-screen remote (needs the ui feature)
    tveee debloat apply --dry-run     # what the debloat profile would change

Every command takes `--help`. Commands that do something (mute, volume,
play, a channel, ...) say what they did on stdout; errors go to stderr, with
exit code 1 (2 for a mistake in the command). In scripts, `-q` (or
`--quiet`, or `TVEEE_QUIET=1`) says nothing unless it fails, and `--json`
prints one line: `{"ok":true,"message":"muted"}` or
`{"ok":false,"error":"..."}`. The full list, from `tveee help`:

<!-- commands:start (checked by a test: cargo test readme) -->
```text
Usage: tveee <command> [args]

Type 'tveee <command> --help' (or 'tveee help <command>') for help on a command.

[apps]
    app          what tveee can do with an app, and app-specific actions
    apps         list app aliases installed on the TV
    currentapp   show the app currently in the foreground
    foreground   bring an app's existing task to the front (alias: fg)
    free         force-stop idle RAM-hungry apps
    kill         force-stop one app
    launch       launch an app
    open         open a link in the app that handles it
    quit         quit the current app
    restart      restart the app in front (or <app>), back where it was (YouTube, Kodi)
    search       search inside an app (YouTube, Kodi, live TV, ...)

[debloat]
    debloat      disable unwanted system apps (reversible)

[diagnose]
    diagnose     check adb, scrcpy, TV_IP and the connection to the TV
    findtv       look for Android / Google TVs on the network

[display]
    mirror       show/control the screen on this PC with scrcpy (alias: scrcpy)
    screenshot   save a PNG of the screen

[guide]
    channels     channels you can watch, with what's on
    fav          favourite channels: list, add, remove
    guide        programme guide: now/next, or one channel's schedule
    onnow        the channel live TV is on, and what's on it now and next
    providers    content providers and what each can do
    watch        switch live TV to a channel, by number or name

[info]
    about        about the TV: model, Android, memory, screen, network
    details      more about what's on: channel, chapters, description
    goto         go to a place in an app, or a link from what's on
    list         the list the app in front shows, or choose item N from it
    logs         recent logcat, optionally filtered
    now          print the foreground window only
    nowplaying   what's on: app, title, progress bar and link (alias: np)
    privacy      privacy audit: microphones, cameras, tracking and ad software
    status       power state, foreground app, mute and free RAM
    time         show the TV's clock and compare it with this PC

[input]
    back         press the back button
    channel      change TV channel (alias: ch)
    home         go to the home screen, or choose the home app
    input        switch input source
    inputs       list the TV's input sources
    key          send any remote key
    text         type text into the focused field

[media]
    ff           fast-forward by an amount (alias: ffw)
    mute         mute (no-op if already muted)
    next         the next track or item queued
    pause        media pause
    play         media play
    playpause    toggle play/pause
    previous     the track or item before (alias: prev)
    rw           rewind by an amount (alias: rew)
    seek         jump to a position (time or percent of the way through)
    stop         media stop
    unmute       unmute (no-op if not muted)
    visualiser   show or hide the music visualiser (Kodi, while it plays music)
    vol          change volume

[options]
    options      tveee's own settings: list them, or set one

[pairing]
    pair         pair tveee with a service on the TV
    pairings     services tveee can pair with, and whether it has
    unpair       forget a saved pairing

[power]
    reboot       reboot the TV
    shutdown     power off completely (not standby)
    sleep        send the TV to standby
    wake         wake from standby

[tools]
    commands     list all command names and aliases
    completion   print a bash/zsh completion script
    do           run any action by its id (list them with no id; --all: every plugin's, with what they take)
    help         show this help, or help for one command (--all: every command, with its arguments)
    plugins      list plugins and whether they are enabled
    wait         wait until the TV is reachable and booted

Env: TV_IP (default 192.168.1.19); also read from ./.env or ~/.config/tveee/env
```
<!-- commands:end -->

Commands that bring an app to the front first (`channel` brings live TV
forward, since its keys only work there; `app kodi play` brings Kodi) take
`--no-front` to leave what's on the screen alone; their help says which.

Not listed above: `ui` (built with `--features ui`), and commands from plugins
that are enabled when the TV has what they're for: `jointspace` and `ambilight`
(`philips`; Ambilight: power, styles, each light's colour, handing the lights
to outside control), and for working on NetTV web apps (`philips`):
`nettv-apps` lists the wrapper packages, `nettv-open <url>` opens a page in
the NetTV browser, `nettv-inspect` and `nettv-eval <js>` look into its pages
and run JavaScript there (when the TV lets its WebView be debugged),
`nettv-log` reads its log, and `nettv-install <file.apk>` and
`nettv-uninstall <package>` put wrappers of your own on and take them off.
With the WebView debuggable, what a NetTV app plays shows its exact
position and seeks exactly. Those plugins
also add their apps: iPlayer, Arte, Dailymotion and live TV (`philips`),
YouTube (`youtube`). The `kodi` plugin (when Kodi is installed) uses Kodi's own
remote control, once it's on in Kodi (Settings > Services > Control > Allow
remote control via HTTP): what's playing with its exact position, exact
seeking, artwork in the ui's preview, `goto kodi movies|tvshows|music|...`,
links played in Kodi, and restarting it where it was (with the same subtitle
and audio tracks). `tveee details` shows the
plot, cast and streams; `tveee app kodi find|play <title>` searches its
library; `tveee app kodi subtitles|audio|scan|notify` switch tracks, scan the
library and show a message (also in the ui's menu); `tveee kodi-rpc <method>
[json params]` calls any method of its API and prints the result.
`tveee kodi-addons [available] [words]` lists its add-ons (or those its
repositories offer), `tveee kodi-addon <name>` opens one's page in Kodi and
`tveee kodi-install <name>` installs one (Kodi's API can't, so tveee opens
the page and presses Install). `tveee kodi-install <file.zip>` installs an
add-on from a zip on this computer with no Kodi screens: it checks the zip
and what the add-on needs, copies it into Kodi over adb and restarts Kodi
(back where it was); `tveee kodi-uninstall <id>` takes one off the same way. `tveee list`
prints the list on Kodi's screen (a folder, an add-on's listing) and `tveee
list N` chooses item N; `tveee visualiser` shows or hides its music
visualiser.
With `TVEEE_KODI_PATHS`
(see `.env.example`) the ui's preview shows frames of the video, not its
artwork. The ui hears Kodi's play/pause/seek at once (its port 9090, on with
"Allow remote control from applications on other systems"). `tveee pair kodi`
saves its login if it has a password.

## Plugins

Commands are grouped by plugin in `tveee help`, Django-style. A plugin
contributes actions (commands, ui menu items, anything `tveee do` can run)
and can add apps, content providers, pairings, panels and `diagnose` checks;
plugins are listed in `src/plugins/mod.rs`. Built-in plugins are always on and
live in the core crate (`crates/tveee-core/src/builtin/`). Vendor plugins are
crates of their own (`plugins/philips`, `plugins/youtube`, `plugins/kodi`)
and carry a detection check:

- `tveee options plugin kodi on|off|auto` (or the Plugins tab in the ui's
  options, `,`: tick or untick it, `a` for auto) fixes a vendor plugin on or
  off from the next start; `auto` goes back to checking the TV. Built-in
  plugins are always on.
- `TVEEE_PLUGINS=philips,-other` forces plugins on/off (over the options)
- otherwise the per-TV cache (`~/.cache/tveee/<ip>.plugins`) is used
- otherwise the TV is probed, but only when one of that plugin's commands was
  asked for (or `tveee plugins --refresh`); `help` never contacts the TV

`tveee plugins` shows what is enabled and why.

    tveee help            # all commands by category
    tveee help launch     # one command
    tveee launch --quiet iplayer
    tveee apps --all      # offline alias list

Environment: `TVEEE_PLUGINS`, `TV_IP` (default 192.168.1.19), and
`TVEEE_LOG=<file>`: a debug log of what tveee does (adb and HTTPS calls with
their timings, and failures the ui otherwise only shows briefly, or not at
all). For working on tveee without the TV: `TVEEE_MOCK_DIR=<dir>` with
`TVEEE_MOCK=record` saves what the TV answers (adb, HTTP, HTTPS) in `<dir>`;
without `TVEEE_MOCK=record`, tveee answers from there instead of asking the
TV (use the same `TV_IP`; see `crates/tveee-core/src/mock.rs`).

These can also go in a `.env` file in the current directory, or in
`~/.config/tveee/env` for every directory (see `.env.example`). Settings
already in the environment win, and only `TV_*` / `TVEEE_*` keys are read.

Needs `adb` in PATH (and `scrcpy` for `mirror`). The default build uses no
crates beyond std.

## Optional features

- `ui`: `tveee ui`, a full-screen remote (what's on, progress, volume; keys for
  play/pause, seeking and volume). Pulls in `ratatui`/`crossterm`.

      cargo install --path . --features ui

  Without it, `tveee ui` says how to get it. The remote is its own crate
  (`crates/tveee-tui`); optional plugins are compiled in with
  `#[cfg(feature = ...)]` in `src/plugins/mod.rs` and listed in `NOT_BUILT`
  when left out.

### In the remote (`tveee ui`)

`?` lists every key. Briefly:

- **What's on:** the app, title, progress (moving on at the speed it plays
  between reads: the *predict position* option), volume, and a row of things
  to do with it: Kodi's subtitles and audio track (for videos), `t list`,
  `z visualiser` (Kodi, while music plays), `g guide` (live TV), `/ search`.
  The top line has the TV's load and free memory (`F` frees memory).
- **Wide terminals** (100 columns and more) put the panels in a column on the
  right: the system panel (shown by default; `i`), the Ambilight (`l`;
  changed right in it with `L` or a click, a light's colour from a picker), the
  preview (`v`), and in remote mode (`tab`) the whole remote to click.
- **Remote mode** can't be missed: the frame goes thick and magenta, the
  status line says every key goes to the TV, and the pad shows each button with
  the key for it. Buttons a keyboard has no key for are on Alt: `alt+m` menu,
  `alt+i` info, `alt+g` guide, `alt+s` subtitles, `alt+t` teletext, `alt+p`
  play/pause, `alt+x` stop, `alt+↑↓` channel, `alt+←→` rewind and fast
  forward, `alt+-` `alt+=` volume, `alt+n` mute, and `F5`-`F8` the colours.
  It is modal: the pad, typing and `tab` stay in it, and anything else you
  do (`^p`, clicking a memory figure, a bar, a button on the card) leaves it
  for player mode.
  Pasting (your terminal's paste) types the text on the TV in either mode,
  after asking; "ask before pasting" in the options (`,`) turns that off.
- **Lists** move the same way everywhere: ↑↓, PgUp/PgDn, Home/End.
  - `:` or `ctrl+p`: every command, found by typing; it opens over whatever
    is open and closes back to it.
  - `g`: the live TV guide. `F2` or `a`: the apps.
  - `t`: the list the app in front shows (Kodi's folder or add-on listing,
    following Kodi's highlight; YouTube's chapters and links, following the
    chapter playing; iPlayer's profiles while it asks who's watching, which
    opens by itself; on its other pages, the programmes or episodes under their
    headings, with the way back); ⏎ opens a folder, plays, seeks to the chapter, or
    chooses the profile. The *iPlayer profile page* option can instead open
    the highlighted profile as iPlayer starts.
  - The log (`:` then "log"): select whole lines (shift+↑↓, `v`, or the
    mouse) and `y` copies them; `s` saves the log to a file.
- **Options** (`,`), also `tveee options`: *low bandwidth* (read the TV every
  4s, not every second; what you do still shows at once), *load & memory*
  (off: not read), *predict position*, and a Plugins tab to tick vendor
  plugins on or off (or `a`: decided by checking the TV).

## Not yet ported / planned
- Recordings (list / stop) via the JointSpace API on `https://<tv>:1926/6/recordings/*`;
  needs digest-auth pairing first.
- `status` info line for the NetTV webapps (iPlayer, Dailymotion, Arte): they all
  run inside `org.droidtv.nettvbrowser`, so telling them apart (and finding a
  title or link) still needs probing while one is playing.

## Licence

GPL-3.0-or-later. See [LICENSE](LICENSE).

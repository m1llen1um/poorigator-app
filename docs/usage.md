# Using poorigator

## What poorigator does

poorigator gives a ZSA Voyager and a Logitech ERGO M575 trackball some of what ZSA's Navigator
does for the Voyager, on Linux with Hyprland:

- **Rotation:** turns the M575's cursor movement to match the angle the trackball sits at, with
  two profiles ("Regular" and "Voyager mount") you switch by hand, or that follow the Voyager
  being plugged in or out (Automatic).
- **Mouse layer:** moving the ball switches the Voyager to your mouse layer and back once the ball
  stops. A key you hold keeps the layer on.
- **Ball scroll:** while you hold a scroll key on the Voyager, the ball scrolls instead of moving
  the cursor.

It has two parts: `poorigator daemon`, which runs in the background and owns the devices, and the
window (`poorigator`), which only talks to the daemon.

## Install on Arch from this repository

On Arch Linux (Omarchy included) the repository builds a package, `poorigator-git`, with the
binary, the systemd user unit, the M575 udev rule, the launcher entry and the icon. From the
repository's folder:

```sh
scripts/install-local.sh
```

It builds the committed `main` branch with `makepkg`, installs the package (pacman asks for your
sudo password), enables the daemon for your user and restarts it. Run it again after new commits
to upgrade: the package version carries the commit count, so pacman sees each one as newer.
Uncommitted changes are not built. Remove it with `sudo pacman -R poorigator-git`.

After the first install, switch the M575 off and on once so the udev rule applies. The Voyager
needs ZSA's own udev rule (package `zsa-udev`, or see step 3 below).

## Install from a release

A release has a tarball for Linux x86_64 with the built binary and the `packaging/` files, so you
do not need Rust. The binary needs WebKitGTK 4.1 (`webkit2gtk-4.1` on Arch, `libwebkit2gtk-4.1-0`
on Debian and Ubuntu), the daemon too, as it is the same binary. Download
`poorigator-<version>-x86_64-unknown-linux-gnu.tar.gz` from the
[releases](https://github.com/m1llen1um/poorigator-app/releases) page, unpack it, and run from the
unpacked folder:

```sh
sudo install -Dm755 poorigator -t /usr/local/bin/
sudo cp packaging/70-poorigator.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules && sudo udevadm trigger
install -Dm644 packaging/poorigator.service -t ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now poorigator
install -Dm644 packaging/poorigator.desktop -t ~/.local/share/applications/
install -Dm644 packaging/poorigator.svg -t ~/.local/share/icons/hicolor/scalable/apps/
```

Then switch the M575 off and on, and open the window: run `poorigator`, or pick it in the app
launcher. Two notes from "Install from source" below apply here too: the Voyager's own udev rule
(step 3) and `/dev/uinput` for scrolling. To upgrade, install the new binary the same way and run
`systemctl --user restart poorigator`.

## Install from source

You need Rust (`rustup`, stable), WebKitGTK 4.1 (`sudo pacman -S webkit2gtk-4.1`: the window
draws with it and the binary links it; Keymapp needs it too, so you may have it) and this
repository's folder. From that folder:

1. Build and install the binary into `~/.cargo/bin`:

   ```sh
   cargo install --path .
   ```

   If cargo cannot fetch the `zapp` dependency (for example because git rewrites GitHub links to
   SSH), run it as `CARGO_NET_GIT_FETCH_WITH_CLI=true cargo install --path .`.

2. Let your user read the M575. Its event node belongs to root, so poorigator ships a udev rule.
   Install it, then switch the M575 off and on:

   ```sh
   sudo cp packaging/70-poorigator.rules /etc/udev/rules.d/
   sudo udevadm control --reload-rules && sudo udevadm trigger
   ```

3. The Voyager needs ZSA's own udev rule, the same one Keymapp and flashing from the browser need.
   If you have flashed the Voyager from this machine you have it already; otherwise follow ZSA's
   Linux instructions (step "Create a udev rule file" on the Wally wiki, linked from
   <https://www.zsa.io/flash>).

4. Start the daemon now and at every login, as a systemd user service:

   ```sh
   systemctl --user link "$PWD/packaging/poorigator.service"
   systemctl --user enable --now poorigator
   journalctl --user -u poorigator -f        # the daemon's log, if you want to watch it
   ```

   After `cargo install` again, restart it with `systemctl --user restart poorigator`.

5. Optional, to find the window in the app launcher, with its icon:

   ```sh
   cp packaging/poorigator.desktop ~/.local/share/applications/
   install -Dm644 packaging/poorigator.svg -t ~/.local/share/icons/hicolor/scalable/apps/
   ```

6. Open the window: run `poorigator`, or pick it in the app launcher.

Scrolling also needs write access to `/dev/uinput` for your user (see "Scroll tab says it cannot
create its virtual device" below).

## Oryx setup, step by step

poorigator relies on stock Oryx features. Names in quotes are the ones Oryx and ZSA's docs use.

1. **Build a mouse layer.** Add a layer for mousing (Oryx fills a new layer with transparent
   keys, which do what the key does on the base layer). Put the mouse keys you want on it, for
   example left click, right click and middle click under your fingers, and mouse wheel keys if
   you like. ZSA suggests making the mouse layer the last (highest) layer, so a hold key reaches it
   from every layer.

2. **Add a hold key for the mouse layer.** On your base layer, click the key you want to hold
   while mousing. Click "when held", search the sidebar for "Layer", pick "MO" (Momentary) and
   choose the mouse layer. "when tapped" can keep what it types. Holding the key now turns the
   mouse layer on by itself, even without poorigator.

   At the same position on the mouse layer, leave what Oryx put there. Oryx keeps that position
   free on the layer an MO key leads to, so the key's release still takes you back. Leave the
   layout setting "Unblock TT/MO/LM in Destination Layer" (section "Holding") off.

3. **Add a scroll key that types nothing.** Pick a key you can hold while rolling the ball. On the
   base layer assign "None" to it (a key that does nothing), and leave that position transparent
   on the other layers. poorigator knows the key by its position, on every layer, so a key that
   typed a letter would type it each time you scroll.

4. **Compile and flash.** Click "Compile this layout", then flash it with Keymapp, from Chrome
   (or another Chromium browser), or with Zapp, as in ZSA's guide at <https://www.zsa.io/flash>.
   Keymapp can stay open (see "Oryx live training or Keymapp" below). Once the Voyager is back,
   the daemon finds it again.

## First run

Run `poorigator` (or pick it in the app launcher). Without a daemon the window shows a banner:
start it with `systemctl --user start poorigator`, and the banner goes away within a few seconds,
without reopening the window.

The status line at the bottom shows whether the M575 and the Voyager are connected (or why the
M575 is not read), the active rotation profile, with "(Automatic)" when the Voyager picks it, and
the Voyager's current layer.

Then tell poorigator about your Oryx setup:

1. In the Mouse layer tab, turn on the switch next to **Mouse layer**, type the mouse layer's
   number, counting from 0 in Oryx's order, and press Enter.
2. In the same tab, click **Pick** next to **Hold key**, then press your hold key on the Voyager.
   The tab shows its position, such as "column 0, row 5".
3. In the Scroll tab, click **Pick** next to **Scroll key**, then press your scroll key.
4. In the Rotation tab, click **Voyager mount**, drag the dial to the angle your M575 sits at on
   the mount, and click **Save to Voyager mount**.

Try it: roll the ball and the status line's layer changes to the mouse layer, then back about
650 ms after the ball stops. Hold the scroll key and roll: the page scrolls.

The window's class and app id are `poorigator`, for Hyprland window rules.

## The tabs

The window has four tabs, **Rotation**, **Mouse layer**, **Scroll** and **Settings**, in a dark or
a light theme.

### Rotation

The daemon turns the M575 through Hyprland at runtime; it never edits `~/.config/hypr/`. Every
start applies the "regular" profile, and after a Hyprland config reload (`hyprctl reload`) the
current angle is applied again. If Hyprland refuses the angle or cannot be reached, the tab says
why.

The tab has two parts, **Profile** and **Profile switching**.

**Profile** shows the M575 from above, turned clockwise by the angle in force, with an arrow marked
N on the ball: the arrow is the M575's front.

- **Active profile**, **Regular** or **Voyager mount**: each shows its saved angle; the active one
  is highlighted. Clicking one applies its angle.
- **The dial**: drag around the ball to turn it (or click a point on the ring). The cursor follows
  while you drag; nothing is saved yet.
- **Angle**: type degrees and press Enter (or click elsewhere) to turn it; the arrow keys step by
  one. Any whole number works; 400 is 40.
- **Save to <profile>**: stores the shown angle into the active profile.
- **Revert**: applies the active profile's saved angle again.

Save and Revert are enabled only while the shown angle differs from the saved one. An unsaved
angle stays in force, also after the window closes, until another profile is picked or the daemon
restarts. Between 160 and 220 degrees the tab warns that the scroll wheel turns the other way.

**Profile switching**, **Manual** or **Automatic** (`profiles.mode` in the settings file, Manual by
default). In Manual you switch the profiles by hand. In Automatic the Voyager picks them: when it
connects, "Voyager mount" applies at once, also right after a start with it plugged in; when it
goes away, "regular" applies once it has been gone for **Return to regular after** (shown only in
Automatic; `profiles.return_delay_ms`, 5 seconds by default), so a short drop or a replug changes
nothing. A flash takes about 14 seconds, longer than the default delay, so the mouse turns to
"regular" for a moment while you flash; a delay over 14 seconds keeps "Voyager mount" through it.
In Automatic the profile buttons still work: a profile you pick by hand holds until the next plug
or unplug, or the next start, and the status line says "(Automatic)". The M575 going to sleep and
waking changes nothing. Switching from Manual to Automatic applies the Voyager's profile at once;
switching back to Manual keeps the current one.

### Mouse layer

Moving the M575's ball switches the Voyager to your mouse layer, the way a Navigator does. Once
the ball has been still for the delay the daemon switches back to the layer you were on. If you
hold the hold key the layer stays while it is down, and after mousing it stays for the delay once
you let go.

- **Mouse layer**: the layer's number, counting from 0 in Oryx's order, and a switch. Off, the
  feature is idle. Turned on with no number yet, nothing is saved until you type one.
- **Hold key**: optional; without it the ball alone switches the layer. See "Picking a key" below.
- **Delay**: how long the layer stays after the ball stops (650 ms, the Navigator's default).
- **Threshold**: how far the ball must move, in its own counts along one axis within 100 ms,
  before the layer switches (10, as QMK's auto mouse layer). Raise it if a bump of the ball
  switches the layer.

A number is saved when you press Enter or leave its box; a value out of range puts the saved one
back. When the feature cannot work, the tab says why, for example "Idle: the mouse layer is not
picked." or "Idle: the M575 is found but not readable (udev rule installed?)."

**Picking a key.** The hold key and the scroll key show as "column C, row R" (the key's place on the
keyboard's matrix), or "None". Click **Pick**, and the tab says "Press the key on the Voyager":
the next key you press on the Voyager becomes the setting, saved at once and shown in every open
poorigator window. To cancel, click **Cancel** (the same button), press Esc, or switch to another
tab; the old key stays. **Clear** unsets the key. With the Voyager not connected, Pick is disabled
and the row says so.

### Scroll

While you hold the scroll key, rolling the M575's ball scrolls (up, down, left and right) instead
of moving the cursor; let go and the ball moves the cursor again. Clicks and the M575's own wheel
still work while the key is held. The scrolling follows the angle in force, so rolling the ball
"up" scrolls up in every rotation profile. Scrolling also counts as using the ball for the mouse
layer.

- **Scroll key**: picked as in "Picking a key" (Mouse layer above). Unset ("None"), the feature
  is idle.
- **Speed**: how far a roll scrolls (1 by default, from 0.01 to 100).

The scrolling comes from a virtual mouse the daemon creates at start, `poorigator-scroll` in
`hyprctl devices`. Hyprland's scroll settings apply to it like to any mouse, and a per-device
setting uses that name. The M575 is held only while the key is down: if the Voyager is unplugged,
or the daemon stops or crashes, while the key is down, the M575 moves the cursor again at once. A
button held when you let go of the scroll key is let go with it.

### Settings

- **Theme**: **Light** or **Dark** (dark by default). The choice is saved in the settings file and
  every open poorigator window follows at once. While the daemon is not running a window keeps the
  theme it has; one opened then starts dark.

## Settings file

`~/.config/poorigator/config.toml` (or under `$XDG_CONFIG_HOME`). The daemon writes it with the
defaults on its first start and reads it when it starts. The window saves your changes at once
(the comments in the first file are not kept). After editing the file by hand, restart the daemon
with `systemctl --user restart poorigator`. The active rotation profile is not saved: every start
is "regular" (in Automatic the Voyager then picks it).

| Setting | Default | What it is | In the window |
|---|---|---|---|
| `m575.hyprland_device` | `"ergo-m575-mouse"` | The M575's name in `hyprctl devices`, used to rotate it. Must not contain `"`, `\` or a newline. | |
| `m575.usb_id` | `"046d:b027"` | How the daemon finds the M575. A change takes effect after a restart. | |
| `profiles.mode` | `"manual"` | `"manual"`: profiles switched by hand. `"automatic"`: the Voyager plugged in picks "Voyager mount", gone picks "regular". | Rotation |
| `profiles.return_delay_ms` | `5000` | Automatic: how long the Voyager must be gone before "regular", in milliseconds, from 0 to 600000. | Rotation |
| `profiles.regular` | `0` | The "Regular" angle, whole degrees clockwise. | Rotation |
| `profiles.voyager_mount` | `0` | The "Voyager mount" angle. | Rotation |
| `mouse_layer.layer` | unset | The mouse layer's number, from 0. Unset, the mouse layer is idle. | Mouse layer |
| `mouse_layer.key` | unset | The hold key, `{ column = 0, row = 0 }`. | Mouse layer |
| `mouse_layer.delay_ms` | `650` | How long the layer stays after the ball stops, in milliseconds. | Mouse layer |
| `mouse_layer.threshold` | `10` | Ball counts along one axis within 100 ms before the layer switches. | Mouse layer |
| `scroll.key` | unset | The scroll key, `{ column = 0, row = 0 }`. Unset, scrolling is idle. | Scroll |
| `scroll.speed` | `1.0` | How far a roll scrolls, from 0.01 to 100. | Scroll |
| `appearance.theme` | `"dark"` | The window's theme, `"dark"` or `"light"`. | Settings |

If the file cannot be read, the daemon keeps it untouched, runs with the defaults and the window
shows "Settings file: ..." with the problem: fix the file, then restart the daemon.

Version 0.1 kept downloaded layouts in `~/.cache/poorigator/` (or under `$XDG_CACHE_HOME`).
Nothing uses that folder any more: remove it by hand if you like.

## Limits and troubleshooting

### The daemon is not running

The window says "The daemon is not running." Start it with `systemctl --user start poorigator`;
the window reconnects by itself. If it does not stay up, read its log with
`journalctl --user -u poorigator`. Only one daemon runs at a time: a second one (for example
`poorigator daemon` in a terminal while the service runs) exits with "another poorigator daemon is
already running".

### Devices

The daemon finds the M575 and the Voyager by itself, and picks them up again without a restart
when the M575 wakes from sleep (within about a second) or the Voyager is plugged in again.

- **M575 "found but not readable (udev rule installed?)"**: the udev rule from "Install from
  source" step 2 is missing. Install it, then switch the M575 off and on.
- **Voyager stays disconnected while plugged in**: the daemon's log
  (`journalctl --user -u poorigator`) says why it cannot open it. Usually ZSA's udev rule is
  missing (step 3).

### Oryx live training or Keymapp

Keymapp can stay open next to poorigator: the Voyager shares its link, and the daemon still gets
every key press and layer change (checked with Keymapp 2.2.1). Use Keymapp to see the layout.

Oryx's live training in the browser next to poorigator is not checked yet. If poorigator stops
seeing key presses or layer changes while it is open, close it, then restart the daemon
(`systemctl --user restart poorigator`) or unplug and plug in the Voyager.

### Scroll tab says it cannot create its virtual device

The daemon makes its virtual mouse through `/dev/uinput`, which your user must be able to write
(`getfacl /dev/uinput` shows it). Without it the ball never scrolls; everything else works.

### The scroll wheel turns the other way

Between 160 and 220 degrees libinput flips the M575's own scroll wheel, so it scrolls the other
way. This is libinput's rule, not poorigator's; the Rotation tab warns about it. Ball scrolling is
not affected.

### Mouse layer limits

- Switching back restores one layer. If two layers were on (a toggled layer under a held one),
  only the top one comes back.
- Pressing another layer key while on the mouse layer hands control back to you: the daemon does
  not switch back.
- When you release the hold key after mousing, the keyboard drops the layer for about 20 to 40 ms
  before the daemon puts it back, so a key pressed in that moment types from the layer below.
- When the daemon stops (`systemctl --user stop poorigator`, logging out, Ctrl+C) while it holds
  the mouse layer on, it switches back first, so the Voyager is left on its own layer. If you
  hold the hold key at that moment, the keyboard drops the layer when you let go.
- If the daemon crashes or is killed (`kill -9`), or loses its link to the Voyager, while the
  mouse layer is on, the Voyager stays on it: tap the hold key, or unplug and plug in the
  Voyager, to leave it.

### Scroll limits

A button pressed before the scroll key and let go while scrolling stays down until you click it
once more.

### Not yet tried on the real devices

These values are first guesses, not yet tuned on the M575 and the Voyager:

- **Threshold** (10): taken from QMK's auto mouse layer, whose counts are not the M575's. If a
  bump switches the layer, raise it in the Mouse layer tab; if a small move does not, lower it.
- **Scroll speed**: how far one count of the ball scrolls is a guess. Set **Speed** in the Scroll
  tab to what feels right.
- **Scroll direction**: ball up scrolls up and ball right scrolls right. If it feels reversed,
  this is not a setting yet.
- **The dial's sense**: the drawing turns clockwise, like Hyprland's rotation. If the arrow does
  not point the way the M575's front does at that angle, the drawing is wrong, not the rotation.
- **Oryx live training** next to poorigator: what happens is not yet known.

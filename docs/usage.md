# Using poorigator

Not written yet: poorigator is in early development.

## What poorigator does

## Install from source

For development, from the repository folder:

```sh
cargo install --path .                                          # puts poorigator in ~/.cargo/bin
systemctl --user link "$PWD/packaging/poorigator.service"
systemctl --user enable --now poorigator                        # starts now and at every login
journalctl --user -u poorigator -f                              # the daemon's log
```

`poorigator daemon` is the background part: it runs without the window and owns the devices.
Only one runs at a time; a second one exits with a message. After `cargo install` again, restart
it with `systemctl --user restart poorigator`.

## Settings file

`~/.config/poorigator/config.toml` (or under `$XDG_CONFIG_HOME`). The daemon writes it with the
defaults on first start. If the file cannot be read, the daemon keeps it untouched, runs with the
defaults and shows the problem in the window: fix the file, then restart the daemon. The active
rotation profile is not saved: every start is "regular".

## Oryx setup, step by step

## First run

Run `poorigator` (or pick it in the app launcher) to open the window. The window only talks to
the daemon; it never opens a device itself. Without a daemon it shows a banner: start it with
`systemctl --user start poorigator`, and the banner goes away within a few seconds, without
reopening the window.

The status bar at the bottom shows whether the M575 and the Voyager are connected, the active
rotation profile and the Voyager's current layer. The window's class and app id are
`poorigator`, for Hyprland window rules.

## The tabs

### Rotation

The daemon turns the M575 through Hyprland at runtime; it never edits `~/.config/hypr/`. Every
start applies the "regular" profile, and after a Hyprland config reload (`hyprctl reload`) the
current angle is applied again. `m575.hyprland_device` in the settings file is the M575's name in
`hyprctl devices`; it must not contain `"`, `\` or a newline. If Hyprland refuses the angle or
cannot be reached, the status says why.

The tab shows the M575 from above, turned clockwise by the angle in force, with an arrow marked N
on the ball. Drag around the ball, or type degrees in the Angle field and press Enter, to turn it:
the cursor follows while dragging, and nothing is saved yet. The "Regular" and "Voyager mount"
buttons show each profile's saved angle; the active one is highlighted, and clicking one applies
its angle. "Save to <profile>" stores the shown angle into the active profile, and "Revert" applies
its saved angle again. An unsaved angle stays in force, also after the window closes, until another
profile is picked or the daemon restarts. Between 160 and 220 degrees libinput turns the scroll
wheel the other way, and the tab says so.

### Mouse layer

Moving the M575's ball switches the Voyager to your mouse layer, the way a Navigator does. Once
the ball has been still for the delay (650 ms by default) the daemon switches back to the layer
you were on. If you hold the mouse layer's hold key (a stock Oryx "hold for layer" key) the layer
stays while it is down, and after mousing it stays for the delay once you let go.

Set it in the Mouse layer tab (or `[mouse_layer]` in the settings file), or pick the layer and the
hold key by clicking them in the Layout tab:

- **Mouse layer**: the layer's number, counting from 0. Unset, the feature is idle.
- **Hold key**: the key's column and row on the keyboard's matrix. Optional: without it the ball
  alone switches the layer. A Voyager key press shows its column and row in the daemon's `key`
  events (`nc -U "$XDG_RUNTIME_DIR/poorigator.sock"`).
- **Delay**: how long the layer stays after the ball stops.
- **Threshold**: how far the ball must move, in its own counts along one axis within 100 ms,
  before the layer switches (default 10, as QMK's auto mouse layer). Raise it if a bump of the
  ball switches the layer.

Limits: switching back restores one layer, so if two layers were on (a toggled layer under a held
one) only the top one comes back. Pressing another layer key while on the mouse layer hands
control back to you: the daemon does not switch back. When you release the hold key after mousing,
the keyboard drops the layer for about 20 to 40 ms before the daemon puts it back, so a key
pressed in that moment types from the layer below. If the daemon stops or crashes, or loses its
link to the Voyager, while the mouse layer is on, the Voyager stays on it: tap the hold key, or
unplug and plug in the Voyager, to leave it.

### Scroll

While you hold the scroll key on the Voyager, rolling the M575's ball scrolls (up, down, left and
right) instead of moving the cursor; let go and the ball moves the cursor again. Clicks and the
M575's own wheel still work while the key is held. The scrolling follows the angle in force, so
rolling the ball "up" scrolls up in every rotation profile. In Oryx, make the scroll key a key that
types nothing on its own: the daemon knows it by its position, not by what it types. Scrolling
also counts as using the ball for the mouse layer.

Set it in the Scroll tab (or `[scroll]` in the settings file):

- **Scroll key**: the key's column and row, found the same way as the mouse layer's hold key.
  Unset, the feature is idle.
- **Speed**: how far a roll scrolls (default 1, from 0.01 to 100).

The scrolling comes from a virtual mouse the daemon creates at start, `poorigator-scroll` in
`hyprctl devices`. Hyprland's scroll settings apply to it like to any mouse, and a per-device
setting uses that name. If it cannot be created, the tab says why.

The M575 is held only while the key is down. If the Voyager is unplugged, or the daemon stops or
crashes, while the key is down, the M575 moves the cursor again at once. A button held when you
let go of the scroll key is let go with it. Limit: a button pressed before the scroll key and let
go while scrolling stays down until you click it once more.

### Layout

The Voyager's layout as Oryx draws it: every key with its label and color, one tab per layer with
Oryx's layer titles. The window downloads the revision the Voyager reports from Oryx, without a
login, so the layout must be public in Oryx. Each revision is downloaded once and kept in
`~/.cache/poorigator/layouts/<layout id>/` (or under `$XDG_CACHE_HOME`). When Oryx cannot be
reached, the newest kept revision is shown with a note that it may be old. A layout Oryx does not
find, or a private one, shows "make it public in Oryx": do that, then click "Try again". Flashing a
new revision refreshes the view once the Voyager reports it.

The view follows the keyboard: it shows the layer the Voyager is on, and keys light up while held.
Clicking another layer tab shows that layer until the Voyager's layer changes again.

Picking, instead of typing numbers in the Mouse layer and Scroll tabs:

- **Use as mouse layer** makes the shown layer the mouse layer (`mouse_layer.layer`).
- **Pick mouse-layer key**, then a click on a key, makes it the mouse layer's hold key
  (`mouse_layer.key`).
- **Pick scroll key**, then a click on a key, sets `scroll.key`.

A click on the pick button again cancels it. The mouse layer's tab and the picked keys carry a
small badge: M for the mouse layer and its key, S for the scroll key. A key is picked by its
position, so its badge shows on every layer.

## Limits and troubleshooting

### Devices

The daemon finds the M575 (by `m575.usb_id` in the settings, `046d:b027`) and the Voyager by
itself, and picks them up again without a restart when the M575 wakes from sleep (within about a
second) or the Voyager is plugged in again. A change to `m575.usb_id` takes effect after a restart
of the daemon.

- **M575 "found but not readable (udev rule installed?)"**: its event node is root's. Install the
  rule shipped in `packaging/`, then switch the M575 off and on:

  ```sh
  sudo cp packaging/70-poorigator.rules /etc/udev/rules.d/
  sudo udevadm control --reload-rules && sudo udevadm trigger
  ```

- **Voyager stays disconnected while plugged in**: the daemon's log
  (`journalctl --user -u poorigator`) says why it cannot open it. Keymapp and Oryx need ZSA's own
  udev rule, and so does poorigator.

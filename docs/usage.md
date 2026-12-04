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

## The tabs

### Rotation

The daemon turns the M575 through Hyprland at runtime; it never edits `~/.config/hypr/`. Every
start applies the "regular" profile, and after a Hyprland config reload (`hyprctl reload`) the
current angle is applied again. `m575.hyprland_device` in the settings file is the M575's name in
`hyprctl devices`; it must not contain `"`, `\` or a newline. If Hyprland refuses the angle or
cannot be reached, the status says why.

### Mouse layer

### Scroll

### Layout

## Limits and troubleshooting

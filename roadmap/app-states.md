# App states

Not a feature of its own: knowing what poorigator does in every situation, and showing it.

## Problem

It is not clear how the app behaves as things around it change, and the window shows little of
it: a status line (M575 and Voyager connected or not, the rotation profile and whether it is
Automatic, the layer), the idle reasons on the Mouse layer and Scroll tabs, and a banner when the
daemon is not running.

The situations to understand:

- **Login:** the daemon starting by itself with the session.
- **The window:** opening and closing it while the daemon keeps running, and the other way round.
- **Devices:** the M575 or the Voyager connecting and disconnecting, in any order (switched off,
  asleep, unplugged, plugged in again).
- **Another mouse:** a device with another id or of another model. Today the daemon looks for
  one id (`m575.usb_id`, `046d:b027`) and the udev rule is written for that id only.

## Proposal

1. Go through each situation on the real devices and write down what happens and what should
   happen. Fix the cases where the two differ.
2. Describe the states in the guide.
3. Show the states in the window, so it tells you which one it is in and why.

## Open questions

- How should the window show the states: a richer status line, or a tab of its own?
- Which other mice count: other variants of the M575 only, or any trackball?

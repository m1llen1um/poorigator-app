# Scroll calibration

## Problem

On the real M575, ball scrolling feels very unnatural (first report on 0.1.0, with the hold key
and the scroll key down).

Today every ball count becomes 4 wheel units times **Speed**, where 120 units are one notch of a
mouse wheel. The 4 is a guess from an early experiment and was never tuned on the device. The
conversion is a straight line: no acceleration, both axes at once, the direction fixed (ball up
scrolls up). **Speed** is the only control.

## Proposal

Calibrate ball scrolling on the real M575 until it feels like a wheel or a touchpad: find what
makes it unnatural, fix the default, and add only the settings the tuning proves necessary.

## Open questions

- What exactly feels wrong: the speed, jumps, sideways drift while scrolling up and down, the
  direction, the lack of acceleration, or something in how the two keys are held?
- Is one better default enough, or does it need a calibration step in the Scroll tab?
- Should Hyprland's own scroll settings for the `poorigator-scroll` device do part of the work?

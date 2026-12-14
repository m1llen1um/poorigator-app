# Layer-aware scroll

## Problem

Ball scrolling needs a held key. On a layer used for reading or moving around (arrows, page keys),
holding one more key is extra work when the ball could simply scroll there.

## Proposal

Choose one or more Voyager layers in the app. While one of them is active, the ball scrolls
instead of moving the cursor, the same way the held scroll key makes it scroll. The daemon
already receives the keyboard's layer changes, so it reacts to them directly. This mirrors the
"Drag Scroll layers" setting of ZSA's Navigator.

## Open questions

- Pick the layers in the Scroll tab, as numbers the way the mouse layer is set, or by holding
  the layer on the Voyager while a "Pick" waits, like the scroll key?
- What wins when the mouse layer and a scroll layer are both involved?

# Better app icon

## Problem

The launcher icon (`packaging/poorigator.svg`: the M575 from above, turned, with a blue ball on a
warm tile) is a first draft and does not look good enough.

## Proposal

Draw a better icon and ship it in the same place, so the package, the release tarball and the
guide's install steps pick it up unchanged. The window's own icon, `icons/icon.png`, is rendered
from it (`rsvg-convert -w 128 -h 128 packaging/poorigator.svg -o icons/icon.png`).

## Open questions

- What should it show, and what is wrong with today's?
- Does it have to read well at 32 px, or is the launcher size enough?

# mDesk design: "Instrument"

Approved 2026-12-12. Mockups (private canvas): https://claude.ai/artifact/3j8zsYYzCCaqCKAbjzwajS

Tokens live in `apps/desktop/src/lib/tokens.css`. The app follows the OS light or dark setting.

## Rules
1. Home is the desk: devices on a dot grid, placed where they really sit.
2. Screens that touch share the mouse. A lit seam (signal color) means the link is active.
3. Act on devices: drop files on a tile, click the phone. Cmd+K for everything else.
4. One signal color (orange), used only for live state and the main action.
5. No sidebar and no toggle-row cards. On/off is the mono `Segmented` switch.
6. Labels and readouts are Geist Mono, uppercase, small. Body text is Geist.
7. Targets are at least 44 px. Reduced motion stops the seam pulse.

## Contrast (text on page background)
| Token | Dark | Light |
|---|---|---|
| text | 16.9:1 | 16.5:1 |
| muted | 7.5:1 | 5.7:1 |
| accent | 6.3:1 | 4.7:1 |
| ok | 12.4:1 | 4.9:1 |
| danger | 7.1:1 | 6.1:1 |
| on-accent on accent | 6.3:1 | 5.2:1 |

## Components (`apps/desktop/src/lib/ui/`)
- `Button`: primary, outline, quiet (a filled shape, so that it never looks like plain text), danger (red: it ends something, such as a
  pairing)
- `Segmented`: ON / OFF
- `DeviceTile`: a device on the desk

The command palette and the device side panel are built in the tasks that first need them (Tasks 6
and 8), when they have real commands and settings to show.

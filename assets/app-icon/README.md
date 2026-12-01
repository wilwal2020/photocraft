# PhotoCraft app icon

A **nine-tailed kitsune with a brow diamond**, seated and looking back over its shoulder: bold ink
line work on a white figure, on PhotoCraft's blue. It comes in two framings:

- **Full** (`photocraft.svg`): the whole fox with its nine tails fanned behind it. Used from 64 px
  up (Dock, app grids, the 1024 px render).
- **Close-up** (`photocraft-small.svg`): the head and chest filling the tile, the tails running off
  the right edge. Used at 48 px and below (taskbar, title bar, file lists), where the full figure
  turns into a busy white shape and a face still reads, and as the running window's icon on
  Windows and Linux, which the taskbar draws at that size.

## Palette

Exactly three flat colours:

| Colour | Hex | Used for |
|---|---|---|
| Ink | `#1e2634` | line work and contours |
| White | `#fffffe` | the figure |
| PhotoCraft blue | `#0064d9` | the full-bleed field |

## Geometry

A 512-unit tile (`viewBox="0 0 512 512"`), rounded square with `rx=112`, no border. Each SVG is
three layers: the field, the white figure (one path) and the ink (one even-odd path), so a
recolour is three hex values. The macOS renders pad the tile onto Apple's 824/1024 icon grid;
the Windows and Linux renders use the whole tile, as the other Crafting Apps do.

## Provenance

Made by the project owner (2026-12-01): the previous icon (the owner's own ArtCraft drawing) was
redrawn with an image model (Google's Nano Banana), edited by the owner (the close-up's crop, a
closed tail outline and one stray line removed), and vectorised (three-colour contour trace,
fitted Bezier curves). License: see `LICENSE.txt`.

## Files

- `photocraft.svg`: the full fox, canonical master; also the hicolor scalable icon.
- `photocraft-small.svg`: the close-up, for 48 px and below.
- `photocraft-small-256.png`: the close-up at 256 px, the window and taskbar icon on Windows and
  Linux (`apps/photocraft/src/app_icon.rs`).
- `photocraft-small-128.png`: the close-up at 128 px, for the title bar's brand mark (drawn at
  about 20 pt).
- `photocraft-1024.png`: 1024 px render on the macOS grid.
- `photocraft.icns`: macOS bundle icon (`CFBundleIconFile`); PNG entries, the close-up up to 32 px.
- `photocraft.ico`: Windows icon, 16–256 px (the close-up up to 48 px), embedded in the `.exe` by
  `apps/photocraft/build.rs`.
- `hicolor/<size>/apps/ai.storyteller.photocraft.png` (16–512; the close-up up to 48) and
  `hicolor/scalable/...svg`: Linux icon theme.
- `splash/`: the full icon in parts for the opening animation (`crates/ui-egui/src/splash.rs`):
  `tile-512.png` (the blue field) and the fox cut along its ink into `body-768.png` and five tail
  layers `tail<n>-768.png`, each covering the whole tile, so at rest they stack (tails bottom to
  top in the animation's order 8, 6, 2, 0, 7, then the body) into the full icon. The body keeps an
  even outline along its back; each tail also keeps the outline it shares with the body, hidden
  under it at rest. Cut once from the full icon's layers with a script (outside the repository);
  redo them if the full icon changes.

The app also sets the window icon and Wayland app ID at runtime (`apps/photocraft/src/app_icon.rs`,
`main.rs`). On Windows the taskbar shows the icon of the Start Menu shortcut that launches the
exe, so the MSI's `<Icon Id>` keeps the `.exe` extension (ICE50); `app_icon.rs` documents the
details and tests the `.ico` sizes and the WiX icon references.

## Regenerate

Replace `photocraft.svg` and `photocraft-small.svg`, then run `packaging/icons.sh`. It needs
`resvg`, plus `iconutil` on macOS; the `.ico` is packed by `cargo xtask ico`.

<p align="center">
  <a href="https://getartcraft.com/">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="docs/brand/artcraft-logo-white.svg">
      <img alt="ArtCraft" src="docs/brand/artcraft-logo.svg" width="200">
    </picture>
  </a>
</p>

<p align="center">
  <img src="assets/app-icon/hicolor/256x256/apps/ai.storyteller.photocraft.png" width="128" height="128" alt="PhotoCraft icon: an engraved nine-tailed fox on a blue tile">
</p>

<h1 align="center">PhotoCraft</h1>

<p align="center">
  <b>Image editing; an open-source, clean-room reimplementation of Adobe Photoshop, rebuilt in pure Rust.</b><br>
  Layers, masks, adjustment layers, layer styles, type, vectors, brushes and real PSD files,<br>
  in a native app written entirely in Rust. Open source, offline, and yours.
</p>

<p align="center">
  <img alt="100% Rust" src="https://img.shields.io/badge/100%25-Rust-b7410e?style=flat-square&logo=rust">
  <img alt="macOS · Windows · Linux · FreeBSD · Web" src="https://img.shields.io/badge/macOS%20%C2%B7%20Windows%20%C2%B7%20Linux%20%C2%B7%20FreeBSD%20%C2%B7%20Web-native-2f7bf5?style=flat-square">
  <img alt="License: MIT OR Apache-2.0" src="https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-3a3a3a?style=flat-square">
  <img alt="Status: early alpha" src="https://img.shields.io/badge/status-early%20alpha-d69e2e?style=flat-square">
  <br>
  <a href="https://sonarcloud.io/project/overview?id=storytold_photocraft"><img alt="Scanned by SonarCloud" src="https://img.shields.io/badge/Scanned_by-SonarCloud-4b9fd5?style=flat-square&logo=sonarqubecloud&logoColor=white"></a>
  <a href="https://coderabbit.ai"><img alt="Reviewed by CodeRabbit" src="https://img.shields.io/coderabbit/prs/github/storytold/photocraft?style=flat-square&label=Reviewed%20by%20CodeRabbit&logo=coderabbit"></a>
</p>

<p align="center">
  <a href="https://discord.gg/artcraft"><img alt="Join the ArtCraft community on Discord" src="https://img.shields.io/badge/Join%20us%20on%20Discord-5865F2?style=for-the-badge&logo=discord&logoColor=white" height="40"></a>
</p>

<p align="center">
  <a href="https://getartcraft.com/apps/photocraft"><b>PhotoCraft on getartcraft.com</b></a> ·
  <a href="https://getartcraft.com/">ArtCraft</a> ·
  <a href="https://getartcraft.com/apps">All Crafting Apps</a>
</p>

## About this fork

This is a personal fork of [storytold/photocraft](https://github.com/storytold/photocraft), based on
**PhotoCraft 0.23.0**. It makes PhotoCraft work the way Photoshop does for everyday painting and
manga colouring on Windows with a pen tablet, and adds a few tools of its own. Almost every change
comes from using it day to day next to Photoshop.

It is not affiliated with or reviewed by the PhotoCraft maintainers. Everything below the line
further down is the upstream README.

**On this page:** [1. New features](#1-new-features) ·
[2. Photoshop parity](#2-photoshop-parity) ·
[3. Performance and fixes](#3-performance-and-fixes) · [Branches](#branches)

### 1. New features

Things PhotoCraft didn't have and Photoshop doesn't do this way. Largest first.

#### AI Remove and Generative Fill

- **Four models in the Remove tool**, each with its own settings:
  - **LaMa**, local and fast, with Standard and High quality. It keeps screentones and grain, and
    matches the colour around the hole.
  - **Manga LaMa**, local and as fast, trained on manga and anime pages.
  - **OSOR**, local, about a second. It sees the object under the stroke and removes it,
    continuing the background behind it.
  - **Google's Nano Banana 2.1 and 3**, online. They use your own paid Google API key, kept in
    the system's credential store.
- **AI Remove** removes the selection, and **AI Outpaint** extends the picture into it.
- **Nano Banana's result** goes on its own layer, with a mask showing only your selection. You can
  paint the mask to reveal more of what the model drew.
- **Nano Banana options:**
  - **Close up** (sharper) or **Whole page** (more context).
  - **Creative**, which keeps everything the model drew around the selection.
  - Mask expand and feather.
- **Edit › Generative Fill** runs LaMa, Manga LaMa, OSOR, or Nano Banana with your prompt alone.
  - **Nano Banana 3 extras:** sharper fills, a new **object** on its own layer, and **only what
    changed** masked in after a whole-page edit.
  - It remembers all its settings, and the prompt box can be dragged taller from its bottom row.
- **Layer › Split into Layers** (Nano Banana 3) splits a picture into layers, each drawn whole, so
  they can be moved without leaving holes.
- **The prompt box** grows with long prompts, and a dropdown lists your last five.
- **A funds button** in the title bar shows your remaining AI credit, and each generation shows
  what it cost, in kroner.
- **The Remove tool** is always a hard brush that removes exactly what its preview shows.
- The model files aren't included.

#### Make Flat Colors

**Layer › Make Flat Colors** asks Nano Banana for the flats of a line-art page and builds them the
way a colourist works: one group per thing, each holding a Color Fill with its own mask, under the
line art.

- **Distinct colours** by default, so mistakes show; **Natural** colours for reference.
- **The shapes stay as generated:** smooth edges, every small part kept, colours unchanged.
- **Each flat reaches under the flats above that touch it,** so erasing an upper flat shows the
  one beneath instead of a hole.
- **A second look** by Nano Banana (optional, a few cents more) fixes parts it got wrong.
- **Keep All Flat Colors** on one hidden layer too, and it remembers its reach and colours.
- **Layer › Merge Flat Colors** joins the selected flats (groups or their Color Fill layers), or
  only the part inside a selection.

#### Lighting groups

**Layer › New Lighting** shades a flat-coloured drawing with a group of ordinary layers: shadows,
cast shadows (an arm on the body, the figure on the backdrop), creases, ambient occlusion, one
layer per light, rims and highlights. Change a setting and the layers are made again.

- **Suns, lamps, rim lights and ambient light**, each with its own colour and strength.
- **Aim the lights on the canvas:** a ring with the Move tool, or a shaded ball per light that you
  drag to aim, with rotation rings.
- **Maps:** parts from the flats, line art, roundness, and depth from a local Depth Anything model
  or from Nano Banana 3, with its surface-direction map for folds. The maps sit in a hidden group
  you can view and paint on.
- **Output layers** as Shading 2 and Lighting adjustments, or Solid Colors in Multiply and Color
  Dodge.
- **Make Layers** drops the settings and keeps the layers.
- **Layer › Generate Depth Map and Generate Occlusion Map** make those maps as their own layers.

#### Shading and Lighting adjustment layers

Paint shadows or light on a coloured page, and the layer picks the colours the way a painter
would: shadows shift hue and keep their richness instead of just going darker. It works on warm
skin and cool cloth at once.

- **Shading:** Chroma Retention, Self-bounce, Terminator band and Physical shadow colour.
- **Shading 2** works along the colour picker's axes: brightness down, saturation sideways.
- **Lighting:** Gloss, Metallic and Highlight Fade.
- **Curves:**
  - Saturation Curve.
  - An Advanced Curve you draw as the colour's path on the picker, which can go outside the box.
  - A Hue Curve.
  - Literal Curve, which gives every colour the same drawn shape.
- **Saved presets**, and both layers run on the GPU.

#### Line Weight and Line Thinning layers

Give flat, even line art the weight of inked lines, or take weight away, without touching the
line art itself. Both are in Layer › New Fill Layer, and both stay linked to their line art:
draw on the line art and they follow, live while you paint.

- **Line Weight** thickens lines where they meet and on the inside of curves, and keeps the tips
  as they are:
  - Joins thicken only into the corners between lines, without spikes at narrow joins.
  - Hatching, cross-hatching, tone dots and solid black are left alone.
  - An **outer outline** round whole shapes, with its own width, variation and sharp points.
  - Settings for join and curve weight, smoothing and how much is added at most.
- **Line Thinning** makes lines thinner, with the same analysis:
  - Thinner by a set amount, up to a percentage of the line's width.
  - **By line width:** thin lines can be left alone, with a curve for the lines in between.
  - **Tapered line ends** and heavier joins.
  - Line Weight works from the thinned lines.
- **Colour from the line art:** the weight takes the colour of the line it grows from, and paint
  clipped to the line art also colours the weight, so colouring part of the line art colours the
  whole line.
- **A second mask** sets how much each part of the page gets.
- **Presets**, built in and saved.
- **A link badge** in the Layers panel shows which line art, Line Weight and Line Thinning
  layers belong together.
- **Settings are kept in PSD files**, and come back when the PSD is opened here again.

#### Clean Greys adjustment layer

Takes flat greys and gradients out of a scanned manga page, leaving white paper and the line
art, in place of a Curves layer per grey.

- **Line Width**, **Intensity** and **Remove Dots** (specks and screentone).
- **Complete Clean** also removes grain, keeping only strokes and nearly black marks, with its own
  mask to use it on chosen areas only.
- **Solid black stays black**, even inked over a paper texture.
- **Auto** picks the settings from the page. It runs on the GPU.

#### Blur adjustment layer

A blur that leaves what its mask hides out of the blur, so a blurred background has no haze round
a masked-out character.

- **Types:** Gaussian, Lens, Motion, Spin, Zoom and Surface, with separate radii and Edge
  Threshold.
- **Fill Reach**, grain, linear light and Blur Transparency.
- **The second mask sets the blur amount,** with a Blur Curve and a Focal Distance, and **Make
  Depth Map** makes one with a local depth model.
- It runs on the GPU.

#### Fill tool, like Clip Studio Paint's

- **Smart Fill brush:** scribble roughly over a part, and it fills what you meant when you let go:
  - **Auto Close Gap** finds the gap size that closes the part you brushed over.
  - Brushing over a line beside a fill touches it up, filling under the line up to its middle.
  - The right button paints as a normal brush (or fills), and both buttons together fill.
  - It respects selections and the editing layer's own lines.
- **Fills on the press**, and keeps filling the areas you drag over.
- **Close Gap** as five buttons. Raising it never fills more.
- **Sub tools:** click, Enclose and Fill (lasso) and Paint Unfilled Area (brush).
- **Refer to** the editing layer, all layers, selected layers, a folder or reference layers.
- **Editing layer blocks the fill.** Lines you draw on the fill layer stop the fill, even at high
  tolerance.
- **Undo widens Close Gap**, so an undo and a re-click gets through a bigger gap.
- **Ignore Thin Lines**, so a fill runs under hatching and speed lines.
- **Built for scanned manga pages:** fills run through screentone dots, fill the pockets between
  hatching and the islands inside cross-hatching, and leave no specks past a line or seams where
  two fills meet. They also fill under grey lines and run to the tips of hatching strips.
- **Enclose and Fill and Paint Unfilled Area** finish their areas the way the Smart Fill brush
  does.
- **The Magic Wand** uses the same Refer options, and a drag keeps selecting, with or without
  Close Gap.
- **Smart Select,** the Magic Wand's second sub tool, selects what the Smart Fill brush would
  fill, with settings of its own.

#### Second masks, effect masks and Lock Selection

- **Second layer mask:** a second mask on any layer, multiplied with the first. It can be
  inverted, and Alt-click shows it on the canvas.
- **Effect masks:** a mask for one layer style, for example a stroke along only part of a layer.
  Alt-click shows it too.
- **Lock Selection:** the layer can't be picked from the canvas (⌘/Ctrl-click, Move tool, Ctrl+Space),
  but a click on its row still works.
- **All three survive a save through Photoshop.** They travel as hidden helper layers and document
  metadata, and come back when the PSD is opened here again.

#### Timelapse recorder

A port of the Photoshop Timelapse Recorder plug-in, sharing its recordings.

- **A dockable panel** with Record, Library and Settings.
- **Export** to MP4 (needs ffmpeg) or a JPEG sequence, with reference layers.
- **Title-bar buttons:** record, pause, export, reference layer and export progress.
- **It waits while you paint**, and saves the current frame before exporting.

#### New Actions options

The Actions panel itself is under [Photoshop parity](#actions-panel).

- **Continue on Error**, for a whole action or for one step.
- **Stop If Successful.**
- **Play once for each selected layer.**
- **Relative Layer Recording** ("2 layers down" instead of a name).
- **Any key**, with any modifiers, can play an action.
- **One Add Mask step** adds whichever mask is missing.

#### Topaz Gigapixel AI

- **File › Automate › Topaz Gigapixel AI** opens the image in Gigapixel and brings the result back.
- **One-click presets**, including a preset saved from your last upscale.
- **Run Two Presets**, one after the other or side by side, and saved pairs.

#### Ctrl+Space: Load Visible Pixels

- **Click a layer, a mask or the canvas** to select only what is actually visible there.
- **A canvas click** picks the layer that shows most at that spot.
- **Lock Selection layers** count as invisible.

#### Inherit Layer Properties

Hold Ctrl+Alt while dragging layer rows and drop them on another layer. It takes their opacity,
fill, blend mode, Blend If, layer style, smart filters and copies of the layers clipped to them.

#### Condensed Properties for adjustment layers

Choose which adjustment kinds get a condensed Properties panel. Mask Density and Feather move into
it, on one line, so the adjustment's settings stay in view while its mask is selected.

#### Custom theme editor and interaction effects

- **Custom theme:** Preferences › Interface › Custom Theme. Start from any theme, change its
  colours live, and keep colours that start out the same linked (unlink any one).
- **Interaction effects** (Preferences › Interface, off by default): smooth hover, press, click
  ripple, a sliding selection highlight, menu and dialog motion and more, each on or off. None
  on the canvas.
- **A new app icon** and a short opening animation on Home, which can be turned off.

#### Chromatic Aberration adjustment layer

Red/blue shift, softness and presets, on the CPU and the GPU.

#### Bleed filter

**Filter › Other › Bleed** grows print sheets outwards by a set number of millimetres, as Bleed
Maker does, with a live preview. Registration marks are left exactly as they were.

#### Smaller new features

- **Painting:**
  - **Brush size keys** have settings for the hold delay and repeat speed, and wait while a stroke
    is painted.
  - **Instant eyedropper:** Sample on Alt picks at once and flashes the colour.
  - **Shift-line preview** shows both edges of the stroke, so you see exactly what it covers.
  - **Turn Tip with View** (Brush options): the tip can stay upright on a rotated canvas.
  - **`[` and `]` resize a stroke** while it is being painted.
  - **Ctrl-Click Picks a Layer After Holding Ctrl** (Preferences › Tools): a quick Ctrl, as in
    Ctrl+Z, while painting no longer picks a layer.
  - **A pen button set to Z** zooms without painting, even when it comes just after the tip.
  - **Move Brushes Only Once Selected** (Preferences › Tools), so a pen can't drag brushes around
    by accident.
- **Saving:**
  - **Save As file types** (Preferences › File Handling): pick which types Save As offers, and
    their order.
  - **Save As on a saved file** can suggest another type, for example PNG after the first PSD
    save.
- **AI prompts:** up to 4,000 characters, and favourite prompts kept below the five recent ones.
- **Masks and colours:**
  - **Show Other Colors:** on a mask, the Color panel can also show the other colour pair.
  - **Brushing a Solid Color layer** goes to its mask automatically, with no rasterize prompt.
    Optionally, the colours then snap to black or white.
- **Select Blend If Pixels** (layer right-click menu, on layers with Blend If): selects the layer's
  pixels as its Blend If leaves them.
- **Prices in kroner** in the AI dialogs, and generation times learned from your own runs.
- **Move tool Pick From %:** how opaque a pixel must be to count for ⌘/Ctrl-click and Auto-Select.
- **Canvas and view:**
  - **Zooming out centres the canvas** when it fits, and you can still pan afterwards.
  - **C on a rotated view** resets the rotation.
- **Document tabs:** Show Less Detail.

### 2. Photoshop parity

Work that makes PhotoCraft look and behave the way Photoshop does. Largest first.

#### Camera Raw filter

- **Calibrated against Photoshop's Camera Raw 27.11:** tone, curves, colour mixer, vibrance, colour
  grading, white balance, calibration and vignette.
- **Presets tab** that reads your Photoshop presets and Favorites, including Adobe's creative
  profiles (Artistic, Modern).
- **Preview on the GPU**, at full resolution while you drag a slider.
- **Window:** it remembers its size, and has Photoshop's zoom and hand, and a compact panel.

#### Actions panel

- **Imports your whole Photoshop Actions palette** (`.psp`, `.atn`); 96 % of steps map.
- **Sets, recording rules and Insert:**
  - Sets, and Photoshop's recording rules, with Allow Tool Recording.
  - Insert Menu Item, Insert Stop and Insert Conditional.
  - Record Again, Playback Options and Button Mode.
- **Steps record layers by name, not internal id,** so actions work on other documents.
  - Color Range steps keep the sampled colours.
  - Saves keep the folder, not the file name.
- **A busy cursor** shows while an action runs.

#### Brushes panel and brush engine

- **Brushes panel:**
  - Groups and folders, multi-select, and drag between groups.
  - A tile-size slider, a group pinned above the list, and an always-visible scroll bar.
  - It remembers its layout after a restart.
- **Each painting tool remembers its own brush,** and brush and eraser presets stay with their
  tool.
- **Measured against Photoshop 2026:** Dual Brush, Texture, Wet Edges, spacing, scatter and
  preset sizes.
- **Direction-controlled brushes** follow the stroke smoothly. Initial Direction settles after the
  first few pixels.

#### Libraries panel

Like Photoshop's, but local. It keeps layers (with masks, effects and children), images, layer
styles and colours, ready to use in any document after a restart.

#### Grain adjustment layer

Photoshop 2026's Grain, matched to Photoshop's look. It round-trips through PSD.

#### Layers panel

- **Photoshop's look:** row sizes, smaller group rows, Layer Bounds thumbnails and folder icons.
  Groups with a mask get a taller row.
- **A glyph for each adjustment type**, and a mark for layers with Blend If.
- **Greyed-out eyes** for layers that can't show: in a hidden group, or clipped to a hidden base.
- **Blend mode lists** show every mode at once, in Photoshop's groups.
- **Masks:**
  - Drag a mask onto another layer to move it; hold Alt to copy it.
  - Clicking a disabled mask enables it.
- **Number fields:**
  - Opacity and Fill drag in whole percents.
  - Dragging past 0 % or 100 % starts back from there.
  - Blend If reacts on the press and shows a split handle as two halves.
- **Showing a layer** inside a hidden group shows the group.

#### New layers, copy and paste

- **New layers and fill layers:**
  - A new layer goes inside an open, selected group.
  - Adjustment and fill layers made on a clipped layer are clipped, unless it is the top of the
    chain.
  - Solid Color or a gradient on an empty layer takes its place.
- **Copy and paste:**
  - Making a mask from the selection deselects.
  - Paste with a mask targeted makes a new layer.
  - Copy takes the whole layer, with its mask.
- **⌘J with a selection** duplicates several layers, or a group, whole.
- **Merge Layers** matches what the canvas shows.
- **Layer styles** remember the last settings used.

#### Window and panels

- **Workspace:**
  - The status bar sits inside the document window.
  - The Tools panel docks between panel columns.
  - Window › Panel Icons toggles the icon rail.
- **Panels:** a panel strip drags by its empty part too, and the divider line shows only while
  dragging.
- **The same UI layout in every theme,** at Photoshop's heights. Pro themes use the Studio
  themes' rounded buttons, with a red cancel button.
- **Home screen** remembers Grid/List and can hide recent files.
- **Menus:** Alt no longer opens the menu bar (F10 does), and the update prompt is off at launch.

#### Gradients

- **Photoshop gradients keep their stops** when imported.
- **The gradient picker and the Gradient Map's editor** are laid out like Photoshop's, at its
  size.
- **Gradient presets:**
  - Select one or several gradients or groups, then delete them or export them as a `.grd`.
  - New groups, Rename Group and Move to Group.
  - Drag to reorder, and the arrow keys move the selection.
- **Gradient Editor:** a popup that closes on a click outside, with Import.
- **Photoshop-style Properties** for Gradient Fill and Gradient Map, with presets one click away.
- **Space while dragging** an end point moves the whole gradient.

#### Colours and masks

- **On a mask,** the tool colours are greys, and the eyedropper samples the mask.
- **The eyedropper** can sample anywhere on screen.
- **Alt/Ctrl+Delete** fills a Solid Color layer with the foreground or background colour.
- **The Color Picker, colour field and hue strip** pick on the press. The picker's field is
  Photoshop's size.
- **Curves:**
  - Photoshop's layout.
  - A guide line from a moved input slider.
  - The eyedropper cursor for Set Point.
- **Color Lookup** lists every LUT in its folder.

#### Selections and transform

- **Color Range:**
  - Remembers its colour and Selection Preview.
  - The preview is sharp, smooth while you drag Fuzziness, and works on a rotated canvas.
- **Transform Selection and Free Transform** grab a side anywhere along it.
- **Free Transform of several layers** in one box.
- **Masks on fill and adjustment layers** transform with a live preview of what they show.
- **Free Transform on a fill layer** moves the part its mask hides, as in Photoshop, and a Solid
  Color's mask previews exactly while you drag.

#### PDFs

- **PDFs show in the Open window**, and big print sheets (800 MB and more) import at full
  resolution with their transparency.
- **CMYK PDFs** open and place as CMYK, with their exact inks: pure black stays black ink only.

#### Canvas and cursors

- **Sharper canvas** when zoomed out.
- **Brush cursor outlines** as detailed as Photoshop's, traced for the tip's size on screen.
- **Selection autoscroll** shows a little of the pasteboard at an edge.
- **Photoshop's sampling ring**, and tool cursors drawn as real system cursors (different for Alt
  and Ctrl).

### 3. Performance and fixes

#### Performance

Biggest gains first.

- **Large PSDs fit in memory.** Idle tiles are kept compressed in RAM, so a 924 MB, 445-layer PSD
  that was refused now opens. Saving huge documents no longer runs out of memory.
- **Adjustment layers are live:**
  - Dragging Hue/Saturation went from 217 ms to 4.6 ms, and Curves from 231 ms to 6.3 ms.
  - Toggling visibility with Curves selected went from 590 ms to 16 ms.
  - Histograms are counted in the background.
- **Opening and saving:**
  - Opening a file went from 2.3 s to 0.6 s, and the first display from 3.0 s to 0.3 s.
  - PSD save went from 4.2 s to 2.2 s.
  - Launch is faster.
- **Smooth panning at 240 Hz:**
  - The Brushes panel no longer redraws off-screen brushes.
  - A gaming mouse's raw input no longer starves frames.
  - A document no longer stays stuck on CPU rendering.
- **Big selections:** the marching ants move as a texture when panning and rotating.
- **Brushes:** large brushes use every core, and plain strokes take a faster composite path.
- **Faster everyday operations:**
  - Fill tool clicks.
  - ⌘/Ctrl-click on channels, masks and thumbnails.
  - Ctrl+Space.
  - Merge Layers and the duplicate-and-merge action.
  - Gaussian Blur and the Camera Raw sliders.
- **GPU:**
  - Hard-edged gradients and Line Thinning are drawn on the GPU, so the canvas stays there.
  - A bigger layer budget.
  - A watch that warns when graphics memory runs short.
  - The compositor starts in about 5 s instead of 14 s with Microsoft's DXC compiler beside the
    exe.
  - Filter previews draw on the GPU canvas.
- **Redraw caches for big documents** (from upstream 0.24): the layers below and above the one you
  edit are kept, so repeated edits redraw less.
- **No more one-second freezes:**
  - Hiding, recolouring or moving a layer clipped to weighted line art went from up to 7.9 s to
    1–2 ms; the weight follows a moment later.
  - Ctrl-clicking a layer and marquee presses no longer take up to 1.1 s.
  - Releasing a moved selection and opening filter previews are quicker on big pages.
- **Merges:**
  - Merging Shading layers went from 1.4 s to 0.3 s.
  - Merge Flat Colors is about 3 times faster.
- **Lighting drags** and the Solid Color picker stay smooth on big pages.
- **The app log** records slow frames and what caused them, so slowdowns can be found from real
  use.

#### Reliability

- **GPU driver resets** save unsaved work to crash recovery and restart PhotoCraft instead of
  crashing.
- **Autosave** runs while the window is idle or minimized.
- **One alert,** not three, when a tool refuses a hidden layer.
- **Upstream fixes taken ahead of PhotoCraft 0.24,** among them a lost GPU device that no longer
  closes the app.

#### Notable fixes

- **Ctrl-click:**
  - It no longer selects layers clipped to a hidden base.
  - Faint mask leftovers no longer steal a Ctrl+Space click.
- **On a rotated canvas, the brush cursor is the brush's true size,** so the Shift line matches it.
- **Strokes are no longer jagged** when zoomed out: no screen-pixel staircase on slanted lines.
- **On a rotated view,** the brush tip turns with the cursor.
- **Fill acts like Fill** (not Opacity) on clipped layers.
- **Lighting** now visibly lifts bright colours.
- **Solid Color:**
  - Double-click opens it reliably, with a pen too.
  - Its mask transforms correctly.
  - A PSD fill layer no longer keeps a square after its mask is deleted.
- **Camera Raw:**
  - Smart filters survive a visibility toggle.
  - Creative profiles no longer dim bright colours.
  - A Camera Raw smart filter with a creative profile or Monochrome is kept in saved PSDs.
- **Brushes with Flip Jitter** and Angle Control Direction no longer lay dabs across the stroke.
- **LaMa Remove on a mask** fills the mask in place.
- **Magic Wand** no longer leaks outside lines.
- **The window:**
  - Reopens on the monitor it was on.
  - Follows the pen across screens with different scaling.
  - Lets an auto-hiding taskbar show.
- **A pen drag** no longer flicks panels.
- **Shading and Lighting presets** save.

### Branches

| Branch | Based on |
|---|---|
| `main` | PhotoCraft 0.23.0 (current; same as `photoshop-parity-0.23`) |
| `photoshop-parity-0.23` | PhotoCraft 0.23.0 |
| `photoshop-parity-0.18` | PhotoCraft 0.18.0 |
| `photoshop-parity-0.14` | PhotoCraft 0.14.0 |
| `photoshop-parity-0.12` | PhotoCraft 0.12.0 |
| `photoshop-parity-0.11` | PhotoCraft 0.11.1 |
| `photoshop-parity-0.10` | PhotoCraft 0.10.0 |
| `photoshop-parity` | PhotoCraft 0.9.0 |

---

<br>

<p align="center">
  <img src="docs/images/photocraft-demo.jpg" alt="PhotoCraft editing Hokusai's The Great Wave: a caption card with a drop shadow, Title and Credit type layers, Vibrance and Curves adjustment layers, and the Curves editor drawn over the image's histogram" width="100%">
  <br>
  <sub>A caption card with a drop shadow, live type, and Vibrance and Curves adjustment layers, with the Curves editor open.<br>
  <i>The Great Wave off Kanagawa</i>, Katsushika Hokusai, c. 1831</sub>
</p>

> [!NOTE]
> **ArtCraft is a community of artists from all walks of life.** Digital, generative, music,
> games &mdash; if you make things, you're one of us. **[Come say hi on Discord](https://discord.gg/artcraft).**

<p align="center">
  <a href="#features">Features</a> ·
  <a href="#everything-in-the-box">Everything in the box</a> ·
  <a href="#psd-without-compromise">PSD</a> ·
  <a href="#built-for-agents">Agents</a> ·
  <a href="#under-the-hood">Under the hood</a> ·
  <a href="#get-started">Get started</a> ·
  <a href="#downloads">Downloads</a> ·
  <a href="#the-crafting-apps">Crafting Apps</a> ·
  <a href="https://discord.gg/artcraft">Discord</a>
</p>

<br>

<table>
  <tr>
    <td width="25%" valign="top">
      <h3>🎛️ Familiar by design</h3>
      The menus, shortcuts, panels and tools are where your hands expect them, from ⌘J to ⇧⌘D. If you know Photoshop, you already know PhotoCraft.
    </td>
    <td width="25%" valign="top">
      <h3>⚡ Native and fast</h3>
      A GPU compositor on wgpu (Metal, Vulkan, DX12, WebGPU), copy-on-write tiles and multithreaded filters. No Electron, no web view, no waiting.
    </td>
    <td width="25%" valign="top">
      <h3>🗂️ Real PSD files</h3>
      Open, edit and save layered Photoshop documents. Re-saving keeps the render of 307 of the 309 psd-tools test files.
    </td>
    <td width="25%" valign="top">
      <h3>🤖 Agent-ready</h3>
      Every action is a command, so you can drive the same engine from the UI, the CLI, a JSON control channel or an MCP server.
    </td>
  </tr>
</table>

<br>

## Features

Every screenshot here is the real app at work on public-domain art, rendered offscreen through its control channel.

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/images/photocraft-adjustments.jpg" alt="Monet's Impression, Sunrise with Levels and Vibrance adjustment layers; the Levels editor and the Histogram panel with mean, standard deviation and median are open on the right" width="100%">
      <br>
      <sub>Levels and Vibrance adjustment layers, with the live Histogram panel.<br><i>Impression, Sunrise</i>, Claude Monet, 1872</sub>
      <h3>Edit without regret</h3>
      Adjustment layers keep every edit live. Stack Levels, Curves, Vibrance, Hue/Saturation and a dozen more, mask them to an area, reorder them, or turn them off, and your original pixels never change.
      <br><br>
      <b>16 adjustment layers</b> that also apply directly to pixels, including Curves with per-channel editing, Levels with a live histogram, Black &amp; White, Channel Mixer, Gradient Map, Photo Filter, Selective Color and Color Lookup (.cube, .3dl, .look). Plus Shadows/Highlights, Replace Color, Match Color, HDR Toning, Desaturate and Equalize.
    </td>
    <td width="50%" valign="top">
      <img src="docs/images/photocraft-layer-styles.jpg" alt="The Layer Style dialog editing an Outer Glow on the EARTHRISE type layer, with Stroke also enabled, over the Apollo 8 Earthrise photograph" width="100%">
      <br>
      <sub>Outer Glow and Stroke on a live type layer, in the Layer Style dialog.<br><i>Earthrise</i>, William Anders / NASA, 1968</sub>
      <h3>Styles that sell the shot</h3>
      Drop Shadow, Inner Shadow, Outer and Inner Glow, Bevel &amp; Emboss, Satin, Stroke, and Color, Gradient and Pattern Overlay, live on any layer, including type. Patterns come from a library (built-ins, Edit › Define Pattern, <code>.pat</code> import/export) and PSD <code>Patt</code> blocks.
      <br><br>
      Copy and paste styles between layers, hide all effects at once, and open styles straight from your PSDs, rendered to match Photoshop.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/images/photocraft-masks.jpg" alt="Vermeer's Girl with a Pearl Earring: an elliptical selection around the face, and a Hue/Saturation layer with an elliptical mask that turns everything outside the face gray" width="100%">
      <br>
      <sub>An elliptical selection becomes the mask of a Hue/Saturation layer, so only the face keeps its color.<br><i>Girl with a Pearl Earring</i>, Johannes Vermeer, c. 1665</sub>
      <h3>Selections that understand your image</h3>
      Marquees, lassos and the Magic Wand for precision; Quick Selection, Object Selection and Select Subject when you want the computer to do the tracing; Select and Mask to refine hair-fine edges.
      <br><br>
      Feather, expand, contract, smooth, grow, reselect. Turn any selection into a layer mask, a vector path or a shape. Smart selection runs on your machine, with no cloud and no account.
    </td>
    <td width="50%" valign="top">
      <img src="docs/images/photocraft-type.jpg" alt="Bierstadt's Among the Sierra Nevada with the headline SIERRA NEVADA being edited on the canvas in Georgia, a byline, and a paragraph caption; the Character and Paragraph controls are open" width="100%">
      <br>
      <sub>A headline edited in place, with a byline and a paragraph of body text.<br><i>Among the Sierra Nevada, California</i>, Albert Bierstadt, 1868</sub>
      <h3>Type that sets beautifully</h3>
      Point and paragraph text, edited right on the canvas, with full Character and Paragraph controls: font, weight, size, leading, tracking, alignment and colour. The <a href="docs/color-picker.md">full Type Color Picker</a> also supports screen sampling with a pixel loupe.
      <br><br>
      Type layers stay editable, take layer styles, and round-trip through PSD.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/images/photocraft-vector.jpg" alt="A lotus badge built from shape layers (Lotus, Water, Sun, Badge and Dotted Ring) over Monet's Water Lilies, with the lotus path's anchor points selected" width="100%">
      <br>
      <sub>A badge made of shape layers: a gradient-filled lotus, a star and a dotted ring.<br><i>Water Lilies</i>, Claude Monet, 1906</sub>
      <h3>Pixel-perfect vectors</h3>
      Rectangle, Ellipse, Triangle, Polygon, Line and the Pen, Freeform Pen and Curvature Pen tools, with resolution-independent shape layers, gradient fills, and dashed, aligned strokes.
      <br><br>
      Combine shapes (unite, subtract, intersect, exclude), keep paths in the Paths panel, use them as vector masks, or stroke and fill them. 116 of 116 shape layers in our PSD corpus match Photoshop's pixels.
    </td>
    <td width="50%" valign="top">
      <img src="docs/images/photocraft-filters.jpg" alt="The Twirl filter dialog at a 320 degree angle, previewing live inside an elliptical selection on Van Gogh's The Starry Night" width="100%">
      <br>
      <sub>Twirl previews live on the canvas, only inside the selection.<br><i>The Starry Night</i>, Vincent van Gogh, 1889</sub>
      <h3>See it before you commit</h3>
      Every filter dialog previews live on the canvas, through your selection. Blurs (Gaussian, Box, Motion, Radial, Surface, Smart, Lens, Shape, and the Blur Gallery: Tilt-Shift, Iris, Field, Spin, Path), sharpening, Reduce Noise, distortions (Twirl, Wave, Ripple, Displace, Shear, Zig Zag…), Pixelate, Stylize (Oil Paint, Wind, Extrude…), Render (Clouds, Fibers, Lens Flare, Lighting Effects) and more.
      <br><br>
      Run filters on a smart object and they stay editable: change, hide, reorder or mask them at any time.
      <br><br>
      Large-radius blurs use running-sum box passes across all cores: a radius-180 Gaussian on 3.6 MP takes under a second.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/images/photocraft-transform.jpg" alt="Free Transform handles around a rotated copy of Ansel Adams' The Tetons and the Snake River, with the History panel listing Open, Duplicate Layer, Free Transform and other steps" width="100%">
      <br>
      <sub>Free Transform on a rotated print, with every step listed in History.<br><i>The Tetons and the Snake River</i>, Ansel Adams, 1942</sub>
      <h3>Shape it any way you like</h3>
      Free Transform with scale, rotate, skew, distort and perspective; exact 90° and 180° rotations and flips; Transform Again. Layers, type, shapes, masks and selections all transform together.
      <br><br>
      Full history, Toggle Last State and the History Brush mean every step can be undone, even one brush stroke at a time.
    </td>
    <td width="50%" valign="top">
      <img src="docs/images/photocraft-export-light.jpg" alt="The Export As dialog in the light theme over Klimt's The Kiss: JPG at quality 90, scaled to 50 percent, with a preview and an estimated size of about 684K" width="100%">
      <br>
      <sub>Export As in the light theme, with a preview and a file-size estimate.<br><i>The Kiss</i>, Gustav Klimt, 1907–1908</sub>
      <h3>Ship it anywhere</h3>
      Export As with format, quality, transparency and scale, plus a preview and an instant file-size estimate. Quick Export to PNG in one click.
      <br><br>
      Choose a dark Pro theme, the airy Studio themes, or a Classic look.
    </td>
  </tr>
</table>

<br>

## Everything in the box

<table>
  <tr>
    <td width="33%" valign="top">
      <h4>🧰 70 tools</h4>
      Move · Artboard · Rectangular and Elliptical Marquee · Single Row Marquee · Single Column Marquee · Lasso · Polygonal Lasso · Magnetic Lasso · Object Selection · Quick Selection · Magic Wand · Crop · Perspective Crop · Slice · Slice Select · Frame · Eyedropper · Color Sampler · Ruler · Note · Count · Remove · Spot Healing Brush · Healing Brush · Patch · Content-Aware Move · Red Eye · Brush · Pencil · Mixer Brush · Color Replacement · Clone Stamp · Pattern Stamp · History Brush · Art History Brush · Eraser · Background Eraser · Magic Eraser · Gradient · Paint Bucket · Fill · Blur · Sharpen · Smudge · Dodge · Burn · Sponge · Pen · Freeform Pen · Curvature Pen · Add Anchor Point · Delete Anchor Point · Convert Point · Horizontal and Vertical Type · Horizontal and Vertical Type Mask · Path Selection · Direct Selection · Rectangle · Ellipse · Triangle · Polygon · Star · Line · Custom Shape · Hand · Rotate View · Zoom
    </td>
    <td width="33%" valign="top">
      <h4>🖌️ A real brush engine</h4>
      Shape Dynamics, Scattering, Texture, Dual Brush, Color Dynamics, Transfer, Brush Pose, Wet Edges, Build-up and Smoothing (including Pulled String), driven by pen pressure, tilt, rotation and direction. Brush presets, Define Brush from Selection, and deterministic, replayable strokes.
    </td>
    <td width="33%" valign="top">
      <h4>🗃️ Layers, done properly</h4>
      Groups, clipping masks, pixel and vector masks, fill layers (solid, gradient and pattern), adjustment layers, live smart objects with smart filters and lossless transforms and warps, multi-layer selection with align, distribute and link, alpha channels and Quick Mask, 27 Photoshop blend modes plus six Paint.NET variants, opacity and fill, locks, colour labels, a layer kind filter, merge, flatten, rasterize, Layer via Copy/Cut, Paste Into.
    </td>
  </tr>
  <tr>
    <td width="33%" valign="top">
      <h4>🎨 Any colour, any depth</h4>
      RGB, Grayscale, CMYK and Lab documents at 8, 16 and 32 bits per channel. Bit depth and colour model are runtime data, so every tool works at every depth.
      <br><br>
      Real ICC colour management in pure Rust: embedded profiles, Assign and Convert to Profile with all four rendering intents and black point compensation, soft proofing (⌘Y) and Gamut Warning (⇧⌘Y) on the GPU.
    </td>
    <td width="33%" valign="top">
      <h4>🗂️ Formats</h4>
      PSD and PSB, layered TIFF (Photoshop's layer data in the TIFF, read and written in either byte order), <a href="docs/pdn.md">Paint.NET PDN3 (read, with editable layers and all 14 blend modes)</a>, <a href="docs/ora.md">OpenRaster (read and write, with layers, groups and blend modes, for Krita, MyPaint and GIMP)</a>, <a href="docs/xcf.md">GIMP XCF (read, with layers, groups, masks, blend modes, channels and the selection)</a>, <a href="docs/kra.md">Krita .kra (read, with paint layers, groups, blend modes and transparency masks)</a>, SVG (opens as shape layers, places as a vector Smart Object), plus flat PNG, JPEG, TIFF, WebP (lossy and lossless), GIF, BMP, TGA, ICO, QOI, PNM, OpenEXR, Radiance HDR and FITS (astronomy images: 8/16-bit and 32-bit float, gray or RGB, header kept), and the native <code>.pcraft</code> format. Flat formats retain the depths they support: PNG keeps 8/16-bit samples, TIFF keeps 8/16-bit and 32-bit float samples, and OpenEXR keeps half/float samples; JPEG, WebP and the other 8-bit formats reduce higher-depth samples with an export warning. See the <a href="crates/codecs/README.md#capability-matrix-default-build">codec capability matrix</a> for each format. HEIC photos from iPhone and Mac are read-only (included in official builds; optional <code>--features heif</code> for source builds). AVIF is write-only with the optional <code>avif</code> build feature; AVIF decoding and JPEG XL are unavailable. Affinity documents (<code>.af</code>, <code>.afdesign</code>, <code>.afphoto</code>, <code>.afpub</code>) open natively, read only, with artboards, layers, vectors, text, images and masks; effects, adjustments and other unsupported parts are listed in a warning, and Affinity export is unavailable.
    </td>
    <td width="33%" valign="top">
      <h4>🪄 The everyday essentials</h4>
      Auto Tone, Contrast and Color · Equalize · Image and Canvas Size · Crop and Trim · Reveal All · Edit › Fill and Stroke · Copy Merged · Paste in Place · guides, rulers, grid and snapping · Actions record and replay · a command palette (⌘F).
    </td>
  </tr>
</table>

<br>

## PSD without compromise

PhotoCraft's PSD support is a standalone crate written from Adobe's public specification and tested against a corpus of real-world files.

- **Faithful round trips:** opening and re-saving a document renders the same for 307 of the 309 files in the psd-tools test set and 169 of 170 in our mixed ag-psd/psd-tools set (`crates/io/tests/it/corpus.rs`; fetch the psd-tools set with `cargo xtask corpus --psd-tools`), and anything we don't model yet (raw blocks, descriptors, extras) is carried over instead of being dropped. A re-saved file is not byte-identical to its source: PhotoCraft rewrites image resources, layer records and the composite. Only the standalone `photocraft-psd` crate, parsing and writing a file without the document model, reproduces every parseable corpus file byte for byte (`crates/psd/tests/it/corpus.rs`).
- **Pixels that match:** a composite oracle compares our render with Photoshop's own merged image, covering gradient interpolation (Classic, Perceptual and Linear), layer effects, shape strokes, clipping and fill opacity.
- **Large documents:** PSB, 16 and 32-bit files, and CMYK and Lab documents open natively.

## Built for agents

Every menu item, tool and dialog runs a command from one registry of 500+ commands. The UI, the CLI, the JSON control channel and the MCP server all call the same commands, so anything you can click, a script or an AI agent can do too.

```sh
# Headless: open, edit, save
photocraft-cli run wave.psd \
  --cmd filter.sharpen.smartSharpen     --params '{"amount":80}' \
  --cmd layer.newAdjustmentLayer.curves --params '{"points":[[0,0],[64,48],[192,212],[255,255]]}' \
  --out wave-final.png

# Apply one action list to a folder of images
photocraft-cli batch --actions grade.json --in ./raw --out ./graded

# Every subcommand explains itself
photocraft-cli batch --help

# Let an agent drive it over MCP (headless, or bridged to the running app)
photocraft-cli mcp
```

The desktop app also offers an authenticated, loopback-only control channel (`photocraft --control`) for inspecting UI state, driving tools with pointer events, and taking offscreen screenshots. Every image in this README was rendered that way. See [`docs/control-protocol.md`](docs/control-protocol.md).

## Under the hood

- **Engine first:** a pure-data document model and a command engine, with a thin egui UI on top. Layering is enforced at build time across 24 crates.
- **Two compositors:** a CPU compositor serves as the reference oracle, and a wgpu compositor puts the canvas on the GPU. They are tested against each other.
- **Copy-on-write tiles:** 256² sparse tiles make undo cheap and huge canvases light, and effect maps are cached per layer state.
- **Runs in the browser:** the whole engine and UI compile to WebAssembly.
- **Clean-room:** implemented from public specs and observed behaviour only. No proprietary code, shaders or assets.
- **Tested:** more than 1,700 tests, including PSD round trips, synthetic generators, compositor oracles and multi-depth checks.

## Get started

```sh
git clone https://github.com/storytold/photocraft
cd photocraft
cargo run --release -p photocraft -- image.psd   # the desktop app
cargo test --workspace                           # the test suite
```

Japanese fonts for the UI and Type tool come from [craft-fonts](https://github.com/storytold/craft-fonts), an optional build input (desktop release builds always include it). Without it PhotoCraft uses your system's CJK fonts:

```sh
git clone https://github.com/storytold/craft-fonts ../craft-fonts
CRAFT_FONTS_DIR="$PWD/../craft-fonts" cargo run --release -p photocraft
```

New contributors and AI agents: start with [`AGENTS.md`](AGENTS.md), then [`docs/`](docs/).

Installers for macOS, Windows, Linux, FreeBSD and the web are attached to each [GitHub release](https://github.com/storytold/photocraft/releases). On Linux you can pick an AppImage, a `.deb`, an `.rpm`, a tarball or a Flatpak bundle. The bundle needs the freedesktop runtime from [Flathub](https://flathub.org/setup), which `flatpak` offers to install along with it:

```sh
flatpak install --user photocraft-<version>-linux-x86_64.flatpak   # or -linux-aarch64
flatpak run ai.storyteller.photocraft
```

The Flatpak prints through the host's CUPS socket (File › Print talks IPP to it directly, no `lp` needed); without CUPS, or without a printer, File › Print opens the system print dialog through the print portal. See [printing](docs/printing.md).

The AppImage needs no install: the first run registers its launcher icon and menu entry in `~/.local/share` so the dock shows PhotoCraft's icon on Wayland. Set `PHOTOCRAFT_NO_DESKTOP_INTEGRATION=1` to skip that, and see [`docs/releasing.md`](docs/releasing.md) › Linux to undo it.

To use the bundled CLI, run `./photocraft-<version>-linux-x86_64.AppImage --cli --help`, or `--cli mcp` to start the MCP server on stdio. CLI launches skip desktop integration. A symlink named `photocraft-cli` also selects the CLI; see [`docs/development.md`](docs/development.md#headless-cli).

On a Wayland session, files dropped on the window don't open yet: winit 0.30, the windowing library under egui, has no Wayland drag and drop (#386). Use File › Open, or copy the image in your file manager and paste it with Ctrl+V. To drag and drop, start PhotoCraft under XWayland: `WAYLAND_DISPLAY= photocraft`, `WAYLAND_DISPLAY= ./photocraft-<version>-linux-x86_64.AppImage`, or `flatpak run --nosocket=wayland --socket=x11 ai.storyteller.photocraft`. On Wayland, PhotoCraft shows the command for your install in a notice until you dismiss it. Preferences › Performance › Linux display server = X11 does the same on every launch. With a fractional display scale (125%, 150%, 175%) an XWayland window is drawn at a lower resolution and enlarged by the compositor, so the interface is blurred there; native Wayland stays sharp (#1072).

On macOS, the command-line tool comes as `photocraft-cli-<version>-macos-universal.zip`. The binary is signed with the same Developer ID as the app and notarized by Apple. A bare binary can't carry a stapled notarization ticket the way the DMG does, so the first time you run it macOS checks the notarization online. You can confirm it yourself:

```sh
ditto -x -k photocraft-cli-<version>-macos-universal.zip .
spctl --assess --type install -vv photocraft-cli-<version>-macos-universal/photocraft-cli
# ... accepted, source=Notarized Developer ID
```

On FreeBSD 14 (x86_64), the release has a tarball laid out like `/usr/local`. Install the runtime libraries, then unpack it there:

```sh
pkg install libxkbcommon wayland libX11 libXcursor libXrandr libXi libxcb mesa-libs vulkan-loader gtk3 fontconfig freetype2 alsa-lib
tar -xzf photocraft-<version>-freebsd-x86_64.tar.gz --strip-components 1 -C /usr/local
photocraft
```

Maintainers: [`docs/releasing.md`](docs/releasing.md) explains how releases are built, signed and published.

> [!IMPORTANT]
> **Status:** PhotoCraft is in early alpha, and we want to be straight about where it stands: much of Photoshop's feature surface exists in some form, but **it is not yet a Photoshop replacement for daily professional work**. The biggest gaps are AI/generative features, 15 missing tools, depth in typography and pro workflows, and plug-in compatibility. Every Photoshop menu item is wired to a command ([`docs/parity-checklist.md`](docs/parity-checklist.md)), but that measures wiring, not behaviour. The honest, dimension-by-dimension picture and where we're going next are in the [roadmap](ROADMAP.md) and [parity assessment](docs/target-app-parity.md). Expect rough edges, and please file issues (include your OS, document size, layer count and a screenshot). You can also tell us what broke on [Discord](https://discord.gg/artcraft).

## Community packages

These installers are maintained by community members, not by the PhotoCraft team.

On Gentoo, the [::snakebyte overlay](https://github.com/switch87/snakebyte-overlay) packages the Linux release as `media-gfx/photocraft-bin`:

```sh
eselect repository add snakebyte git https://github.com/switch87/snakebyte-overlay.git
emaint sync -r snakebyte
echo 'media-gfx/photocraft-bin ~amd64' >> /etc/portage/package.accept_keywords/photocraft
emerge --ask media-gfx/photocraft-bin
```

## Documentation

Developer, architecture, automation, format, and security documentation is maintained in the [PhotoCraft documentation book](book/).

To self-host the browser version with Docker, see [Docker web hosting](packaging/web/README.md#docker).

## Security

Security architecture, threat modeling, parser hardening, fuzzing, and vulnerability reporting are covered in the [security documentation](book/src/security/) and the repository [security policy](SECURITY.md).

## Test corpora

PhotoCraft is tested against real files: our own Photoshop-authored oracle PSDs in
[photocraft-corpus](https://github.com/storytold/photocraft-corpus) plus the psd-tools, ag-psd and PngSuite sets, pinned and
sha256-verified. Fetch them with `cargo xtask corpus --all` and run the tests with
`cargo xtask test-corpus` (details in [docs/development.md](docs/development.md#test-corpora)).

## Downloads

**New to PhotoCraft?** Download it from the [PhotoCraft page on getartcraft.com](https://getartcraft.com/apps/photocraft). That's the easiest way to install it.

**Want a specific build or format?** On GitHub, the [latest release](https://github.com/storytold/photocraft/releases/latest) has every build listed below, and [all releases](https://github.com/storytold/photocraft/releases) have earlier versions and their notes. `<ver>` in the file names is the version number, and `SHA256SUMS.txt` lists a checksum for every file.

### Windows

| Build | Installer | Portable |
|---|---|---|
| x64 (64-bit Intel/AMD) | `photocraft-<ver>-windows-x64.msi` | `photocraft-<ver>-windows-x64-portable.zip` |
| arm64 (Snapdragon and other ARM PCs) | `photocraft-<ver>-windows-arm64.msi` | `photocraft-<ver>-windows-arm64-portable.zip` |
| x86 (32-bit) | `photocraft-<ver>-windows-x86.msi` | `photocraft-<ver>-windows-x86-portable.zip` |

Installers and executables are code-signed.

### macOS

| Build | File | Notes |
|---|---|---|
| App, universal (Apple silicon + Intel) | `photocraft-<ver>-macos-universal.dmg` | Signed and notarized |
| Command-line tool, universal | `photocraft-cli-<ver>-macos-universal.zip` | Signed and notarized |

### Linux

| Format | x86_64 | aarch64 (ARM64) | Notes |
|---|---|---|---|
| AppImage | `photocraft-<ver>-linux-x86_64.AppImage` | `photocraft-<ver>-linux-aarch64.AppImage` | Runs anywhere; updates itself with [AppImageUpdate](https://github.com/AppImageCommunity/AppImageUpdate) (`.zsync` files) |
| Flatpak | `photocraft-<ver>-linux-x86_64.flatpak` | `photocraft-<ver>-linux-aarch64.flatpak` | Sandboxed; `flatpak install --user <file>` |
| Debian/Ubuntu | `photocraft-<ver>-linux-x86_64.deb` | `photocraft-<ver>-linux-aarch64.deb` | |
| Fedora/RHEL/openSUSE | `photocraft-<ver>-linux-x86_64.rpm` | `photocraft-<ver>-linux-aarch64.rpm` | |
| Tarball | `photocraft-<ver>-linux-x86_64.tar.gz` | `photocraft-<ver>-linux-aarch64.tar.gz` | Unpack anywhere |

RISC-V (riscv64): `photocraft-<ver>-linux-riscv64.tar.gz` only, built against Ubuntu 24.04 (needs glibc 2.39+).

### FreeBSD

| Build | File |
|---|---|
| x86_64 | `photocraft-<ver>-freebsd-x86_64.tar.gz` |

### Web (WebAssembly)

| Build | File | Notes |
|---|---|---|
| Static site | `photocraft-web-<ver>.zip` | Runs in a modern browser; host it on any static server |

## The Crafting Apps

PhotoCraft is one of the **Crafting Apps**: free, open-source creative tools from the
[ArtCraft](https://getartcraft.com/) team, each written from scratch in Rust and each able to
stand on its own.

| | App | What it's for | Code | Learn more |
|:-:|---|---|---|---|
| <img src="https://raw.githubusercontent.com/storytold/photocraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.photocraft.png" alt="" width="32" height="32"> | **PhotoCraft** | Image editing: layers, masks, type and real PSD files | [GitHub](https://github.com/storytold/photocraft) | [Website](https://getartcraft.com/apps/photocraft) |
| <img src="https://raw.githubusercontent.com/storytold/vectorcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.vectorcraft.png" alt="" width="32" height="32"> | **VectorCraft** | Vector illustration | [GitHub](https://github.com/storytold/vectorcraft) | [Website](https://getartcraft.com/apps/vectorcraft) |
| <img src="https://raw.githubusercontent.com/storytold/filmcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.filmcraft.png" alt="" width="32" height="32"> | **FilmCraft** | Video editing, color and sound | [GitHub](https://github.com/storytold/filmcraft) | [Website](https://getartcraft.com/apps/filmcraft) |
| <img src="https://raw.githubusercontent.com/storytold/lightcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.lightcraft.png" alt="" width="32" height="32"> | **LightCraft** | Photo library and raw development | [GitHub](https://github.com/storytold/lightcraft) | [Website](https://getartcraft.com/apps/lightcraft) |
| <img src="https://raw.githubusercontent.com/storytold/pdfcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.pdfcraft.png" alt="" width="32" height="32"> | **PdfCraft** | Reading, organizing and protecting PDFs | [GitHub](https://github.com/storytold/pdfcraft) | [Website](https://getartcraft.com/apps/pdfcraft) |
| <img src="https://raw.githubusercontent.com/storytold/effectcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.effectcraft.png" alt="" width="32" height="32"> | **EffectCraft** | Motion graphics and visual effects | [GitHub](https://github.com/storytold/effectcraft) | [Website](https://getartcraft.com/apps/effectcraft) |
| <img src="https://raw.githubusercontent.com/storytold/designcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.designcraft.png" alt="" width="32" height="32"> | **DesignCraft** | Page layout and publishing | [GitHub](https://github.com/storytold/designcraft) | [Website](https://getartcraft.com/apps/designcraft) |
| <img src="https://raw.githubusercontent.com/storytold/figcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.figcraft.png" alt="" width="32" height="32"> | **FigCraft** | Interface design and prototyping | [GitHub](https://github.com/storytold/figcraft) | [Website](https://getartcraft.com/apps/figcraft) |
| <img src="https://raw.githubusercontent.com/storytold/wordcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.wordcraft.png" alt="" width="32" height="32"> | **WordCraft** | Word processing and documents | [GitHub](https://github.com/storytold/wordcraft) | [Website](https://getartcraft.com/apps/wordcraft) |
| <img src="https://raw.githubusercontent.com/storytold/soundcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.soundcraft.png" alt="" width="32" height="32"> | **SoundCraft** | Audio recording and editing | [GitHub](https://github.com/storytold/soundcraft) | [Website](https://getartcraft.com/apps/soundcraft) |
| <img src="https://raw.githubusercontent.com/storytold/deckcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.deckcraft.png" alt="" width="32" height="32"> | **DeckCraft** | Presentations and slide decks | [GitHub](https://github.com/storytold/deckcraft) | [Website](https://getartcraft.com/apps/deckcraft) |
| <img src="https://raw.githubusercontent.com/storytold/cadcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.cadcraft.png" alt="" width="32" height="32"> | **CADCraft** | Computer-aided design | [GitHub](https://github.com/storytold/cadcraft) | [Website](https://getartcraft.com/apps/cadcraft) |
| <img src="https://raw.githubusercontent.com/storytold/gridcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.gridcraft.png" alt="" width="32" height="32"> | **GridCraft** | Spreadsheets and data | [GitHub](https://github.com/storytold/gridcraft) | [Website](https://getartcraft.com/apps/gridcraft) |
| <img src="https://raw.githubusercontent.com/storytold/texturecraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.texturecraft.png" alt="" width="32" height="32"> | **TextureCraft** | 3D texture painting | [GitHub](https://github.com/storytold/texturecraft) | [Website](https://getartcraft.com/apps/texturecraft) |
| <img src="https://raw.githubusercontent.com/storytold/craft-anything/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.craft-anything.png" alt="" width="32" height="32"> | **Craft Anything** | See how any software works, then build your own | [GitHub](https://github.com/storytold/craft-anything) | [Website](https://getartcraft.com/apps/craft-anything) |
| <img src="https://raw.githubusercontent.com/tangency-labs/solidcraft/main/assets/icons/app/linux/exports/hicolor/64x64/apps/io.tangencylabs.solidcraft.png" alt="" width="32" height="32"> | **SolidCraft** | Parametric 3D CAD by Tangency Labs (community app) | [GitHub](https://github.com/tangency-labs/solidcraft) | |

And [**ArtCraft**](https://getartcraft.com/) itself, our AI image and video studio for artists who want real control.

The Crafting Apps share the same conventions: clean-room and pure Rust, native on macOS, Windows and Linux, in the browser via WebAssembly, and fully drivable by agents.

<br>

<p align="center">
  <a href="https://discord.gg/artcraft"><img alt="Join the ArtCraft community on Discord" src="https://img.shields.io/badge/Join%20us%20on%20Discord-5865F2?style=for-the-badge&logo=discord&logoColor=white" height="40"></a>
</p>

<h3 align="center">Come make things with us</h3>

<p align="center">
  Our Discord is where artists of every kind hang out: people who paint, shoot, draw, cut film,
  set type, and people still figuring out what they like to make. Share what you're working on,
  ask for help, tell us what's broken, or tell us what you wish these tools could do.
  Whatever your medium and however long you've been at it, you're welcome here.
</p>

<p align="center">
  <a href="https://discord.gg/artcraft"><b>discord.gg/artcraft</b></a> ·
  <a href="https://getartcraft.com/">getartcraft.com</a> ·
  <a href="https://getartcraft.com/apps">The Crafting Apps</a> ·
  <a href="https://getartcraft.com/apps/photocraft">PhotoCraft</a>
</p>

---

## License and credits

PhotoCraft is dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
Copyright (c) 2026 ArtCraft Team and the PhotoCraft contributors. Required notices are in [NOTICE](NOTICE).

Bundled fonts, icons, images and other assets keep their own open licenses; each one is listed
with its author, source and license in [ATTRIBUTION.md](ATTRIBUTION.md).

Every artwork shown is in the public domain (Wikimedia Commons, NASA, U.S. National Archives); sources are listed in [`docs/images/SOURCES.md`](docs/images/SOURCES.md).

The ArtCraft name, wordmark and logos in [`docs/brand/`](docs/brand/) are trademarks of the
ArtCraft Team and are not covered by this license. They may be used only unmodified, and only as
part of this repository and PhotoCraft, under [`docs/brand/LICENSE-brand.txt`](docs/brand/LICENSE-brand.txt).
Forks and modified versions must remove them.

<sub>Adobe, Photoshop, Illustrator, Premiere Pro, Lightroom, Acrobat, After Effects and InDesign are trademarks or registered trademarks of Adobe Inc. in the United States and/or other countries. PhotoCraft is an independent, open-source project and is not affiliated with, sponsored by or endorsed by Adobe Inc.; these names are used only to describe the workflows it is compatible with.</sub>

<p align="center">
  <a href="https://getartcraft.com/"><img alt="ArtCraft" src="docs/brand/artcraft-mark.svg" width="28"></a><br>
  <sub>Made by the <a href="https://getartcraft.com/">ArtCraft</a> team and community.</sub>
</p>

## Star history

[![Star History Chart](https://api.star-history.com/svg?repos=storytold/photocraft&type=Date&legend=top-left)](https://www.star-history.com/?repos=storytold%2Fphotocraft&type=date&legend=top-left)

# The browser version

PCB Designer also runs in a web browser with WebGPU (a recent Chrome, Edge, Safari or
Firefox), at [fabmax.github.io/pcb-designer/app/](https://fabmax.github.io/pcb-designer/app/) (the latest release). It's
experimental: the desktop app comes first.

## What works

Schematic, PCB and part editing, libraries, design checks, Gerber, assembly and
schematic PDF export, KiCad import and export, and simulation, as on the desktop.

Simulation runs ngspice inside the browser, with its code models (POLY sources of
vendor op amp models, digital parts), a little slower than on the desktop.

Not in the browser (yet): the Chat panel, the MCP server for agents, the Git panel,
downloading KiCad's libraries (upload library folders instead, and add them under
**Settings → Libraries → More KiCad folders**), recovery copies after a crash, and Paste from the Edit menu
(Cmd/Ctrl+V works).

To import a KiCad project, drop its folder onto a folder in the **Files** panel (or
upload it), then **File → Import KiCad project…** and pick its `.kicad_pro`, or
double-click the `.kicad_pro` in the Files panel.

## Files

The browser has no access to your files. The app keeps its own in the browser's storage
for this site: projects in `/Projects`, settings in `/config`. They stay there across
visits, until the site's data is cleared in the browser.

- **Save** and **Open** work as on the desktop, in a file dialog of the app that shows
  that storage.
- The **Files** panel (in the left bar, under the Project panel; its button there hides it) shows that storage as a
  tree. Drag files or folders from your computer onto a folder in it to copy them there
  (onto the empty space below: the top level). Its context menu makes a **New folder…**,
  uploads **files** or a **folder** into a folder, **Downloads** a file or a folder (as
  a `.zip`), **Renames** and **Deletes**; on a project folder **Open project**, on a
  `.kicad_pro` **Import KiCad project** (double-clicking does the same). The buttons in
  its title make a folder or upload into the selected folder.
- **Upload…** in a file dialog (and in the Files panel) copies files from your computer into the folder shown. A
  `.zip` is unpacked: a downloaded project (a zip with the project folder in it) comes
  back as that folder. Nothing is replaced: a name in use gets a number (`Demo 2`).
- **Download** in a file dialog saves the selected file to your computer, or a folder
  as a `.zip`. To move a project to the desktop app, download its folder and unpack it.
- In the Project panel, **Download** (in the context menu of the project and of outputs)
  does the same; on the Gerber output it downloads the zip for the manufacturer.

The first visit opens the audio amplifier example, later ones the last project again.
`?example=led` (or `amp`) in the address opens an example instead. Leaving the page with unsaved changes asks first.

# PCB Designer

A schematic, PCB and part editor written in Rust (egui + wgpu). Schematic changes show up on
the board immediately, projects are folders of JSON files that diff well, and AI agents can
work on the open project through MCP while you watch (in the desktop app).

Try it in the browser, without installing: [fabmax.github.io/pcb-designer/app/](https://fabmax.github.io/pcb-designer/app/)
(experimental; needs WebGPU). The browser version has no chat, no MCP server for agents and no Git
panel; see [what it can do](docs/web.md).

- **Schematic:** hierarchical sheets, buses, labels and power ports, live ERC.
- **PCB:** push-and-shove routing, net classes, blind and buried vias, copper zones,
  keepouts, DRC.
- **Libraries:** a built-in library of generic parts, symbol, footprint and part editors,
  KiCad library and project import, KiCad project export.
- **Manufacturing:** Gerber X2, Excellon, job file, BOM and positions (JLCPCB, PCBWay), a
  Gerber viewer, schematic PDF.
- **Simulation:** ngspice with probes on the schematic, plots, measurements, a tuner and
  parameter sweeps.
- **Agents:** chat with Claude, Codex and others in the app, or use its MCP server in the desktop app or headless; every edit an agent makes can be
  undone.

![The audio amplifier example's schematic](docs/images/amplifier-schematic.png)

![Its routed two-layer board](docs/images/amplifier-board.png)

![The spectrum of its transient simulation: the 1 kHz input and the speaker output with its harmonics](docs/images/amplifier-spectrum.png)

The [audio amplifier example](docs/user-interface.md#example-projects) (`--example amp`):
schematic, board, and the spectrum of a 1 kHz sine through it.

## Documentation

Also as a website: [fabmax.github.io/pcb-designer](https://fabmax.github.io/pcb-designer/).

- [User interface and settings](docs/user-interface.md)
- [Schematic](docs/schematic.md)
- [PCB](docs/pcb.md)
- [Editing](docs/editing.md)
- [Design checks (ERC and DRC)](docs/checks.md)
- [Libraries and parts](docs/libraries.md)
- [Manufacturing files](docs/manufacturing.md)
- [Git](docs/git.md)
- [Simulation](docs/simulation.md)
- [KiCad import and export](docs/kicad.md)
- [Chat with an agent](docs/chat.md)
- [Agents (MCP)](docs/agents.md)
- [Command line](docs/command-line.md)
- [Development](docs/development.md)

## Install

Download the build for your system from the
[releases](https://github.com/fabmax/pcb-designer/releases): macOS (Apple Silicon),
Linux and Windows (x86_64).

- **macOS:** unzip and move `PCB Designer.app` to Applications. The app is only ad-hoc
  signed (not notarized), so macOS refuses to open it at first: open it once, then click
  **Open Anyway** in **System Settings → Privacy & Security** and confirm. (Right-click →
  Open no longer does this since macOS 15.) Or clear the download's quarantine flag with
  `xattr -dr com.apple.quarantine "PCB Designer.app"`.
- **Linux:** unpack `pcb-designer` from the archive and run it.
- **Windows:** unzip and run `pcb-designer.exe`.

[ngspice](https://ngspice.sourceforge.io/) comes with the app for simulation.

## Build from source

With a current stable [Rust](https://rustup.rs):

```sh
cargo run --release -p app                 # an empty project
cargo run --release -p app -- my-board     # open a project folder
cargo run --release -p app -- --demo       # the demo project
cargo run --release -p app -- --example amp  # a discrete audio amplifier
cargo test --workspace
```

On Linux, install the window system's development packages first. For simulation,
`scripts/build-ngspice.sh` builds the ngspice the app bundles; on macOS,
`scripts/bundle-macos.sh` builds the app bundle. See [Development](docs/development.md).

## License

PCB Designer is licensed under the [MIT License](LICENSE). Bundled third-party assets keep
their own licenses: [JetBrains Mono](https://www.jetbrains.com/lp/mono/) under the SIL Open
Font License 1.1 (`crates/render/fonts/OFL.txt`), [Ubuntu Bold](https://design.ubuntu.com/font) under the Ubuntu Font Licence
(`crates/app/fonts/UFL.txt`), [Tabler icons](https://tabler.io/icons)
under MIT (`crates/app/icons/tabler/LICENSE`), [ngspice](https://ngspice.sourceforge.io/)
under its own licenses (mainly BSD; its COPYING ships with it). KiCad's libraries, which the app can
download, are CC-BY-SA 4.0 with an exception for designs made with them.

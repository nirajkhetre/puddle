# puddle

**A liquid taskbar, tools drawer and desktop widgets for Windows 11. Native Rust, one 0.8 MB file.**

![The bar swells under the pointer, the drawer pours out of it, and a timer is dragged out and dropped back onto the bar](docs/media/demo.webp)

The bar, the drawer and the widgets are one material. They swell, pour into each other and pinch off like drops. They mirror your wallpaper and take their accent colour from it. When nothing is happening, nothing is drawn.

> **Status: early.** It works and its tests pass, but it has only been used on one PC (Windows 11 26H2, one screen). See [what's missing](#not-there-yet).

## What it does

![Widgets on the desktop: a liquid clock, music, volume, battery, load and a timer](docs/media/widgets.webp)

**Every tool has three sizes.** Clock, Music, Volume, Battery, Load and Timer live in the drawer. Drag one onto the desktop and it is a widget. Drop it on the bar and it is a small chip. Pull the chip up and it is a widget again.

**Values are levels.** A battery at 81% is a tank that is 81% full. It sloshes when you drag it.

**Find any app by typing.** Alt+Space, a few letters, Enter.

![The drawer, with tools on top and apps below](docs/media/drawer.webp)

**One drop, three shapes.** Rest on an app and its label grows into live previews of its windows. Right-click and the same drop becomes a menu.

![Live previews of an app's two windows, and the menu for the same app](docs/media/bubble.webp)

**It can replace the Windows taskbar, safely.** One switch in the drawer hides the real one. If puddle quits or crashes, a tiny guard process brings it back.

<details>
<summary>The motion, frame by frame</summary>

![A label pinching off the bar, the label at rest, and the drawer rising out of the first drop](docs/media/motion.webp)

</details>

## Run it

You need Windows 11 and [Rust](https://rustup.rs) with the MSVC toolchain. There is no download yet.

```powershell
git clone https://github.com/nirajkhetre/puddle
cd puddle
cargo build --release
.\target\release\puddle.exe
```

| Do this | To get |
| --- | --- |
| Alt+Space, or click the first drop | The drawer. Type to search, Enter to open, Esc to close |
| Drag a tool out of the drawer | A widget. On the desktop it stays there; dropped on a window it floats above it |
| Drop a widget on the bar | A chip. Drag a chip up to make it a widget again |
| Right-click a chip or widget | Remove it |
| Scroll on Volume or Timer | Change it |
| Click a running app | Focus it, minimise it, or go to its next window |
| Rest on a running app | Live previews. Click one to go there, or its x to close it |
| Right-click an app | New window, keep on bar or unpin, close |
| Middle-click an app | Open another window |
| **Hide the Windows taskbar** in the drawer | puddle takes over. The arrow on the bar brings the real one back for a few seconds |
| **Start with Windows** in the drawer | puddle opens when you sign in |
| **Quit** in the drawer | Everything goes back to how it was |

Settings are in `%APPDATA%\puddle\puddle.txt`. Problems are logged to `puddle.log` beside it.

If your taskbar ever goes missing, run `puddle.exe --restore`.

## What it costs

Measured on an i5-12450HX with an RTX 4050 and a 144 Hz screen:

| | |
| --- | --- |
| Nothing happening | 0% of a core |
| Pointer moving over the bar | 20–30% of one core, at 144 frames a second |
| Memory | about 98 MB |
| Launch to bar on screen | 0.5–1.3 s |

On battery, music no longer moves the water.

## Not there yet

- Dragging apps on the bar into a new order
- Its own tray icons (Windows has no official way to read them; the arrow shows the real taskbar instead)
- An installer
- A second monitor
- More tools: weather, notes, brightness, clipboard
- A settings screen: bar position, size, accent, other liquids

## Working on it

```powershell
cargo test --release           # search, motion, settings, and that it really goes still
.\target\release\puddle.exe --shots out    # every state as a PNG, without touching your screen
pwsh tests\bubble.ps1          # previews, menu, pinning, in the real app. Never touches your mouse
pwsh tests\live.ps1 -Guard     # the real app, start to finish. It moves your mouse and hides the taskbar for a few seconds
```

[docs/NOTES.md](docs/NOTES.md) explains how it is put together and which Windows surprises cost the most time.

## Licence

MIT. The font is [Anybody](https://github.com/Etcetera-Type-Co/Anybody), under the [SIL Open Font License](assets/OFL-Anybody.txt). The app icons in the pictures belong to their owners.

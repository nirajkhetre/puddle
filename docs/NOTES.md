# Notes

How puddle is put together, what Windows does that the documentation doesn't say, and where to pick up.

## The files

| File | What it holds |
| --- | --- |
| `src/liquid.hlsl` | One pixel shader that draws every liquid surface |
| `src/gfx.rs` | Direct3D for the liquid, Direct2D for text and icons, DirectComposition to put it on screen |
| `src/sys.rs` | Everything asked of Windows: windows, apps, icons, sound, battery, music, the real taskbar, the guard |
| `src/tools.rs` | The six tools, each with a chip, a tile and a card |
| `src/main.rs` | Layout, motion, input, the message loop, and the scripted pictures |
| `tests/live.ps1` | Drives the real app and checks it against Windows itself |
| `tests/bubble.ps1` | Previews, menu, pinning and Start with Windows, without touching the mouse |

The only dependency is the `windows` crate.

## How it works

**The liquid.** Each surface is a list of rounded boxes. The shader measures the distance to all of them and joins them with a smooth minimum, so nearby shapes neck, merge and snap apart without any special cases. The slope of that distance gives a bevel, which reflects the wallpaper and a thin-film rainbow.

**The wallpaper trick.** The bar's strip is reserved, so what sits behind it is nearly always the wallpaper. Reflecting the wallpaper file looks right and costs nothing; nothing on the screen is ever captured.

**The clock digits.** Text is drawn, blurred, and the blur is read back as distance. That is why the digits have the same bevel and can flow into the next minute.

**Motion.** Everything moves on springs. A spring that has arrived stops, and when all of them have stopped the app sleeps until Windows sends it a message. The `goes_still_after_a_touch` test holds it to that.

**One tall window.** The bar's window is as tall as the open drawer, but a window region limits it to the liquid, so clicks elsewhere reach the apps below. Only the drawn area grows when the drawer opens, which avoids flicker.

**The drop above the bar.** Label, previews and menu are one bubble that changes size (`Bubble` in `main.rs`). Clicks use the size it is heading for (`bubble_box`), and only the liquid takes its time getting there (`bubble_now`).

**Previews.** Windows draws them itself, live, through DWM thumbnails, so puddle never sees or copies another window's pixels. A thumbnail needs an ordinary window to land on, so each gets a small one that floats over the liquid and lets the mouse through. A minimised window has no picture, so its icon is shown.

**Pins.** They come from the Windows taskbar until the first change on puddle's own bar. From then on puddle keeps its own list (`pins=own` in the settings).

**Adding a tool.** Add it to `Tool` and `ALL` in `tools.rs`, then fill in its icon, value, level and click. The three sizes come from there.

## Windows surprises

- **Auto-hide can't be set.** Windows 11 26H2 ignores `ABM_SETSTATE`. Hiding `Shell_TrayWnd` and then setting the work area with `SPI_SETWORKAREA` works, but not while the PC is locked.
- **A dead app keeps its strip.** If an app that reserved screen space is killed, Windows doesn't free it. The guard process does.
- **Exiting can hang.** After everything was cleaned up, a normal exit took over 15 seconds while the graphics driver and system libraries unloaded. puddle ends itself with `TerminateProcess` instead.
- **Icons need a single-threaded apartment.** From any other thread, game shortcuts come back as blank pages.
- **`DWMWA_CLOAKED`, tool windows and owned windows** all have to be filtered, or the bar fills up with things nobody opened.

## Testing

`tests/bubble.ps1` opens two windows of its own and sends messages straight to the bar, which trusts them because of `PUDDLE_TEST=1`. **Icons move when something is pinned, so a test must never click a remembered position.** An early version did, and "Close window" landed on an unrelated app. It now clicks only after the log confirms whose menu or previews are open. Keep it that way.

Compile before running it. A build running at the same time can delay the bar by ten seconds.

`tests/live.ps1` moves the real pointer, so leave the mouse alone while it runs. Its drag positions assume a 1536 × 864 desktop (1920 × 1080 at 125%). Its "idle" figure only means something if the mouse stayed put.

`PUDDLE_TRACE=1` logs startup steps and frame timings. `PUDDLE_SOFT=1` draws without the graphics card; it is far slower and only useful for checking. `PUDDLE_HOME` moves the settings folder.

To redo the pictures, set `PUDDLE_WALL` to the full path of `docs\wallpaper.jpg`, then run `puddle --shots <folder>` and `puddle --film <folder>`. They use a fixed list of everyday apps, never what is open on the PC. The windows inside the preview picture are drawn samples, because real previews only exist on a real desktop.

## Where to pick up

1. Check the music ripples with a song playing, plugged in. The frame cap was added after the last full live run.
2. Check Show Desktop (Win+D) and full-screen games. Both are handled in code but untested.
3. Run `tests/live.ps1 -Guard` again: the drawer and the bar's click area changed when the bubble was added.
4. Then the list in the [README](../README.md#not-there-yet). Reordering apps and a second monitor would change daily use the most.

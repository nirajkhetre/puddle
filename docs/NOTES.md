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

The only dependency is the `windows` crate.

## How it works

**The liquid.** Each surface is a list of rounded boxes. The shader measures the distance to all of them and joins them with a smooth minimum, so nearby shapes neck, merge and snap apart without any special cases. The slope of that distance gives a bevel, which reflects the wallpaper and a thin-film rainbow.

**The wallpaper trick.** The bar's strip is reserved, so what sits behind it is nearly always the wallpaper. Reflecting the wallpaper file looks right and costs nothing; nothing on the screen is ever captured.

**The clock digits.** Text is drawn, blurred, and the blur is read back as distance. That is why the digits have the same bevel and can flow into the next minute.

**Motion.** Everything moves on springs. A spring that has arrived stops, and when all of them have stopped the app sleeps until Windows sends it a message. The `goes_still_after_a_touch` test holds it to that.

**One tall window.** The bar's window is as tall as the open drawer, but a window region limits it to the liquid, so clicks elsewhere reach the apps below. Only the drawn area grows when the drawer opens, which avoids flicker.

**Adding a tool.** Add it to `Tool` and `ALL` in `tools.rs`, then fill in its icon, value, level and click. The three sizes come from there.

## Windows surprises

- **Auto-hide can't be set.** Windows 11 26H2 ignores `ABM_SETSTATE`. Hiding `Shell_TrayWnd` and then setting the work area with `SPI_SETWORKAREA` works, but not while the PC is locked.
- **A dead app keeps its strip.** If an app that reserved screen space is killed, Windows doesn't free it. The guard process does.
- **Exiting can hang.** After everything was cleaned up, a normal exit took over 15 seconds while the graphics driver and system libraries unloaded. puddle ends itself with `TerminateProcess` instead.
- **Icons need a single-threaded apartment.** From any other thread, game shortcuts come back as blank pages.
- **`DWMWA_CLOAKED`, tool windows and owned windows** all have to be filtered, or the bar fills up with things nobody opened.

## Testing

`tests/live.ps1` moves the real pointer, so leave the mouse alone while it runs. Its drag positions assume a 1536 × 864 desktop (1920 × 1080 at 125%). Its "idle" figure only means something if the mouse stayed put.

`PUDDLE_TRACE=1` logs startup steps and frame timings. `PUDDLE_SOFT=1` draws without the graphics card; it is far slower and only useful for checking. `PUDDLE_HOME` moves the settings folder.

To redo the pictures, set `PUDDLE_WALL` to the full path of `docs\wallpaper.jpg`, then run `puddle --shots <folder>` and `puddle --film <folder>`. They use a fixed list of everyday apps, never what is open on the PC.

## Where to pick up

1. Check the music ripples with a song playing, plugged in. The frame cap was added after the last full live run.
2. Check Show Desktop (Win+D) and full-screen games. Both are handled in code but untested.
3. Then the list in the [README](../README.md#not-there-yet). Window previews and starting with Windows would change daily use the most.

# DOOM (Vim9 script, terminal Vim)

A frontend for the DOOM shareware episode that plays inside a terminal Vim.
`build.sh` fetches `jacobenget/doom.wasm`, checked against a fixed checksum, into the shared apps cache.
It converts the module to Vim9 script with dewasm, into `doom.vim`.
That file is 11 MB, ignored by Git, and regenerated on every build.
`main.vim` implements the module's ten host imports.
They cover console messages, save-game files, the game clock, and frame delivery.
`main.vim` also draws the framebuffer as 24-bit color half-blocks, with nothing outside Vim.

## Run

```sh
./run.sh
```

starts Vim with no user settings, and plays the game in its terminal.
It needs Vim 9.2 or newer; `$DEWASM_VIM` names another Vim to run.
`./run.sh --smoke` instead runs a headless self-check in `vim -es`.
It starts the game and ticks it 10 times.
It checks that the last frame has more than a few colors, and writes it to `screenshot.ppm`.
The file is binary P6, since Vim has no PNG encoder.

## Performance

**Measured ~1.7 ticks/sec headless on an Apple Silicon laptop, with Vim 9.2.**
DOOM's own tic rate is 35 Hz, so movement looks like a slideshow, not motion.
Vim compiles each `def` to its own byte code, and it has no JIT.
That is the same class as CPython's ~1.2-1.8 (`../python/`).
The game starts in about 3 seconds.

## Rendering

Each character cell shows two pixels, one above the other, through the upper half block `▀`.
The text color is the top pixel, and the background color is the bottom pixel.
The pixels come from DOOM's native 320x200, every other pixel of the 640x400 framebuffer.
They are fit to the Vim window, so Vim's own status line and command line stay below the game.
The status line shows the tick rate, and the command line the keys.
Only the cells that changed since the last frame are drawn again.
`echoraw` writes the escape codes to the terminal, past Vim's own screen.
Vim draws only the cells it believes changed, so the frame leaves the bottom two lines alone.
After a resize, `redraw!` clears the screen before the frame is drawn again in full.
The game loop runs from a timer of 0 seconds once Vim starts, and it holds Vim until `q`.

## Controls

The same as the other terminal frontends:

- Arrow keys: move / turn
- `f`: fire
- Space: use
- `,` / `.`: strafe left / right
- Tab: automap
- Escape / Enter / Backspace: menus
- Other letters and digits: taken at face value (`y` confirms, digits select weapons)
- `q` or Ctrl-C: quit Vim

A terminal reports key presses and key repeats, never a key release.
So a key counts as held until 400 ms pass without seeing it again, and then its release is sent.

Save games are written to `.savegame/`, ignored by Git, in this directory.

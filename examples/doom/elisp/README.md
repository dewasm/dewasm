# DOOM (Emacs Lisp, Emacs window)

A frontend for the DOOM shareware episode that plays in an Emacs buffer.
`build.sh` fetches `jacobenget/doom.wasm`, checked against a fixed checksum, into the shared apps cache.
It converts the module to Emacs Lisp with dewasm, into `doom.el`, and byte-compiles it to `doom.elc`.
Both files are ignored by Git and regenerated on every build.
`doom.el` is 7.6 MB, and it compiles in about 2 seconds.
`main.el` implements the module's ten host imports.
They cover console messages, save-game files, the game clock, and frame delivery.
`main.el` also draws the framebuffer as an image, with nothing outside Emacs.

## Run

```sh
./run.sh
```

opens a new Emacs window that plays the game in the buffer `*DOOM*`.
It needs Emacs 30 or newer, running in a window rather than a terminal.
`$EMACS` names another Emacs to run.
`./run.sh --smoke` instead runs a headless self-check in `emacs --batch`.
It starts the game and ticks it 10 times.
It checks that the last frame has more than a few colors, and writes it to `screenshot.ppm`.

In a running Emacs, load the two files and call the command instead:

```elisp
(add-to-list 'load-path "/path/to/examples/doom/elisp")
(require 'main)
(doom-play)
```

## Performance

**Measured ~4.5 ticks/sec in the window on an Apple Silicon laptop, with Emacs 31.1.**
DOOM's own tic rate is 35 Hz, so the game is playable but slow.
Each tick is byte code: this Emacs build has no native compilation.
The frame is DOOM's native 320x200, taken from every other pixel of the 640x400 framebuffer.
The image shows it at twice its size.
Building that image costs about 4 ms of each tick.

## Rendering

Each frame becomes a binary PPM, a format Emacs reads without any image library.
The buffer shows one image, and each tick replaces that image's data and flushes it.
So the image cache holds one frame, not one per tick.
A tick runs from a timer of 0 seconds, so Emacs reads keys between two ticks.

## Controls

The same as the terminal frontends:

- Arrow keys: move / turn
- `f`: fire
- Space: use
- `,` / `.`: strafe left / right
- Tab: automap
- Escape / Enter / Backspace: menus
- Other letters and digits: taken at face value (`y` confirms, digits select weapons)
- `q`: stop the game and kill its buffer

Emacs reports key presses and key repeats, never a key release.
So a key counts as held until 400 ms pass without seeing it again, and then its release is sent.

Save games are written to `.savegame/`, ignored by Git, in this directory.

vim9script
# Play the dewasm-converted DOOM in a terminal Vim.
#
# `build.sh` converts `jacobenget/doom.wasm` with dewasm into `doom.vim` beside this file.
# This script implements the ten host imports of that module.
# It draws each frame as 24-bit color half-blocks, written to the terminal with `echoraw`.
# `vim -S main.vim -- --smoke` with `-es` is the headless check instead.

import './doom.vim'

const SAVE_DIR = '.savegame'

# A terminal reports key presses and key repeats, never a key release.
# So a key counts as held until this many seconds pass without seeing it again.
const KEY_HOLD = 0.4

const UPPER_HALF_BLOCK = '▀'

var frame_off = -1
var frame_w = 0
var frame_h = 0
var start = reltime()
var smoke = index(v:argv, '--smoke') >= 0

def Mem(): blob
  return doom.Export('memory').data
enddef

def Text(off: number, n: number): string
  return n == 0 ? '' : join(blob2str(Mem()[off : off + n - 1]), "\n")
enddef

def SavePath(id: number): string
  return printf('%s/doomsav%d.dsg', SAVE_DIR, id)
enddef

def OnError(off: number, n: number)
  writefile(['doom: ' .. Text(off, n)], '/dev/stderr', 'a')
enddef

def OnInfo(off: number, n: number)
  if smoke
    writefile([Text(off, n)], '/dev/stdout', 'a')
  endif
enddef

def SizeOfSaveGame(id: number): number
  return max([getfsize(SavePath(id)), 0])
enddef

def ReadSaveGame(id: number, off: number): number
  if !filereadable(SavePath(id))
    return 0
  endif
  var data = readblob(SavePath(id))
  var m = Mem()
  if len(data) > 0
    m[off : off + len(data) - 1] = data
  endif
  return len(data)
enddef

def WriteSaveGame(id: number, off: number, n: number): number
  mkdir(SAVE_DIR, 'p')
  writefile(n == 0 ? 0z : Mem()[off : off + n - 1], SavePath(id), 'b')
  return n
enddef

# Backs the 35 Hz pacing of the game, so it is a real clock, not a stepped one.
def TimeInMilliseconds(): number
  return float2nr(reltimefloat(reltime(start)) * 1000.0)
enddef

def DrawFrame(off: number)
  frame_off = off
enddef

def OnGameInit(w: number, h: number)
  frame_w = w
  frame_h = h
enddef

# Leaving both WAD imports alone selects the shareware WAD inside the module.
def Ignore(...args: list<any>)
enddef

def StartGame()
  doom.Instantiate({
    console: {onErrorMessage: OnError, onInfoMessage: OnInfo},
    gameSaving: {
      sizeOfSaveGame: SizeOfSaveGame,
      readSaveGame: ReadSaveGame,
      writeSaveGame: WriteSaveGame,
    },
    runtimeControl: {timeInMilliseconds: TimeInMilliseconds},
    ui: {drawFrame: DrawFrame},
    loading: {onGameInit: OnGameInit, wadSizes: Ignore, readWads: Ignore},
  })
  start = reltime()
  doom.Invoke('initGame')
enddef

# --- Rendering ---------------------------------------------------------
#
# A character cell shows two pixels, one above the other, as the upper half block.
# Its text color is the top pixel, and its background color is the bottom pixel.
# The 640x400 framebuffer is DOOM's 320x200 scaled by 2, so pixels are read on that 320x200 grid.
# They are fit to the Vim window, so Vim's own status line and command line stay below it.

var prev: list<number> = []
var prev_w = 0
var prev_rows = 0

# The number of columns and rows to draw into, never more than the 320x200 grid.
def Fit(lw: number, lh: number): list<number>
  var avail = max([winheight(0), 1])
  var columns = winwidth(0)
  var width = max([min([columns, lw]), 1])
  var rows = max([width * lh / lw, 2]) / 2
  if rows > avail
    rows = avail
    width = max([min([rows * 2 * lw / lh, columns, lw]), 1])
  endif
  return [width, rows]
enddef

# The pixel at (X, Y) of the 320x200 grid as 0xRRGGBB; memory holds B, G, R, A.
def Pixel(m: blob, x: number, y: number): number
  var o = frame_off + (y * 2 * frame_w + x * 2) * 4
  return (m[o + 2] << 16) + (m[o + 1] << 8) + m[o]
enddef

def Sgr(code: number, rgb: number): string
  return printf("\e[%d;2;%d;%d;%dm", code, rgb >> 16, and(rgb >> 8, 255), and(rgb, 255))
enddef

# Draw the cells that changed since the last frame.
# Vim draws only the cells it believes changed, and it remembers where it left the cursor.
# So the frame clears the screen through `redraw!`, never by itself.
# It also ends with the cursor at the top left, where Vim leaves it after `redrawstatus`.
def Render()
  var m = Mem()
  var lw = frame_w / 2
  var lh = frame_h / 2
  var [width, rows] = Fit(lw, lh)
  var resized = width != prev_w || rows != prev_rows
  if resized
    redraw!
    ShowKeys()
  endif
  var cells: list<number> = []
  var out: list<string> = []
  for row in range(rows)
    var top = row * 2 * lh / (rows * 2)
    var bottom = (row * 2 + 1) * lh / (rows * 2)
    var col = 0
    var last_fg = -1
    var last_bg = -1
    var moved = false
    while col < width
      var x = col * lw / width
      var fg = Pixel(m, x, top)
      var bg = Pixel(m, x, bottom)
      var cell = (fg << 24) + bg
      var i = row * width + col
      cells->add(cell)
      if !resized && prev[i] == cell
        moved = false
        col += 1
        continue
      endif
      if !moved
        out->add(printf("\e[%d;%dH", row + 1, col + 1))
        moved = true
        last_fg = -1
        last_bg = -1
      endif
      if fg != last_fg
        out->add(Sgr(38, fg))
        last_fg = fg
      endif
      if bg != last_bg
        out->add(Sgr(48, bg))
        last_bg = bg
      endif
      out->add(UPPER_HALF_BLOCK)
      col += 1
    endwhile
    out->add("\e[0m")
  endfor
  out->add("\e[H")
  echoraw(join(out, ''))
  prev = cells
  prev_w = width
  prev_rows = rows
enddef

# --- Input -------------------------------------------------------------

var codes: dict<number> = {}
var held: dict<float> = {}

# The game's code of a key `getchar` returns, or -1.
def KeyCode(c: any): number
  if type(c) == v:t_string
    return c == "\<Up>" ? codes.KEY_UPARROW
      : c == "\<Down>" ? codes.KEY_DOWNARROW
      : c == "\<Left>" ? codes.KEY_LEFTARROW
      : c == "\<Right>" ? codes.KEY_RIGHTARROW
      : c == "\<BS>" ? codes.KEY_BACKSPACE
      : -1
  endif
  var ch = nr2char(c)
  return ch == ',' ? codes.KEY_STRAFE_L
    : ch == '.' ? codes.KEY_STRAFE_R
    : ch == 'f' ? codes.KEY_FIRE
    : ch == ' ' ? codes.KEY_USE
    : ch == "\t" ? codes.KEY_TAB
    : ch == "\e" ? codes.KEY_ESCAPE
    : ch == "\r" ? codes.KEY_ENTER
    : ch == "\x7f" ? codes.KEY_BACKSPACE
    : ch =~# '^[a-z0-9]$' ? c
    : -1
enddef

# Read every pending key; returns false when the player quits.
def ReadKeys(): bool
  var now = reltimefloat(reltime())
  while true
    var c = getchar(0)
    if type(c) == v:t_number && c == 0
      break
    endif
    if type(c) == v:t_number && nr2char(c) == 'q'
      return false
    endif
    var code = KeyCode(c)
    if code < 0
      continue
    endif
    if !has_key(held, string(code))
      doom.Invoke('reportKeyDown', code)
    endif
    held[string(code)] = now + KEY_HOLD
  endwhile
  for [code, until] in items(held)
    if now >= until
      doom.Invoke('reportKeyUp', str2nr(code))
      remove(held, code)
    endif
  endfor
  return true
enddef

const KEYS = 'arrows: move  f: fire  space: use  ,/.: strafe  tab: map  q: quit'

# The keys in the command line, cut to fit, since a longer message would wait for Enter.
def ShowKeys()
  echo strcharpart(KEYS, 0, &columns - 12)
enddef

# The status line names the game and the language it runs in, and the tick rate.
def ShowStatus(rate: float)
  &l:statusline = printf(' DOOM  doom.wasm as Vim9 script%%=%.1f ticks/s ', rate)
  redrawstatus
enddef

def Play()
  StartGame()
  for name in ['KEY_UPARROW', 'KEY_DOWNARROW', 'KEY_LEFTARROW', 'KEY_RIGHTARROW', 'KEY_FIRE',
      'KEY_USE', 'KEY_TAB', 'KEY_ESCAPE', 'KEY_ENTER', 'KEY_BACKSPACE', 'KEY_STRAFE_L',
      'KEY_STRAFE_R']
    codes[name] = doom.GlobalGet(name)
  endfor
  set laststatus=2 noshowmode noruler noshowcmd
  &fillchars = 'eob: '
  # Vim shows its cursor again after each redraw by sending `t_ve`; the game keeps it hidden.
  var cursor_visible = &t_ve
  &t_ve = ''
  echoraw("\e[?25l")
  ShowStatus(0.0)
  var ticks: list<float> = []
  try
    while ReadKeys()
      doom.Invoke('tickGame')
      ticks->add(reltimefloat(reltime()))
      if len(ticks) > 10
        ticks->remove(0)
      endif
      var rate = len(ticks) < 2 ? 0.0 : (len(ticks) - 1) / (ticks[-1] - ticks[0])
      if frame_off >= 0
        Render()
        ShowStatus(rate)
      endif
    endwhile
  catch /^Vim:Interrupt$/
  finally
    &t_ve = cursor_visible
    echoraw("\e[0m\e[?25h")
  endtry
  qall!
enddef

# --- The headless check --------------------------------------------------

# Start the game, tick it 10 times, and write the last frame to screenshot.ppm.
def Smoke()
  StartGame()
  var ticks = 10
  var t = reltime()
  for _ in range(ticks)
    doom.Invoke('tickGame')
  endfor
  var elapsed = reltimefloat(reltime(t))
  var lines = [printf('smoke: ran %d ticks in %.3fs, %.2f ticks/sec', ticks, elapsed,
    ticks / elapsed)]
  var code = 0
  if frame_off < 0
    lines->add('smoke: FAIL: the game drew no frame')
    code = 1
  else
    var m = Mem()
    var n = frame_w * frame_h
    var out = repeat(0z00, 3 * n)
    var seen: dict<bool> = {}
    for i in range(n)
      var p = frame_off + 4 * i
      out[3 * i] = m[p + 2]
      out[3 * i + 1] = m[p + 1]
      out[3 * i + 2] = m[p]
      if len(seen) < 256
        seen[string((m[p + 2] << 16) + (m[p + 1] << 8) + m[p])] = true
      endif
    endfor
    if len(seen) < 16
      lines->add(printf('smoke: FAIL: the frame has only %d colors', len(seen)))
      code = 1
    else
      writefile(str2blob(['P6', frame_w .. ' ' .. frame_h, '255', '']) + out, 'screenshot.ppm', 'b')
      lines->add(printf('smoke: OK: %dx%d frame with %d colors, wrote screenshot.ppm',
        frame_w, frame_h, len(seen)))
    endif
  endif
  writefile(lines, '/dev/stdout', 'a')
  execute 'cquit ' .. code
enddef

if smoke
  Smoke()
else
  set shortmess+=I
  autocmd VimEnter * ++once timer_start(0, (_) => Play())
endif

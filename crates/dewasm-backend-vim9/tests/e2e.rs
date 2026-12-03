//! Vim9 script end-to-end suites: the shared library / WASI / apps case constants.
//! They come from `dewasm-test-helper` and run here against the Vim9 script backend.
//! This file holds ONLY these:
//!
//! - the [`BackendUnderTest`] implementation;
//! - named glue string constants;
//! - per-case macro calls.
//!
//! Which macros this file calls is the capability declaration.
//! A macro left uncalled carries a REASON comment.
//!
//! The bundled WASI has no file system: it is standard I/O, arguments, environment, and clocks.
//! So the `Fs` kind, the standalone `--dir` case, and the app cases that open a file are uncalled.
//!
//! A library case appends its glue to the converted script, so the glue is part of that script.
//! It reaches the script-local `mem`, `Instantiate`, and `Invoke` by their names.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use dewasm_backend::{Backend, Mode};
use dewasm_backend_vim9::{find_vim, Vim9Backend, VIM_ARGS};
use dewasm_test_helper::{BackendUnderTest, PtyCommand};

pub struct Vim9;

impl BackendUnderTest for Vim9 {
    fn name(&self) -> &'static str {
        "vim9"
    }

    fn backend(&self) -> &'static (dyn Backend + Sync) {
        &Vim9Backend
    }

    fn interpreter(&self) -> PathBuf {
        find_vim().expect("vim >= 9.1 not found on PATH: see docs/testing.md")
    }

    /// A script runs as `vim ... -S SCRIPT -- ARGS...`.
    /// The standalone main takes `ARGS` from after the `--` of `v:argv`, and ends in `cquit`.
    fn run_bytes(&self, source: &str, args: &[&str], stdin: &[u8]) -> Output {
        let path = dewasm_test_helper::write_temp_script(source, "vim");
        dewasm_test_helper::run_command_bytes(
            Command::new(self.interpreter())
                .args(VIM_ARGS)
                .arg(&path)
                .arg("--")
                .args(args),
            stdin,
        )
    }

    fn pty_command(&self, source: &str, args: &[&str]) -> PtyCommand {
        let script = dewasm_test_helper::write_temp_script(source, "vim");
        let mut argv: Vec<String> = VIM_ARGS.iter().map(|a| a.to_string()).collect();
        argv.push(script.to_string_lossy().into_owned());
        argv.push("--".to_string());
        argv.extend(args.iter().map(|a| a.to_string()));
        PtyCommand {
            program: self.interpreter(),
            args: argv,
            cwd: None,
        }
    }

    /// Write each `.wat` module of a multi-module case into `dir` as a library script.
    /// Return the `import` lines that bind them, with absolute paths.
    /// Every script carries its own runtime, and a table is a list shared by reference.
    /// So a shared runtime would change nothing, and `shared_runtime` is not read.
    fn compose_modules(
        &self,
        dir: &Path,
        modules: &[(&str, &str)],
        _shared_runtime: bool,
    ) -> String {
        let mut imports = Vec::new();
        for (wat, name) in modules {
            let name = name.to_lowercase();
            let path = dir.join(format!("{name}.vim"));
            let src = dewasm_test_helper::convert(
                &Vim9Backend,
                &dewasm_test_helper::examples_dir().join(wat),
                Mode::Library,
                &name,
            );
            std::fs::write(&path, src).unwrap();
            imports.push(format!("import '{}' as {name}", path.display()));
        }
        imports.join("\n")
    }

    fn run_in_dir(&self, dir: &Path, driver: &str) -> Output {
        let path = dir.join("driver.vim");
        std::fs::write(&path, format!("vim9script\n{SAY}{driver}\ncquit 0\n")).unwrap();
        dewasm_test_helper::run_command(
            Command::new(self.interpreter())
                .args(VIM_ARGS)
                .arg(&path)
                .current_dir(dir),
            "",
        )
    }
}

/// The line printer every glue uses.
const SAY: &str = r#"
def Say(line: string)
  writefile([line], '/dev/stdout', 'a')
enddef
"#;

// ---------------------------------------------------------------------
// Library-case glue.

/// `add.wat`: call the exported functions and print each result.
const VIM9_ADD_GLUE: &str = r#"Instantiate()
Say(string(Invoke('add', 2, 3)))
Say(string(Invoke('add', 4294967295, 1)))
Say(string(Invoke('fib', 10)))
cquit 0
"#;

/// The `fd_write` interception the three WASI import cases share.
/// It writes the bytes of the first I/O vector and stores their count.
const VIM9_FD_WRITE: &str = r#"
def Word(a: number): number
  return mem[a] + (mem[a + 1] << 8) + (mem[a + 2] << 16) + (mem[a + 3] << 24)
enddef

def MyFdWrite(fd: number, iovs: number, cnt: number, nwritten: number): number
  var p = Word(iovs)
  var n = Word(iovs + 4)
  writefile(mem[p : p + n - 1], '/dev/stdout', 'ab')
  mem[nwritten : nwritten + 3] = list2blob([and(n, 255), and(n >> 8, 255), 0, 0])
  return 0
enddef

def Run()
  try
    Invoke('_start')
  catch /^wasm exit: /
  endtry
enddef
"#;

/// The override/fallback glue: an explicit `fd_write` import wins.
/// `random_get` falls back to the bundled WASI.
const VIM9_OVERRIDE_GLUE: &str = r#"Instantiate({wasi_snapshot_preview1: {fd_write: MyFdWrite}})
Run()
cquit 0
"#;

/// The `custom_wasi_provider` glue: a provider function covers both imports.
/// The bundled WASI binds an instance's memory only when an import falls back to it.
/// So `Rt_wasi_mem` staying empty is the observable that it was never used.
const VIM9_CUSTOM_PROVIDER_GLUE: &str = r#"
def GlueProvider(name: string): any
  if name == 'fd_write'
    return MyFdWrite
  elseif name == 'random_get'
    return (...args: list<any>): number => 0
  endif
  return null
enddef
Instantiate({wasi_snapshot_preview1: GlueProvider})
Run()
Say('bundled wasi constructed: ' .. (len(Rt_wasi_mem) > 0 ? 'true' : 'false'))
cquit 0
"#;

/// The `partial_override_falls_back_to_bundled_wasi` glue: the override glue plus the same probe.
const VIM9_PARTIAL_OVERRIDE_GLUE: &str = r#"Instantiate({wasi_snapshot_preview1: {fd_write: MyFdWrite}})
Run()
Say('bundled wasi constructed: ' .. (len(Rt_wasi_mem) > 0 ? 'true' : 'false'))
cquit 0
"#;

/// The `wasi_stdio_capture` glue: `Rt_wasi_output` takes every write of the guest.
/// The glue collects them in a blob and prints it after the run.
const VIM9_STDIO_CAPTURE_GLUE: &str = r#"
var captured = 0z
def Capture(fd: number, data: blob)
  captured += data
enddef
Rt_wasi_output = Capture
Instantiate()
try
  Invoke('_start')
catch /^wasm exit: /
endtry
Rt_wasi_output = null
writefile(captured, '/dev/stdout', 'ab')
cquit 0
"#;

/// `SHARED_TABLE`'s driver: `shared_table_b.wat` imports the table under the module name `"a"`.
/// So the imports map `"a"` to the exporter's export function.
const VIM9_SHARED_TABLE_GLUE: &str = r#"tableexp.Instantiate()
tableimp.Instantiate({a: tableexp.Export})
Say(string(tableimp.Invoke('call0')))
"#;

/// Two library conversions imported into one Vim.
/// Each script defines its own runtime, so each holds a function `Rt_Trap` of its own.
/// `getscriptinfo` lists the functions a script defines.
/// The trap that follows is Alpha's own exception.
const VIM9_EMBEDDED_COEXIST_GLUE: &str = r#"alpha.Instantiate()
beta.Instantiate()
Say(string(alpha.Invoke('div', 7, 2)))
Say(string(beta.Invoke('div', 4294967289, 2)))
def Traps(name: string): list<string>
  var sid = getscriptinfo({name: '/' .. name .. '\.vim$'})[0].sid
  return getscriptinfo({sid: sid})[0].functions->filter((_, f) => f =~# '_Rt_Trap$')
enddef
var a = Traps('alpha')
var b = Traps('beta')
Say(len(a) == 1 && len(b) == 1 && a[0] != b[0] ? 'distinct-rt' : 'same-rt')
try
  alpha.Invoke('div', 1, 0)
catch /^wasm trap: /
  Say('trapped')
endtry
"#;

/// The DOOM glue: the ten imports, the synthetic clock, and the P6 dump of the frame.
/// Pixels are B,G,R,A in memory, and the dump reorders them to R,G,B.
/// `{ticks}`/`{clock_step}` filled by the runner.
const VIM9_DOOM_FRAME_GLUE: &str = r#"
var doom_ms = 0
var frame_off = 0
var frame_w = 0
var frame_h = 0
def Clock(): number
  doom_ms += {clock_step}
  return doom_ms
enddef
def DrawFrame(off: number)
  frame_off = off
enddef
def GameInit(w: number, h: number)
  frame_w = w
  frame_h = h
enddef
def Ignore(...args: list<any>)
enddef
def Zero(...args: list<any>): number
  return 0
enddef
def Frame(): blob
  var n = frame_w * frame_h
  var out = repeat(0z00, 3 * n)
  for i in range(n)
    var p = frame_off + 4 * i
    out[3 * i] = mem[p + 2]
    out[3 * i + 1] = mem[p + 1]
    out[3 * i + 2] = mem[p]
  endfor
  return str2blob(['P6', frame_w .. ' ' .. frame_h, '255', '']) + out
enddef
Instantiate({
  console: {onErrorMessage: Ignore, onInfoMessage: Ignore},
  gameSaving: {sizeOfSaveGame: Zero, readSaveGame: Zero, writeSaveGame: Zero},
  runtimeControl: {timeInMilliseconds: Clock},
  ui: {drawFrame: DrawFrame},
  loading: {onGameInit: GameInit, wadSizes: Ignore, readWads: Ignore},
})
Invoke('initGame')
for _ in range({ticks})
  Invoke('tickGame')
endfor
writefile(Frame(), '/dev/stdout', 'ab')
cquit 0
"#;

/// The NES glue: load the example ROM into `allocRom`'s buffer.
/// Then tick `{frames}` times, and dump the frame.
/// Each screen byte indexes `agnes`'s 64-entry palette, R,G,B,A in memory.
/// `{rom}` and `{frames}` filled by the runner.
const VIM9_NES_FRAME_GLUE: &str = r#"
def Frame(): blob
  var w = Invoke('frameWidth')
  var h = Invoke('frameHeight')
  var soff = Invoke('screenOffset')
  var poff = Invoke('paletteOffset')
  var n = w * h
  var out = repeat(0z00, 3 * n)
  for i in range(n)
    var c = poff + 4 * and(mem[soff + i], 63)
    out[3 * i] = mem[c]
    out[3 * i + 1] = mem[c + 1]
    out[3 * i + 2] = mem[c + 2]
  endfor
  return str2blob(['P6', w .. ' ' .. h, '255', '']) + out
enddef
Instantiate()
var rom_bytes = readblob('{rom}')
var rom_ptr = Invoke('allocRom', len(rom_bytes))
mem[rom_ptr : rom_ptr + len(rom_bytes) - 1] = rom_bytes
if Invoke('initGame') != 1
  throw 'initGame failed'
endif
for _ in range({frames})
  Invoke('tickGame')
endfor
writefile(Frame(), '/dev/stdout', 'ab')
cquit 0
"#;

dewasm_test_helper::library_add_e2e!(Vim9, &format!("{SAY}{VIM9_ADD_GLUE}"));
dewasm_test_helper::wasi_import_override_e2e!(
    Vim9,
    &format!("{SAY}{VIM9_FD_WRITE}{VIM9_OVERRIDE_GLUE}")
);
dewasm_test_helper::stdio_capture_e2e!(Vim9, VIM9_STDIO_CAPTURE_GLUE);
dewasm_test_helper::custom_wasi_provider_e2e!(
    Vim9,
    &format!("{SAY}{VIM9_FD_WRITE}{VIM9_CUSTOM_PROVIDER_GLUE}")
);
dewasm_test_helper::partial_override_e2e!(
    Vim9,
    &format!("{SAY}{VIM9_FD_WRITE}{VIM9_PARTIAL_OVERRIDE_GLUE}")
);

dewasm_test_helper::wasi_suite!(Vim9, Stdio);
dewasm_test_helper::wasi_suite!(Vim9, ArgsEnv);
// `wasi_suite!(Vim9, Poll)`: not called; the bundled WASI has no `poll_oneoff`.
// `wasi_suite!(Vim9, Fs, ...)`, `wasi_root_containment_e2e!`, and `standalone_dir_e2e!`:
// not called; the bundled WASI has no file system.
dewasm_test_helper::standalone_env_e2e!(Vim9);
// Vim keeps the frames of compiled functions on the heap, not on the C stack.
// The call wrapper raises `maxfuncdepth` above the 5000 guest frames.
dewasm_test_helper::deep_recursion_e2e!(Vim9);
dewasm_test_helper::folded_temp_reuse_e2e!(Vim9);
dewasm_test_helper::memory_operand_wrap_e2e!(Vim9);

dewasm_test_helper::cowsay_args_e2e!(Vim9);
dewasm_test_helper::cowsay_stdin_e2e!(Vim9);
dewasm_test_helper::gzip_e2e!(Vim9);
dewasm_test_helper::qjs_eval_e2e!(Vim9);
dewasm_test_helper::sqlite3_shell_e2e!(Vim9);
// The apps that open a file through WASI are not called, for the reason at `Fs` above.

dewasm_test_helper::doom_frame_e2e!(Vim9, VIM9_DOOM_FRAME_GLUE);
dewasm_test_helper::nes_frame_e2e!(Vim9, VIM9_NES_FRAME_GLUE);

dewasm_test_helper::shared_table_e2e!(Vim9, VIM9_SHARED_TABLE_GLUE);
dewasm_test_helper::embedded_coexist_e2e!(Vim9, VIM9_EMBEDDED_COEXIST_GLUE);

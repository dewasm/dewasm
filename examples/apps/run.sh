#!/usr/bin/env bash
# Convert a cached app with dewasm and run it in the chosen language.
#
#   `examples/apps/run.sh <language> <app> [args...]`
#
# A command app is converted with `--mode standalone`, and its arguments go to the program.
# A library app is converted with `--mode library`, and `drivers/<app>.<extension>` follows it.
# The driver calls the library and takes its input from the arguments.
# Run `./setup.sh` first: the apps come from `cache/`.
# The converted program and its build go to `out/<language>-<app>/`.
# `DEWASM` names a dewasm binary; without it, `cargo run --release` builds one.
# `DEWASM_BASH` names a Bash 5 for the `bash` language, as in the tests.
# `DEWASM_AWK` names the awk for the `awk` language, `mawk` without it.
# `DEWASM_JQ` names the jq for the `jq` language, as in the tests.

set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
root=$(cd "$here/../.." && pwd)
cache=$here/cache

usage() {
  cat >&2 <<'EOF'
usage: examples/apps/run.sh <language> <app> [args...]

Languages: ruby, python, perl, bash, go, java, codon, spinel, elisp, vim9, awk, jq
Command apps, whose arguments go to the program:
  cowsay, minigzip, mruby, qjs, rg, ruby, sqlite3, toywasm, wasm3
Library apps, whose arguments go to the driver:
  pcap <filter>                  compile a BPF filter, such as 'tcp port 80'
  tree-sitter <json>             print the parse tree of a JSON text
  perl <program>                 run a Perl program
  exiftool <image> [options...]  print the EXIF tags of an image
A library app runs in the languages that have its driver in drivers/.
EOF
  exit 2
}

[ $# -ge 2 ] || usage
lang=$1
app=$2
shift 2

case $app in
  cowsay | minigzip | mruby | qjs | rg | ruby | toywasm | wasm3) kind=command wasm=$app ;;
  sqlite3) kind=command wasm=sqlite3-shell ;;
  pcap) kind=library wasm=libpcap ;;
  tree-sitter) kind=library wasm=treesitter ;;
  perl | exiftool) kind=library wasm=zeroperl ;;
  *) usage ;;
esac

case $lang in
  ruby) ext=rb ;;
  python) ext=py ;;
  perl) ext=pl ;;
  bash) ext='sh' ;;
  go) ext=go ;;
  java) ext=java ;;
  codon) ext=codon ;;
  spinel) ext=rb ;;
  elisp) ext=el ;;
  vim9) ext=vim ;;
  awk) ext='awk' ;;
  jq) ext=jq ;;
  *) usage ;;
esac

[ -f "$cache/$wasm.wasm" ] || {
  echo "run.sh: $cache/$wasm.wasm is missing: run $here/setup.sh" >&2
  exit 1
}

# CRuby reads its standard library from `/usr`, which `setup.sh` unpacks into the cache.
if [ "$app" = ruby ]; then
  set -- --dir "$cache/ruby-lib/usr::/usr" "$@"
fi

# The ExifTool driver preopens the script's directory and the image's directory.
# Its other arguments go to `exiftool`, which reads the image under the guest path `/img`.
if [ "$app" = exiftool ]; then
  [ $# -ge 1 ] || usage
  image=$1
  shift
  set -- "$cache/exiftool-lib" "$(cd "$(dirname "$image")" && pwd)" "$@" "/img/$(basename "$image")"
fi

dewasm() {
  if [ -n "${DEWASM:-}" ]; then
    "$DEWASM" "$@"
  else
    cargo run -q --release --manifest-path "$root/Cargo.toml" -p dewasm -- "$@"
  fi
}

out=$here/out/$lang-$app
rm -rf "$out"
mkdir -p "$out"

# Java runs the class `Main`, which a standalone program and every Java driver declare.
if [ "$lang" = java ]; then
  program=$out/Main.java
else
  program=$out/$app.$ext
fi

if [ "$kind" = command ]; then
  dewasm "$cache/$wasm.wasm" --target "$lang" --mode standalone -o "$program"
else
  driver=$here/drivers/$app.$ext
  [ -f "$driver" ] || {
    echo "run.sh: $app has no $lang driver in $here/drivers" >&2
    exit 2
  }
  # The drivers name the module as the tests convert it.
  # That is snake case in Bash and awk, and Pascal case elsewhere.
  if [ "$lang" = bash ] || [ "$lang" = awk ]; then
    name=$wasm
  else
    name=$(printf '%s' "${wasm:0:1}" | tr '[:lower:]' '[:upper:]')${wasm:1}
  fi
  dewasm "$cache/$wasm.wasm" --target "$lang" --mode library --module-name "$name" -o "$program"
  cat "$driver" >>"$program"
fi

case $lang in
  ruby) exec ruby "$program" "$@" ;;
  python) exec python3 "$program" "$@" ;;
  perl) exec perl "$program" "$@" ;;
  bash) exec "${DEWASM_BASH:-bash}" "$program" "$@" ;;
  go)
    # A library is a package of its own, and the driver's `RunTest` runs from a `main` package.
    if [ "$kind" = library ]; then
      package=$(sed -n 's/^package //p' "$program" | head -n 1)
      mkdir -p "$out/$package"
      mv "$program" "$out/$package/$package.go"
      printf 'module apps\n\ngo 1.21\n' >"$out/go.mod"
      printf 'package main\n\nimport "apps/%s"\n\nfunc main() { %s.RunTest() }\n' \
        "$package" "$package" >"$out/main.go"
      (cd "$out" && go build -o prog .)
    else
      (cd "$out" && go build -o prog "$(basename "$program")")
    fi
    exec "$out/prog" "$@"
    ;;
  java)
    javac -d "$out/classes" "$program"
    exec java -cp "$out/classes" Main "$@"
    ;;
  codon)
    codon build -o "$out/prog" "$program"
    exec "$out/prog" "$@"
    ;;
  spinel)
    spinel --int-overflow=wrap "$program" -o "$out/prog"
    exec "$out/prog" "$@"
    ;;
  elisp) exec emacs --batch -Q -l "$program" -- "$@" ;;
  vim9) exec vim -N -u NONE -i NONE -n -X -es -S "$program" -- "$@" ;;
  awk) exec "${DEWASM_AWK:-mawk}" -f "$program" -- "$@" ;;
  jq) exec "${DEWASM_JQ:-jq}" -n -R -s -j -f "$program" --args -- "$@" ;;
esac

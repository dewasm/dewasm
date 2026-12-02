#!/usr/bin/env bash
# shellcheck source-path=SCRIPTDIR
# shellcheck source=common.sh

# `unkernel`: Linux as one wasm module, from its `npm` package (GPL-2.0).
# The `examples/unkernel` hosts boot it.
# Next to the module go its boot sections and the Alpine image of the same release.

source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

UNKERNEL_VERSION=0.3.0-261130-3ef745b
UNKERNEL_SHA256=5c1c7de2663a6ef5a66ac527c8e5eb6cbc2b815f0f5d8d08a0f6275dab77ee90
ALPINE_SHA256=b7f5c84d35dbcb999a8b59e57928fc3411e5f153d7cbf8422dd8efee60da15af
RELEASE_URL="https://github.com/pithings/unkernel/releases/download/v$UNKERNEL_VERSION"

fetch_app unkernel \
  "https://registry.npmjs.org/unkernel/-/unkernel-$UNKERNEL_VERSION.tgz" \
  "$UNKERNEL_SHA256" package/dist/unkernel.wasm

sections_stamp="cache/unkernel-sections.sha256"
if is_cached "$sections_stamp" "$UNKERNEL_SHA256" \
  cache/unkernel.initrd cache/unkernel.cmdline cache/unkernel.datadisk; then
  echo "unkernel sections: cached"
else
  require_tool unkernel python3 "run \`mise install\` in a shell where mise is active"
  python3 -I - cache/unkernel.wasm cache <<'EOF'
import sys

wasm, out = sys.argv[1], sys.argv[2]
data = open(wasm, "rb").read()


def uleb(at):
    value = shift = 0
    while True:
        b = data[at]
        at += 1
        value |= (b & 0x7F) << shift
        shift += 7
        if b < 0x80:
            return value, at


sections = {}
at = 8
while at < len(data):
    kind = data[at]
    size, at = uleb(at + 1)
    end = at + size
    if kind == 0:
        n, name_at = uleb(at)
        sections[data[name_at:name_at + n].decode()] = data[name_at + n:end]
    at = end

for name in ("unkernel.initrd", "unkernel.cmdline", "unkernel.datadisk"):
    open(out + "/" + name, "wb").write(sections[name])
EOF
  write_stamp "$sections_stamp" "$UNKERNEL_SHA256"
  echo "unkernel sections: -> cache/unkernel.initrd, cache/unkernel.cmdline, cache/unkernel.datadisk"
fi

alpine_stamp="cache/alpine.erofs.sha256"
if is_cached "$alpine_stamp" "$ALPINE_SHA256" cache/alpine.erofs; then
  echo "alpine: cached"
else
  echo "alpine: fetching $RELEASE_URL/alpine.erofs"
  new_tmpdir
  fetch_verified "$RELEASE_URL/alpine.erofs" "$ALPINE_SHA256" "$tmp/alpine.erofs"
  cp "$tmp/alpine.erofs" cache/alpine.erofs
  write_stamp "$alpine_stamp" "$ALPINE_SHA256"
  echo "alpine: -> cache/alpine.erofs"
fi

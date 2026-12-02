#!/usr/bin/env bash
# `data-disk.sh OUT`: writes unkernel's data disk, an empty ext4 volume of 4 GiB, to `OUT`.
# The guest mounts it at `/data`, and Alpine keeps its changes there across boots.
# The package stores the disk in its own sparse format; the output is a sparse raw image.
set -euo pipefail

out="$1"
cache="$(cd "$(dirname "$0")/../apps/cache" && pwd)"
[ -f "$cache/unkernel.datadisk" ] || {
  echo "unkernel: $cache/unkernel.datadisk is missing. Run examples/apps/scripts/unkernel.sh" >&2
  exit 1
}
python3 -I - "$cache/unkernel.datadisk" "$out" <<'PY'
import gzip
import struct
import sys

source, out = sys.argv[1], sys.argv[2]
# A sparse image is "KWSPARS1", the image size (u64), and the block size and count (u32 each).
# The block numbers (u64 each) and the blocks follow.
sparse = gzip.decompress(open(source, "rb").read())
assert sparse[:8] == b"KWSPARS1"
size, block, count = struct.unpack_from("<QII", sparse, 8)
numbers = struct.unpack_from("<%dQ" % count, sparse, 24)
blocks = 24 + 8 * count
with open(out, "xb") as f:
    f.truncate(size)
    for k, number in enumerate(numbers):
        f.seek(number * block)
        f.write(sparse[blocks + k * block:blocks + (k + 1) * block])
PY

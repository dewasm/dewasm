#!/usr/bin/env bash
# Builds and boots unkernel; `MEMORY_MIB` sets the guest's memory.
# Paths in the environment are relative to the caller's directory, so this one stays there.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"

"$here/build.sh" >&2
exec java -cp "$here/classes" Main "$here/../../apps/cache" "${MEMORY_MIB:-256}"

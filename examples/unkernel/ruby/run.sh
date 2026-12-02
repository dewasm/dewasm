#!/usr/bin/env bash
# Builds and boots unkernel; `MEMORY_MIB` sets the guest's memory.
# Paths in the environment are relative to the caller's directory, so this one stays there.
# A kernel task runs on a fiber, and its calls need more stack than a fiber gets by default.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"

"$here/build.sh" >&2
export RUBY_FIBER_VM_STACK_SIZE=16777216 RUBY_FIBER_MACHINE_STACK_SIZE=67108864
exec ruby --yjit "$here/main.rb" "$here/../../apps/cache" "${MEMORY_MIB:-256}"

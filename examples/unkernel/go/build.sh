#!/usr/bin/env bash
# Converts the three modules to Go packages and builds `bin/unkernel`.
# The kernel's package is 60 MB of Go: `go build` takes about 3 minutes and 13 GB of memory.
# Rebuilding only the host code takes seconds.
set -euo pipefail
cd "$(dirname "$0")"

../modules.sh
../convert.sh go unkernel=go/unkernel/unkernel_gen.go slirp=go/slirp/slirp_gen.go \
  kw9p=go/kw9p/kw9p_gen.go
go build -o bin/unkernel .
echo "built $(pwd)/bin/unkernel"

#!/usr/bin/env bash
# Converts the three modules to Python and compiles them to bytecode.
# Compiling the kernel's module takes about 10 seconds and 7 GB once; later runs read the cache.
set -euo pipefail
cd "$(dirname "$0")"

../modules.sh
../convert.sh python unkernel=python/unkernel_gen.py slirp=python/slirp_gen.py kw9p=python/kw9p_gen.py
python3 -m py_compile main.py net.py unkernel_gen.py slirp_gen.py kw9p_gen.py
echo "built $(pwd)"

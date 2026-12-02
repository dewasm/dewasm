#!/usr/bin/env bash
# Converts the three modules to Ruby and checks the host's syntax.
set -euo pipefail
cd "$(dirname "$0")"

../modules.sh
../convert.sh ruby Unkernel=ruby/unkernel_gen.rb Slirp=ruby/slirp_gen.rb Kw9p=ruby/kw9p_gen.rb
ruby -c main.rb net.rb >/dev/null
echo "built $(pwd)"

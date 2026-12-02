#!/usr/bin/env bash
# Converts the three modules to Java classes and compiles them with the host into `classes/`.
# `javac` needs a large heap for the kernel's class: about a minute and 24 GB at most.
set -euo pipefail
cd "$(dirname "$0")"

../modules.sh
../convert.sh java Unkernel=java/Unkernel.java Slirp=java/Slirp.java Kw9p=java/Kw9p.java
mkdir -p classes
javac -J-Xmx24g -d classes Unkernel.java Slirp.java Kw9p.java Main.java SlirpNet.java Share.java
echo "built $(pwd)/classes"

#!/usr/bin/env bash
# Run after reference/vexii/generate.sh in a dedicated generated project.
set -euo pipefail
root=$(realpath "${1:?pass generator output directory}")
cd "$root/src"
export SPINALHDL_FROM_SOURCE=1
unset SPINALHDL_PATH
sbt -J-XX:ActiveProcessorCount=2 -J-Xmx3G -J-Xss4m \
    -Dsbt.override.build.repos=true -Dsbt.repository.config="$root/repositories" \
    -Dsbt.task.cpus=2 -batch 'export Runtime / fullClasspathAsJars' 2>&1 | tee "$root/export.log"
grep '^/.*vexiiriscv_2\.12-.*\.jar:' "$root/export.log" > "$root/runtime.txt"
test "$(wc -l < "$root/runtime.txt")" -eq 1

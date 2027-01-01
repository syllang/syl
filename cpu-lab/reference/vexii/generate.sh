#!/usr/bin/env bash
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
work=$(realpath -m "${1:?Pass a new output directory}")
mkdir "$work"
cd "$work"
rev=ecbe1e1df2bf1a73fbdf2672d9efa640b84dca88
if [[ -v VEXII_SOURCE ]]; then
    git clone --no-local --no-checkout "$VEXII_SOURCE" src
    git -C src config submodule.ext/SpinalHDL.url "$VEXII_SOURCE/ext/SpinalHDL"
    git -C src config submodule.ext/rvls.url "$VEXII_SOURCE/ext/rvls"
    git -C src checkout --detach "$rev"
    git -C src -c protocol.file.allow=always submodule update --init ext/SpinalHDL ext/rvls
else
    git init -q src
    git -C src remote add origin https://github.com/SpinalHDL/VexiiRiscv.git
    git -C src fetch --depth=1 origin "$rev"
    git -C src checkout --detach "$rev"
    git -C src submodule update --init --depth 1 ext/SpinalHDL ext/rvls
fi
cd src
test "$(git rev-parse HEAD^{tree})" = 248d00657a3fd7ad33b0d8de3537d497d036e851
git submodule status ext/SpinalHDL ext/rvls | tee ../submodules.txt
# Neither repeat nor assembly is used by runMain. Resolve via Maven Central alone.
sed -i '/addSbtPlugin/d' project/plugins.sbt
cp "$here/Reference.scala" src/main/scala/vexiiriscv/
printf '[repositories]\nlocal\ncentral: https://repo.maven.apache.org/maven2/\n' > ../repositories
export JAVA_TOOL_OPTIONS="${JAVA_TOOL_OPTIONS:-} -XX:ActiveProcessorCount=2 -Xmx3G"
export SPINALHDL_FROM_SOURCE=1
unset SPINALHDL_PATH
sbt -J-Xss4m -Dsbt.override.build.repos=true -Dsbt.repository.config="$work/repositories" \
    -Dsbt.task.cpus=2 -batch "runMain vexiiriscv.Reference $work/out" 2>&1 | tee ../generate.log

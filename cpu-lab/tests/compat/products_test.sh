#!/usr/bin/env bash
# Smoke test installed products from an external project, on a prepared host.
set -euo pipefail

if [[ $# != 3 || $2 != C ]]; then
    printf '%s\n' "usage: bash products_test.sh SDK C NEW_PROJECT" >&2
    exit 2
fi
here=$(dirname "$(realpath "$0")")
sdk=$(realpath "$1")
work=$(realpath -m "$3")
python3 -IB "$sdk/install.py" init C "$work"
mkdir "$work/build"
cd "$work/build"
export PATH="$sdk/bin:$PATH" SYLC="$sdk/bin/sylc-c" LAB="$sdk/cpu-lab" CPU_LAB="$sdk/cpu-lab"
# Each harness creates a fresh package. The build directory has no competing imports.
python3 -IB "$CPU_LAB/tests/parallax/install_test.py" --work "$work/p2" \
    --native "$work/profiles/c/bindings/extra.syl"
test -s "$work/p2/conflict.log"
python3 -B "$CPU_LAB/tests/riscv/test_extension.py"
python3 -B "$CPU_LAB/tests/privileged/test_install.py"
python3 -B "$CPU_LAB/tests/riscv/test_policy.py"
python3 -B "$CPU_LAB/tests/riscv/test_geometry.py"
python3 -IB "$CPU_LAB/tests/privileged/test_policy_run.py"
python3 -IB "$CPU_LAB/tests/privileged/test_effect.py"
python3 -IB "$here/project_test.py" "$work"
python3 -IB "$sdk/install.py" verify "$sdk"

#!/usr/bin/env bash
# Recreate V2 from its original git objects and local kernel tarball.
set -euo pipefail
[[ $# == 3 ]] || { echo "usage: $0 REPOSITORY LINUX_6.6.30_TAR_XZ NEW_DIRECTORY" >&2; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
repo=$(realpath "$1")
tarball=$(realpath "$2")
out=$(realpath -m "$3")
mkdir "$out"
mkdir "$out/archive" "$out/work"
while read -r commit path; do
    git -C "$repo" archive "$commit" "cpu-lab/$path" | tar xf - -C "$out/archive"
done <<'REVISIONS'
06ccc044de802b3e3a4ec5dd4e2930d0bcc3b62d soc/linux
bc61d525a06d4bb0e6418c761d514c998a9d4bd6 cores/privileged
53b40d7c18081edd17430e6e0340b18937c8009a cores/riscv
cfb851a04f7327b19d7a35f189b35e79a18093da cores/mmu
a84465facce05db4cdc7273d5553976dddb4a368 cores/inorder
fdf10f56ce36ea72c1280d97c4e67f6aff36962d extensions
0a7595e4cdf26c685c183e7173ef725c50bb67c4 packages/mul
b31bdf807ecedb1851aa01c3b8eb8cfe5b1888ca cores/fp
REVISIONS
cd "$out/work"
cp "$tarball" linux-6.6.30.tar.xz
bash ../archive/cpu-lab/soc/linux/build.sh
python3 -B "$here/verify_inputs.py" ../archive/cpu-lab . --rtl-profile v2

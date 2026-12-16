#!/usr/bin/env bash
# In the Lima VM: puts the VM's own disk back at each place of the workspace lima/r1metal.yaml gives it, which a place removed on the Mac loses until the VM starts again, then runs the command given.
set -euo pipefail
cd "$(dirname "$0")/.."

for dir in kernel/src kernel/vendor kernel/toolchain kernel/out target; do
    if ! mountpoint -q "$dir"; then
        mkdir -p "$dir"
        sudo mount --bind "/var/lib/r1metal/$dir" "$dir"
    fi
done
exec "$@"

#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
project_root=$PWD
if [[ -f config/remote.env ]]; then
    # Local, ignored configuration, maintained by the developer.
    source config/remote.env
fi
: "${GENSOKYO_SSH_TARGET:?Set GENSOKYO_SSH_TARGET or configure config/remote.env}"
port=${GENSOKYO_SSH_PORT:-22}
root=${GENSOKYO_REMOTE_ROOT:-Competition/Gensokyo}
cpus=${GENSOKYO_CPUS:-8}
memory=${GENSOKYO_MEMORY:-16g}
image=docker.educg.net/cg/os-contest@sha256:8d501be54f4d8391d53037ef4d0dba7463115d1ea796c8f157d5d07a87af8d58
[[ "$port" =~ ^[0-9]+$ && "$cpus" =~ ^[1-9][0-9]*$ && "$memory" =~ ^[1-9][0-9]*[mg]$ ]]
[[ "$root" =~ ^[a-zA-Z0-9_-]+(/[a-zA-Z0-9_-]+)*$ ]] || {
    echo 'Remote root must be a simple relative path without dot components' >&2; exit 2;
}
case "${1:-smoke}" in
    build) task='make all' ;;
    smoke) task='make smoke' ;;
    check) task='make check' ;;
    run-rv) task='make run ARCH=riscv64' ;;
    run-la) task='make run ARCH=loongarch64' ;;
    *) echo 'Usage: bash scripts/remote.sh {build|smoke|check|run-rv|run-la}' >&2; exit 2 ;;
esac
ssh_args=(-o BatchMode=yes -o StrictHostKeyChecking=yes -o ConnectTimeout=10 -p "$port")
destination=$GENSOKYO_SSH_TARGET
ssh_run() { ssh "${ssh_args[@]}" "$destination" "$@"; }

# Each call gets a fresh source snapshot. Never rsync --delete into a shared tree.
remote_root=$(ssh_run "mkdir -p '$root/runs' '$root/cache/target' && realpath '$root'")
[[ "$remote_root" =~ ^/[a-zA-Z0-9_/-]+$ ]] || {
    echo 'Unsupported server home path' >&2; exit 2;
}
run_dir=$(ssh_run "mktemp -d '$remote_root/runs/run.XXXXXXXX'")
echo "Source snapshot: $run_dir"
# Record the actual uploaded bytes, including uncommitted/untracked source.
# The archive is retained on the server, not accumulated on the local machine.
archive=$(mktemp)
trap 'rm -f -- "$archive"' EXIT
base_commit=$(git rev-parse HEAD 2>/dev/null || printf 'unborn')
dirty=false
if [[ -n "$(git status --porcelain --untracked-files=all 2>/dev/null)" ]]; then dirty=true; fi
tar --exclude=.git --exclude=target --exclude=logs \
    --exclude=kernel-rv --exclude=kernel-la --exclude=config/remote.env \
    --exclude='*.img' --exclude='*.img.xz' --exclude='*.img.gz' \
    -czf "$archive" .
archive_sha256=$(sha256sum "$archive" | cut -d ' ' -f 1)
ssh_run "cat > '$run_dir/source.tar.gz'" <"$archive"
ssh_run "printf '%s  %s\n' '$archive_sha256' '$run_dir/source.tar.gz' | sha256sum -c - >/dev/null && tar -xzf '$run_dir/source.tar.gz' --touch -C '$run_dir'"

status=0
remote_task="docker run --rm --pull=never --network=none --cpus=$cpus --memory=$memory --pids-limit=512 -v '$run_dir:/work' -v '$remote_root/cache/target:/target' -e CARGO_TARGET_DIR=/target -w /work --entrypoint /bin/bash '$image' -lc '$task' 2>&1 | tee '$run_dir/task.log'"
ssh_run "bash -o pipefail -c \"$remote_task\"" || status=$?

# Fetch only generated files, including failure logs; never overwrite local code.
result_dir="$project_root/logs/remote/$(basename "$run_dir")"
mkdir -p "$result_dir"
rsync -az -e "ssh -o BatchMode=yes -o StrictHostKeyChecking=yes -o ConnectTimeout=10 -p $port" \
    --include=/kernel-rv --include=/kernel-la --include=/task.log --include=/logs/ --include='/logs/**' \
    --exclude='*' "$destination:$run_dir/" "$result_dir/"
printf 'Image: %s\nTask: %s\nStatus: %s\nRemote snapshot: %s\nBase commit: %s\nWorktree dirty: %s\nSource archive SHA256: %s\n' \
    "$image" "$task" "$status" "$run_dir" "$base_commit" "$dirty" "$archive_sha256" >"$result_dir/run.txt"
echo "Results: $result_dir"
exit "$status"

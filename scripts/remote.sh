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
la_asset=
la_asset_run=
dual_asset_run=
perf_ab_base_commit=
perf_ab_base_run=
case "${1:-smoke}" in
    la-pci-check) task='make check && make check-virtio && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features virtio-probe -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features block-probe -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features block-budget -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features block-timeout -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features ext4-probe -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features ext4-file-probe -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features virtio-probe -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features block-budget -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features block-timeout -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features ext4-probe -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features ext4-file-probe -- -D warnings && bash scripts/la-pci-probe.sh && bash scripts/block-probe.sh && bash scripts/virtio-probe.sh && make all' ;;
    la-pci-probe) task='bash scripts/la-pci-probe.sh && make all' ;;
    la-user-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features user-probe -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features user-elf -- -D warnings && bash scripts/la-user-probe.sh && bash scripts/probe-user.sh && make all' ;;
    la-user-probe) task='bash scripts/la-user-probe.sh && make all' ;;
    readv-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/readv-probe.sh && bash scripts/pipe-probe.sh && bash scripts/positioned-vector-probe.sh && bash scripts/fd-probe.sh && make all' ;;
    ltp-readv) task='bash scripts/ltp-probe.sh readv' ;;
    positioned-vector-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/positioned-vector-probe.sh && bash scripts/positioned-probe.sh && bash scripts/writable-probe.sh && make all' ;;
    positioned-probe) task='bash scripts/positioned-probe.sh && make all' ;;
    positioned-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/positioned-probe.sh && bash scripts/writable-probe.sh && bash scripts/shared-probe.sh && bash scripts/fd-probe.sh && bash scripts/pipe-probe.sh && make all' ;;
    ltp-positioned-vector) task='bash scripts/ltp-probe.sh positioned-vector' ;;
    ltp-positioned) task='bash scripts/ltp-probe.sh positioned' ;;
    ltp-nofile) task='bash scripts/ltp-probe.sh nofile' ;;
    times-probe) task='bash scripts/times-probe.sh && make all' ;;
    times-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/times-probe.sh && bash scripts/exec-probe.sh && bash scripts/job-probe.sh && bash scripts/abi-probe.sh && bash scripts/fp-probe.sh && make all' ;;
    exec-probe) task='bash scripts/exec-probe.sh && make all' ;;
    exec-accept) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/exec-probe.sh && bash scripts/nofile-probe.sh && bash scripts/abi-probe.sh && bash scripts/job-probe.sh && bash scripts/fp-probe.sh && make all && bash scripts/platform-probe.sh && bash scripts/ltp-probe.sh' ;;
    exec-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/exec-probe.sh && bash scripts/nofile-probe.sh && bash scripts/abi-probe.sh && bash scripts/job-probe.sh && bash scripts/fp-probe.sh && make all' ;;
    nofile-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/nofile-probe.sh && bash scripts/abi-probe.sh && bash scripts/fd-probe.sh && bash scripts/pipe-probe.sh && bash scripts/job-probe.sh && make all' ;;
    random-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/random-probe.sh && bash scripts/abi-probe.sh && bash scripts/job-probe.sh && bash scripts/fp-probe.sh && make all' ;;
    ltp-random) task='bash scripts/ltp-probe.sh random' ;;
    job-boot) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/job-probe.sh && bash scripts/abi-probe.sh && bash scripts/contest-boot.sh && bash scripts/disk-suite.sh && make all' ;;
    job-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/job-probe.sh && bash scripts/process-probe.sh && bash scripts/shared-probe.sh && bash scripts/abi-probe.sh && bash scripts/fp-probe.sh && make all' ;;
    shared-probe) task='bash scripts/shared-probe.sh && bash scripts/vm-probe.sh && bash scripts/probe-user.sh && bash scripts/process-probe.sh && make all' ;;
    shared-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/shared-probe.sh && bash scripts/vm-probe.sh && bash scripts/probe-user.sh && bash scripts/process-probe.sh && make all' ;;
    ownership-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/ownership-probe.sh && bash scripts/abi-probe.sh && bash scripts/pipe-probe.sh && bash scripts/fd-probe.sh && bash scripts/fp-probe.sh && make all' ;;
    abi-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/abi-probe.sh && bash scripts/pipe-probe.sh && bash scripts/metadata-probe.sh && bash scripts/fd-probe.sh && bash scripts/fp-probe.sh && bash scripts/process-probe.sh && make all' ;;
    abi-probe) task='bash scripts/abi-probe.sh && make all' ;;
    fp-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/fp-probe.sh && bash scripts/process-probe.sh && bash scripts/resume-probe.sh && bash scripts/pipe-probe.sh && bash scripts/probe-user.sh && make all' ;;
    fp-probe) task='bash scripts/fp-probe.sh && make all' ;;
    pipe-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/pipe-probe.sh && bash scripts/process-probe.sh && bash scripts/resume-probe.sh && bash scripts/thread-probe.sh && bash scripts/fd-probe.sh && make all' ;;
    pipe-probe) task='bash scripts/pipe-probe.sh && make all' ;;
    root-accept) task='bash scripts/root-accept.sh' ;;
    persistent-check) task='python3 -m unittest discover -s tests/regression -v && make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest,writable-root -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest,writable-root -- -D warnings && bash scripts/persistent-probe.sh && make all' ;;
    root-basic) task='env FEATURES=contest,writable-root bash scripts/basic-baseline.sh' ;;
    writable-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest,writable-tmp -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest,writable-tmp -- -D warnings && bash scripts/writable-probe.sh && bash scripts/fd-probe.sh && bash scripts/metadata-probe.sh && bash scripts/vm-probe.sh && make all' ;;
    writable-probe) task='bash scripts/writable-probe.sh && make all' ;;
    vfs-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 test --lib --config config/cargo.toml --offline --locked --features ramfs-probe && bash scripts/ramfs-probe.sh && bash scripts/fd-probe.sh && bash scripts/metadata-probe.sh && bash scripts/vm-probe.sh && bash scripts/elf-chain-probe.sh && bash scripts/basic-baseline.sh' ;;
    ramfs-delivery) task='python3 -m unittest discover -s tests/regression -v && bash scripts/check-delivery.sh ramfs' ;;
    ramfs-check) task='python3 scripts/prepare-vendor.py && cargo +nightly-2025-05-20 generate-lockfile --config config/cargo.toml --offline && make check && cargo +nightly-2025-05-20 test --lib --config config/cargo.toml --offline --locked --features ramfs-probe && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features ramfs-probe -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features ramfs-probe -- -D warnings && bash scripts/ramfs-probe.sh && make all' ;;
    ramfs-frame-check) task='make check && cargo +nightly-2025-05-20 test --lib --config config/cargo.toml --offline --locked --features ramfs-probe && bash scripts/ramfs-probe.sh && bash scripts/msync-probe.sh && bash scripts/shared-probe.sh && bash scripts/persistent-probe.sh && make all' ;;
    candidate-check) task='python3 -m unittest discover -s tests/regression -v && bash scripts/check-delivery.sh platform' ;;
    contest-boot) task='bash scripts/contest-boot.sh' ;;
    busybox-lua-baseline)
        dual_asset_run=${2:-}
        [[ "$dual_asset_run" =~ ^run\.[a-zA-Z0-9]{8}$ ]] || {
            echo 'Expected a previous run.XXXXXXXX with both official compressed disks' >&2; exit 2;
        }
        task='bash scripts/busybox-lua-baseline.sh dual'
        ;;
    default-entry-check)
        dual_asset_run=${2:-}
        [[ "$dual_asset_run" =~ ^run\.[a-zA-Z0-9]{8}$ ]] || {
            echo 'Expected a previous run.XXXXXXXX with both official compressed disks' >&2; exit 2;
        }
        task='bash scripts/default-entry-check.sh'
        ;;
    pthread-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/pthread-probe.sh && bash scripts/thread-probe.sh && bash scripts/proc-stat-probe.sh && bash scripts/wait-rusage-probe.sh && bash scripts/exec-probe.sh && bash scripts/abi-probe.sh && bash scripts/msync-probe.sh && bash scripts/fd-probe.sh && bash scripts/nofile-probe.sh riscv64 && bash scripts/nofile-probe.sh loongarch64 && bash scripts/pipe-probe.sh riscv64 && bash scripts/pipe-probe.sh loongarch64 && make all' ;;
    libcbench-baseline)
        dual_asset_run=${2:-}
        [[ "$dual_asset_run" =~ ^run\.[a-zA-Z0-9]{8}$ ]] || {
            echo 'Expected a previous run.XXXXXXXX with both official compressed disks' >&2; exit 2;
        }
        task='bash scripts/libcbench-probe.sh dual'
        ;;
    iozone-baseline|iozone-suite)
        dual_asset_run=${2:-}
        [[ "$dual_asset_run" =~ ^run\.[a-zA-Z0-9]{8}$ ]] || {
            echo 'Expected a previous run.XXXXXXXX with both official compressed disks' >&2; exit 2;
        }
        task='bash scripts/iozone-probe.sh dual'
        if [[ "$1" == iozone-suite ]]; then task='bash scripts/iozone-probe.sh dual suite'; fi
        ;;
    cyclictest-baseline)
        dual_asset_run=${2:-}
        [[ "$dual_asset_run" =~ ^run\.[a-zA-Z0-9]{8}$ ]] || {
            echo 'Expected a previous run.XXXXXXXX with both official compressed disks' >&2; exit 2;
        }
        task='bash scripts/cyclictest-probe.sh dual'
        ;;
    lmbench-baseline|lmbench-focused|lmbench-context)
        dual_asset_run=${2:-}
        [[ "$dual_asset_run" =~ ^run\.[a-zA-Z0-9]{8}$ ]] || {
            echo 'Expected a previous run.XXXXXXXX with both official compressed disks' >&2; exit 2;
        }
        case "$1" in
            lmbench-baseline) task='bash scripts/lmbench-probe.sh dual' ;;
            lmbench-focused) task='bash scripts/lmbench-probe.sh dual focused' ;;
            lmbench-context) task='bash scripts/lmbench-probe.sh dual context' ;;
        esac
        ;;
    net-baseline)
        dual_asset_run=${2:-}
        [[ "$dual_asset_run" =~ ^run\.[a-zA-Z0-9]{8}$ ]] || {
            echo 'Expected a previous run.XXXXXXXX with both official compressed disks' >&2; exit 2;
        }
        task='bash scripts/net-probe.sh dual'
        ;;
    perf-ab)
        dual_asset_run=${2:-}
        perf_ab_base_ref=${3:-}
        perf_suites=${4:-all}
        perf_archs=${5:-dual}
        perf_rounds=${6:-1}
        [[ "$dual_asset_run" =~ ^run\.[a-zA-Z0-9]{8}$ ]] || {
            echo 'Usage: bash scripts/remote.sh perf-ab <asset_run> <base_ref|snapshot:run.XXXXXXXX> [suites=all] [archs=dual] [rounds=1]' >&2; exit 2;
        }
        [[ -n "$perf_ab_base_ref" ]] || {
            echo 'Expected a baseline git ref (commit/tag/branch) for perf-ab' >&2; exit 2;
        }
        # Reuse a previously tested uncommitted snapshot only with its locally
        # recorded digest. Never resolve a dirty kernel to its HEAD by accident.
        if [[ "$perf_ab_base_ref" =~ ^snapshot:(run[.][A-Za-z0-9]{8})$ ]]; then
            perf_ab_base_run=${BASH_REMATCH[1]}
            base_archive_sha256=$(sed -n 's/^Source archive SHA256: //p' "logs/remote/$perf_ab_base_run/run.txt")
            [[ "$base_archive_sha256" =~ ^[0-9a-f]{64}$ ]] || { echo 'Missing baseline digest' >&2; exit 2; }
            perf_ab_base_short="$perf_ab_base_run-${base_archive_sha256:0:12}"
        else
            perf_ab_base_commit=$(git rev-parse --verify "${perf_ab_base_ref}^{commit}") || {
                echo "Unknown baseline git ref: $perf_ab_base_ref" >&2; exit 2;
            }
            perf_ab_base_short=$(git rev-parse --short "$perf_ab_base_commit")
        fi
        [[ "$perf_suites" =~ ^[a-z,]+$ ]] || { echo "Invalid suites list: $perf_suites" >&2; exit 2; }
        [[ "$perf_archs" =~ ^(dual|both|riscv64|rv|loongarch64|la)$ ]] || { echo "Invalid archs: $perf_archs" >&2; exit 2; }
        [[ "$perf_rounds" =~ ^[1-5]$ ]] || { echo "Invalid rounds (1..5): $perf_rounds" >&2; exit 2; }
        cand_short=$(git rev-parse --short HEAD 2>/dev/null || printf 'worktree')
        if [[ -n "$(git status --porcelain --untracked-files=all 2>/dev/null)" ]]; then
            cand_label="${cand_short}-dirty"
        else
            cand_label="$cand_short"
        fi
        task="bash scripts/perf-ab.sh .perf-ab-base $perf_suites $perf_archs $perf_rounds $perf_ab_base_short $cand_label"
        ;;
    perf-profile)
        dual_asset_run=${2:-}
        prof_suites=${3:-all}
        prof_archs=${4:-loongarch64}
        [[ "$dual_asset_run" =~ ^run\.[a-zA-Z0-9]{8}$ ]] || {
            echo 'Usage: bash scripts/remote.sh perf-profile <asset_run> [suites=all] [archs=loongarch64]' >&2; exit 2;
        }
        [[ "$prof_suites" =~ ^[a-z,]+$ ]] || { echo "Invalid suites list: $prof_suites" >&2; exit 2; }
        [[ "$prof_archs" =~ ^(dual|both|riscv64|rv|loongarch64|la)$ ]] || { echo "Invalid archs: $prof_archs" >&2; exit 2; }
        task="bash scripts/perf-profile.sh $prof_suites $prof_archs"
        ;;
    aux-disk-check)
        dual_asset_run=${2:-}
        [[ "$dual_asset_run" =~ ^run\.[a-zA-Z0-9]{8}$ ]] || {
            echo 'Expected a previous run.XXXXXXXX with both official compressed disks' >&2; exit 2;
        }
        task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/aux-disk-probe.sh'
        ;;
    unixbench-baseline)
        dual_asset_run=${2:-}
        [[ "$dual_asset_run" =~ ^run\.[a-zA-Z0-9]{8}$ ]] || {
            echo 'Expected a previous run.XXXXXXXX with both official compressed disks' >&2; exit 2;
        }
        task='bash scripts/unixbench-probe.sh dual'
        ;;
    libctest-baseline|libctest-suite|libctest-cases)
        dual_asset_run=${2:-}
        [[ "$dual_asset_run" =~ ^run\.[a-zA-Z0-9]{8}$ ]] || {
            echo 'Expected a previous run.XXXXXXXX with both official compressed disks' >&2; exit 2;
        }
        case "$1" in
            libctest-baseline) task='bash scripts/libctest-probe.sh dual' ;;
            libctest-suite) task='bash scripts/libctest-probe.sh dual suite' ;;
            libctest-cases) task='bash scripts/libctest-probe.sh dual cases' ;;
        esac
        ;;
    thread-core) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && bash scripts/probe-user.sh && make all' ;;
    thread-probe) task='bash scripts/thread-probe.sh && make all' ;;
    thread-check) task='bash scripts/thread-probe.sh && bash scripts/process-probe.sh && bash scripts/resume-probe.sh && bash scripts/vm-probe.sh && bash scripts/basic-baseline.sh' ;;
    build) task='make all' ;;
    smoke) task='make smoke' ;;
    check) task='make check' ;;
    delivery-check) task='python3 -m unittest discover -s tests/regression -v && bash scripts/check-delivery.sh' ;;
    contest-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/contest-boot.sh' ;;
    basic-baseline) task='bash scripts/basic-baseline.sh' ;;
    metadata-accept) task='bash scripts/metadata-probe.sh && bash scripts/fd-probe.sh && bash scripts/basic-baseline.sh' ;;
    vm-probe) task='bash scripts/vm-probe.sh && make all' ;;
    vm-core) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && bash scripts/probe-user.sh && make all' ;;
    vm-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && bash scripts/probe-user.sh && bash scripts/vm-probe.sh && bash scripts/elf-chain-probe.sh && bash scripts/process-probe.sh && bash scripts/resume-probe.sh && bash scripts/metadata-probe.sh && bash scripts/fd-probe.sh && bash scripts/basic-baseline.sh' ;;
    interpreter-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/elf-chain-probe.sh && bash scripts/exec-probe.sh && bash scripts/contest-boot.sh' ;;
    elf-chain) task='cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && bash scripts/elf-chain-probe.sh && make all' ;;
    elf-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && bash scripts/elf-chain-probe.sh && bash scripts/process-probe.sh && bash scripts/resume-probe.sh && python3 scripts/regression.py --group core && bash scripts/metadata-probe.sh && bash scripts/fd-probe.sh && bash scripts/basic-baseline.sh' ;;
    metadata-probe) task='bash scripts/metadata-probe.sh && make all' ;;
    metadata-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && bash scripts/metadata-probe.sh && bash scripts/fd-probe.sh && bash scripts/basic-baseline.sh' ;;
    fd-baseline) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && bash scripts/fd-probe.sh && bash scripts/basic-baseline.sh' ;;
    fd-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/fd-probe.sh && make all' ;;
    fd-probe) task='bash scripts/fd-probe.sh && make all' ;;
    process-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && bash scripts/process-probe.sh && bash scripts/resume-probe.sh && python3 scripts/regression.py clone exit fork wait waitpid yield && python3 scripts/regression.py --group core && bash scripts/probe-user.sh && make all' ;;
    resume-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && bash scripts/resume-probe.sh && python3 scripts/regression.py --group core && bash scripts/probe-user.sh && make all' ;;
    disk-suite) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features disk-suite -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features disk-suite -- -D warnings && bash scripts/disk-suite.sh && make all' ;;
    la-disk-suite) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features disk-suite -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features disk-suite -- -D warnings && bash scripts/la-disk-suite.sh && make all' ;;
    la-platform-probe|la-platform-vfat|ltp-la-core|ltp-la-core-audit|ltp-la-wait4|ltp-la-clock-sleep|ltp-la-nanosleep|ltp-la-kill-group|ltp-la-pipe-poll|ltp-la-pipe-select|ltp-la-pipe-pselect|ltp-la-pipe-io|ltp-la-pipe-sig|ltp-la-futex-core|ltp-la-fd-dup|ltp-la-offset-vector|ltp-la-truncate-base|ltp-la-fallocate-base|ltp-la-file-sync|ltp-la-fs-stat|ltp-la-getrusage|ltp-la-clone3-base)
        case "$1" in
            la-platform-probe) task='env QEMU_SMP=1 MEMORY=1G bash scripts/platform-probe.sh loongarch64' ;;
            la-platform-vfat) task='env QEMU_SMP=1 MEMORY=1G bash scripts/platform-probe.sh loongarch64 vfat-fixture' ;;
            ltp-la-core) task='env QEMU_SMP=1 MEMORY=1G bash scripts/ltp-probe.sh core loongarch64' ;;
            ltp-la-core-audit) task='env QEMU_SMP=1 MEMORY=1G bash scripts/ltp-probe.sh core loongarch64 audit' ;;
            ltp-la-wait4) task='env QEMU_SMP=1 MEMORY=1G bash scripts/ltp-probe.sh wait4 loongarch64' ;;
            ltp-la-clock-sleep) task='env QEMU_SMP=1 MEMORY=1G bash scripts/ltp-probe.sh clock-sleep loongarch64' ;;
            ltp-la-nanosleep) task='env QEMU_SMP=1 MEMORY=1G bash scripts/ltp-probe.sh nanosleep loongarch64' ;;
            ltp-la-kill-group) task='env QEMU_SMP=1 MEMORY=1G bash scripts/ltp-probe.sh kill-group loongarch64' ;;
            ltp-la-pipe-poll) task='env QEMU_SMP=1 MEMORY=1G bash scripts/ltp-probe.sh pipe-poll loongarch64' ;;
            ltp-la-pipe-select) task='env QEMU_SMP=1 MEMORY=1G bash scripts/ltp-probe.sh pipe-select loongarch64' ;;
            ltp-la-pipe-pselect) task='env QEMU_SMP=1 MEMORY=1G bash scripts/ltp-probe.sh pipe-pselect loongarch64' ;;
            ltp-la-pipe-io) task='env QEMU_SMP=1 MEMORY=1G bash scripts/ltp-probe.sh pipe-io loongarch64' ;;
            ltp-la-pipe-sig) task='env QEMU_SMP=1 MEMORY=1G bash scripts/ltp-probe.sh pipe-sig loongarch64' ;;
            ltp-la-futex-core) task='env QEMU_SMP=1 MEMORY=1G bash scripts/ltp-probe.sh futex-core loongarch64' ;;
            ltp-la-fd-dup) task='env QEMU_SMP=1 MEMORY=1G bash scripts/ltp-probe.sh fd-dup loongarch64' ;;
            ltp-la-offset-vector) task='env QEMU_SMP=1 MEMORY=1G bash scripts/ltp-probe.sh offset-vector loongarch64' ;;
            ltp-la-truncate-base) task='env QEMU_SMP=1 MEMORY=1G bash scripts/ltp-probe.sh truncate-base loongarch64' ;;
            ltp-la-fallocate-base) task='env QEMU_SMP=1 MEMORY=1G bash scripts/ltp-probe.sh fallocate-base loongarch64' ;;
            ltp-la-file-sync) task='env QEMU_SMP=1 MEMORY=1G bash scripts/ltp-probe.sh file-sync loongarch64' ;;
            ltp-la-fs-stat) task='env QEMU_SMP=1 MEMORY=1G bash scripts/ltp-probe.sh fs-stat loongarch64' ;;
            ltp-la-getrusage) task='env QEMU_SMP=1 MEMORY=1G bash scripts/ltp-probe.sh getrusage loongarch64' ;;
            ltp-la-clone3-base) task='env QEMU_SMP=1 MEMORY=1G bash scripts/ltp-probe.sh clone3-base loongarch64' ;;
        esac
        la_asset=tests-artifacts/platform/pre-20250615/sdcard-la.img.xz
        la_digest=3cbeae1095d788cd8255e4929bcc6dace96dbe4999b6eaec003ae6fe2cdba42b
        la_asset_run=${2:-}
        if [[ -n "$la_asset_run" ]]; then
            [[ "$la_asset_run" =~ ^run\.[a-zA-Z0-9]{8}$ ]] || {
                echo 'Expected a previous run.XXXXXXXX for LA asset reuse' >&2
                exit 2
            }
        else
            printf '%s  %s\n' "$la_digest" "$la_asset" | sha256sum -c -
        fi
        ;;
    vfat-mount-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/vfat-mount-probe.sh && bash scripts/contest-boot.sh' ;;
    la-ltp-startup-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/la-high-user-probe.sh && bash scripts/la-user-probe.sh && bash scripts/abi-probe.sh && make all' ;;
    proc-stat-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/proc-stat-probe.sh && bash scripts/wait-rusage-probe.sh && bash scripts/exec-probe.sh && bash scripts/abi-probe.sh && make all' ;;
    wait-rusage-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/wait-rusage-probe.sh && bash scripts/times-probe.sh && bash scripts/exec-probe.sh && make all' ;;
    msync-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/msync-probe.sh && bash scripts/shared-probe.sh && make all' ;;
    la-itimer-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest,syscall-audit-detail -- -D warnings && bash scripts/la-itimer-probe.sh && bash scripts/la-fp-probe.sh && make all' ;;
    la-fcc-probe) task='bash scripts/la-fcc-probe.sh && make all' ;;
    la-fcc-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/la-fcc-probe.sh && bash scripts/la-fp-probe.sh && bash scripts/la-user-probe.sh && make all' ;;
    la-fp-probe) task='bash scripts/la-fp-probe.sh && make all' ;;
    la-fp-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features contest -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features contest -- -D warnings && bash scripts/la-fp-probe.sh && bash scripts/fp-probe.sh && bash scripts/la-user-probe.sh && make all' ;;
    disk-compat) task='python3 scripts/regression.py --group core && bash scripts/disk-compat.sh && make all' ;;
    watchdog-check) task='make check && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features disk-suite -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target loongarch64-unknown-none-softfloat --features disk-suite -- -D warnings && cargo +nightly-2025-05-20 clippy --config config/cargo.toml --offline --locked --target riscv64imac-unknown-none-elf --features disk-suite,user-probe -- -D warnings && bash scripts/disk-suite.sh && python3 scripts/regression.py --group core && bash scripts/probe-user.sh && make all' ;;
    # Resolve only case names locally, so --failed-from can use a fetched
    # summary without uploading logs or allowing shell text in the task.
    # Each new snapshot builds once and runs the selected cases independently.
    regression)
        shift
        selected=$(python3 scripts/regression.py --list "$@")
        [[ "$selected" =~ ^[a-z0-9_]+(\ [a-z0-9_]+)*$ ]] || {
            echo 'Regression selection is empty or invalid' >&2; exit 2;
        }
        if [[ " $* " == *" --list "* ]]; then printf '%s\n' "$selected"; exit 0; fi
        limits=$(python3 scripts/regression.py --print-timeouts "$@")
        [[ "$limits" =~ ^[0-9.eE+-]+\ [0-9.eE+-]+$ ]] || {
            echo 'Invalid regression timeouts' >&2; exit 2;
        }
        read -r case_timeout build_timeout <<<"$limits"
        task="python3 -m unittest discover -s tests/regression -v && python3 scripts/regression.py --timeout $case_timeout --build-timeout $build_timeout $selected"
        ;;
    # Acceptance run: the format, host test and clippy gates and the complete
    # smoke suite in one source snapshot, so the final evidence belongs to one
    # frozen source tree.
    compile) task='make all && bash scripts/build.sh riscv64 release user-probe && bash scripts/build.sh riscv64 debug user-probe' ;;
    probe) task='make check && bash scripts/probe-user.sh' ;;
    # Build the official basic programs with the upstream rules and check
    # the resulting images with the in-tree ELF validator.
    official) task='make check && make all && bash scripts/official-basic.sh' ;;
    # Run the official basic programs from the initrd and judge them with the
    # unmodified upstream checkers.
    official-run) task='make check && make all && bash scripts/official-basic.sh && bash scripts/official-run.sh && bash scripts/probe-user.sh' ;;
    # Build the official basic programs and run them from the initrd with the
    # upstream checkers, without the other gates.
    official-exec) task='make all && bash scripts/official-basic.sh && bash scripts/official-run.sh' ;;
    # The same, with the three programs of this stage, followed by the user
    # mode probes.
    official-three) task='make all && bash scripts/official-basic.sh write getpid uname && bash scripts/official-run.sh write getpid uname && bash scripts/probe-user.sh' ;;
    # The four programs of the earlier stage, with the user mode probes.
    official-four) task='make all && bash scripts/official-basic.sh write getpid uname brk && bash scripts/official-run.sh write getpid uname brk && bash scripts/probe-user.sh' ;;
    # The six programs of this stage, with the user mode probes.
    official-six) task='make all && bash scripts/official-basic.sh write getpid uname brk gettimeofday sleep && bash scripts/official-run.sh write getpid uname brk gettimeofday sleep && bash scripts/probe-user.sh' ;;
    # The gates and the six official programs in one frozen source, ending
    # with the default dual architecture build.
    final-official) task='make check && bash scripts/official-basic.sh write getpid uname brk gettimeofday sleep && bash scripts/official-run.sh write getpid uname brk gettimeofday sleep && make all' ;;
    # The complete smoke suite of the same frozen source.
    final-smoke) task='make smoke' ;;
    # Final acceptance in one snapshot: the gates, the official programs from
    # the initrd with the upstream checkers, the complete smoke suite and the
    # default build at the end.
    final) task='make check && VARIANTS=adapted bash scripts/official-basic.sh && bash scripts/official-run.sh && bash scripts/smoke.sh && make all' ;;
    focused) task='bash scripts/focused-user.sh' ;;
    # The focused probe of the memory mapped VirtIO slots of the platform.
    virtio) task='bash scripts/virtio-probe.sh' ;;
    # The optional VirtIO driver library: the default build of both
    # architectures and the gates of the library itself. The feature build
    # must really carry the library, and the default build must not.
    virtio-lib) task='make check-virtio && bash scripts/build.sh riscv64 release virtio-blk && bash scripts/build.sh loongarch64 release virtio-blk && grep -c virtio_drivers kernel-rv kernel-la && make all && ! grep -q virtio_drivers kernel-rv && ! grep -q virtio_drivers kernel-la' ;;
    # Resolve the dependency graph from the local vendor directory and write
    # the lock file. The resolution is offline and uses the vendored sources.
    lock) task='cargo +nightly-2025-05-20 generate-lockfile --config config/cargo.toml --offline' ;;
    # The host isolation experiment of the read only file system candidate. It
    # builds its own ext4 image with the tools of the image and reads it back
    # through a device that refuses every write.
    fs-candidate) task='bash tests-artifacts/fs-candidate/run.sh' ;;
    # The bounded reader of the format of ext4: the kernel reads the
    # superblock, the inode of the root directory and the entries of that
    # directory of a real file system on a real disk.
    ext4-probe) task='bash scripts/ext4-probe.sh' ;;
    # The probe of the files of a file system of ext4: the kernel looks a path
    # up in a real file system on a real disk and reads a regular file of it.
    ext4-file-probe) task='bash scripts/ext4-file-probe.sh' ;;
    ext4-sparse) task='EXT4_FILE_SPARSE=1 bash scripts/ext4-file-probe.sh' ;;
    # Run an official basic program from a disk: the program is read from a
    # real file system of ext4 with the generic reader of the format and it is
    # judged with the unmodified upstream checker.
    disk-elf) task='bash scripts/disk-elf.sh' ;;
    # The six official basic programs from a disk, with the unmodified
    # upstream checkers, followed by the negative cases, the initrd
    # regression, the smoke of the machine and the default build. One source
    # archive carries the whole stage.
    official-disk) task='bash scripts/official-disk.sh' ;;
    # The block probe of the platform: the kernel with the feature, the run
    # with a read only disk and the run without a disk.
    block) task='bash scripts/block-probe.sh' ;;
    # The first half of the regression of the frozen sources: the gate of the
    # host, the four block runs and the six official cases with their own
    # checkers.
    freeze-check) task='make check && bash scripts/block-probe.sh && VARIANTS=adapted bash scripts/official-basic.sh write getpid uname brk gettimeofday sleep && bash scripts/official-run.sh write getpid uname brk gettimeofday sleep' ;;
    # The second half of the regression of the frozen sources: the smoke of
    # the machine and the default kernels of both architectures.
    freeze-smoke) task='make smoke && make all' ;;
    # Format the snapshot with the pinned toolchain and fetch the formatted
    # sources back. The toolchain of the image is the only formatter used, so
    # the tree stays in the shape the format gate requires.
    format) task='cargo +nightly-2025-05-20 fmt --all' ;;
    # Format the snapshot and then run the whole check gate on it, so the
    # format, the host tests and the clippy gates describe one source state.
    fmtcheck) task='cargo +nightly-2025-05-20 fmt --all && make check' ;;
    run-rv) task='make run ARCH=riscv64' ;;
    run-la) task='make run ARCH=loongarch64' ;;
    *) echo 'Usage: bash scripts/remote.sh {build|smoke|check|regression [cases|--group name|--failed-from summary.json]|official|official-run|official-six|final-official|final-smoke|final|format|focused|virtio|virtio-lib|lock|block|freeze-check|freeze-smoke|fs-candidate|ext4-probe|ext4-file-probe|run-rv|run-la}' >&2; exit 2 ;;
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
base_archive=
trap 'rm -f -- "$archive" ${base_archive:+"$base_archive"}' EXIT
base_commit=$(git rev-parse HEAD 2>/dev/null || printf 'unborn')
dirty=false
if [[ -n "$(git status --porcelain --untracked-files=all 2>/dev/null)" ]]; then dirty=true; fi
tar --exclude=.git --exclude=target --exclude=logs \
    --exclude=kernel-rv --exclude=kernel-la --exclude=config/remote.env \
    --exclude=tests-artifacts/official-basic/out \
    --exclude=tests-artifacts/platform \
    --exclude='*.img' --exclude='*.img.xz' --exclude='*.img.gz' \
    -czf "$archive" .
archive_sha256=$(sha256sum "$archive" | cut -d ' ' -f 1)
ssh_run "cat > '$run_dir/source.tar.gz'" <"$archive"
ssh_run "printf '%s  %s\n' '$archive_sha256' '$run_dir/source.tar.gz' | sha256sum -c - >/dev/null && tar -xzf '$run_dir/source.tar.gz' --touch -C '$run_dir'"
if [[ -n "$perf_ab_base_commit" ]]; then
    base_archive=$(mktemp)
    git archive --format=tar.gz "$perf_ab_base_commit" >"$base_archive"
    base_archive_sha256=$(sha256sum "$base_archive" | cut -d ' ' -f 1)
    ssh_run "cat > '$run_dir/base.tar.gz'" <"$base_archive"
elif [[ -n "$perf_ab_base_run" ]]; then
    prior="$remote_root/runs/$perf_ab_base_run/source.tar.gz"
    ssh_run "test -f '$prior' && test ! -L '$prior' && ln '$prior' '$run_dir/base.tar.gz'"
fi
if [[ -n "$perf_ab_base_commit" || -n "$perf_ab_base_run" ]]; then
    ssh_run "printf '%s  %s\n' '$base_archive_sha256' '$run_dir/base.tar.gz' | sha256sum -c - >/dev/null && mkdir -p '$run_dir/.perf-ab-base' && tar -xzf '$run_dir/base.tar.gz' --touch -C '$run_dir/.perf-ab-base'"
fi
if [[ -n "${la_asset:-}" ]]; then
    if [[ -n "$la_asset_run" ]]; then
        prior_asset="$remote_root/runs/$la_asset_run/official-la.img.xz"
        ssh_run "test -f '$prior_asset' && test ! -L '$prior_asset' && printf '%s  %s\\n' '$la_digest' '$prior_asset' | sha256sum -c - >/dev/null && ln '$prior_asset' '$run_dir/official-la.img.xz'"
    else
        ssh_run "cat > '$run_dir/official-la.img.xz' && cd '$run_dir' && printf '%s  official-la.img.xz\\n' '$la_digest' | sha256sum -c - && chmod 444 official-la.img.xz" <"$la_asset"
    fi
fi

if [[ -n "$dual_asset_run" ]]; then
    for disk in official-rv.img.xz official-la.img.xz; do
        prior_asset="$remote_root/runs/$dual_asset_run/$disk"
        ssh_run "test -f '$prior_asset' && test ! -L '$prior_asset' && ln '$prior_asset' '$run_dir/$disk'"
    done
fi

status=0
# Cargo releases its build lock before build.sh copies the ELF. Concurrent
# snapshots at the same /work path must not share outputs or freshness data.
# An isolated target lives only for this container and is removed with it.
cargo_target=/target
case "${1:-smoke}" in
    perf-ab|perf-profile|cyclictest-baseline|default-entry-check|pthread-check|ramfs-frame-check|readv-check) cargo_target=/tmp/gensokyo-target ;;
esac
remote_task="docker run --rm --pull=never --network=none --cpus=$cpus --memory=$memory --pids-limit=512 -v '$run_dir:/work' -v '$remote_root/cache/target:/target' -e CARGO_TARGET_DIR=$cargo_target -w /work --entrypoint /bin/bash '$image' -lc '$task' 2>&1 | tee '$run_dir/task.log'"
ssh_run "bash -o pipefail -c \"$remote_task\"" || status=$?

# Fetch only generated files, including failure logs; never overwrite local code.
result_dir="$project_root/logs/remote/$(basename "$run_dir")"
mkdir -p "$result_dir"
# The lock file belongs to the project and follows the resolution of the
# dependencies, so it is fetched back with every run.
fetch=(--include=/kernel-rv --include=/kernel-la --include=/task.log --include=/logs/ --include='/logs/**'
       --include=/Cargo.lock --include=/Cargo.toml)
if [[ "${FETCH_SOURCES:-0}" == "1" ]]; then
    # Only the format task asks for the sources, because it rewrote them.
    fetch+=(--include='/kernel/' --include='/kernel/src/' --include='/kernel/src/**')
fi
fetch_status=0
rsync -az -e "ssh -o BatchMode=yes -o StrictHostKeyChecking=yes -o ConnectTimeout=10 -p $port" \
    "${fetch[@]}" --exclude='*' "$destination:$run_dir/" "$result_dir/" || fetch_status=$?
overall_status=$status
if [[ "$overall_status" == 0 && "$fetch_status" != 0 ]]; then overall_status=$fetch_status; fi
# Even a failed fetch needs its snapshot and separate task/transport outcome.
# Never label a partially retrieved evidence bundle as an overall success.
printf 'Image: %s\nTask: %s\nStatus: %s\nTask status: %s\nEvidence fetch status: %s\nRemote snapshot: %s\nBase commit: %s\nWorktree dirty: %s\nSource archive SHA256: %s\n' \
    "$image" "$task" "$overall_status" "$status" "$fetch_status" "$run_dir" "$base_commit" "$dirty" "$archive_sha256" >"$result_dir/run.txt"
echo "Results: $result_dir"
exit "$overall_status"

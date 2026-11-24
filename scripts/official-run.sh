#!/usr/bin/env bash
# Run the official basic programs from the initrd and judge them with the
# unmodified upstream checkers.
#
# Each program is loaded from the initrd by the kernel, runs for real and is
# judged by its own upstream checker. The start and end markers and the
# program output come from the upstream program alone; the kernel does not
# print them and does not know the names of the programs.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p logs

artifact_root=tests-artifacts/official-basic
# The programs to run. The caller may pass them as arguments or through the
# environment.
programs=${*:-${PROGRAMS:-"write getpid"}}

echo "== kernel with the initrd loader =="
bash scripts/build.sh riscv64 release user-elf

for program in $programs; do
    elf=$artifact_root/out/$program-adapted.elf
    if [[ ! -f "$elf" ]]; then
        echo "missing the built image: $elf" >&2
        exit 2
    fi

    echo "== image under test: $program =="
    sha256sum "$elf"

    echo "== run =="
    log=logs/official-$program-user-elf.log
    status=0
    INITRD="$PWD/$elf" timeout --foreground --kill-after=2s 30s bash scripts/run.sh riscv64 >"$log" 2>&1 || status=$?
    echo "run status=$status log=$log"
    cat "$log"
    if [[ "$status" != 0 ]]; then
        echo "the kernel run did not finish normally (status=$status)" >&2
        exit "$status"
    fi

    echo "== kernel side evidence =="
    grep -Fq 'Gensokyo: user elf: the image is valid' "$log"
    grep -Fq 'Gensokyo: user elf program result: Exited(0)' "$log"
    if grep -Fq 'Gensokyo: PANIC:' "$log"; then
        echo "the kernel panicked during the official run" >&2
        exit 1
    fi
    if grep -Fq 'Gensokyo: TRAP ' "$log"; then
        echo "the kernel took a fatal exception during the official run" >&2
        exit 1
    fi
    echo "the program exited with code 0 and the kernel survived"

    echo "== upstream checker =="
    python3 scripts/official-check.py "$log" "$artifact_root/basic/user/src/oscomp" "$program"

    # A cross check of this project, not of the upstream suite: the identifier
    # that the kernel gave to the program must be the identifier that the
    # program observed. It only reads the two logs, it changes nothing.
    if [[ "$program" == "getpid" ]]; then
        kernel_pid=$(sed -n 's/^Gensokyo: user elf: the program runs as pid=\([0-9]*\) .*/\1/p' "$log" | head -1)
        program_pid=$(sed -n 's/^pid = \([0-9]*\)$/\1/p' "$log" | head -1)
        echo "kernel pid=$kernel_pid program pid=$program_pid"
        if [[ -z "$kernel_pid" || "$kernel_pid" != "$program_pid" ]]; then
            echo "FAIL: the kernel and the program disagree about the process identifier" >&2
            exit 1
        fi
        echo "the kernel and the program agree about the process identifier"
    fi
done
echo "OFFICIAL RUN OK"

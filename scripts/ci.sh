#!/usr/bin/env bash
# Helper for triggering GitHub Actions CI runs and downloading structured logs
# into logs/ci/run-<id>/ for local/AI analysis.
#
# Non-destructive: does not modify origin (competition GitLab) or existing
# remote server scripts (scripts/remote.sh, config/remote.env).
set -euo pipefail
cd "$(dirname "$0")/.."

repo=${GENSOKYO_GH_REPO:-kkkkikun/Gensokyo}
branch=${GENSOKYO_GH_BRANCH:-$(git rev-parse --abbrev-ref HEAD)}

usage() {
    cat <<'EOF'
Usage:
  scripts/ci.sh fast [ref]
      Trigger ci-fast.yml on GitHub Actions.

  scripts/ci.sh official [suite] [arch] [ltp_profile] [ltp_mode]
      Trigger ci-official.yml on GitHub Actions.
      suite:       default-entry (default) | perf-suite | ltp-probe | busybox-lua | libctest
      arch:        both (default) | riscv64 | loongarch64
      ltp_profile: core (default, used when suite=ltp-probe)
      ltp_mode:    normal (default) | audit

  scripts/ci.sh status [limit]
      List recent workflow runs (default limit: 10).

  scripts/ci.sh watch [run_id]
      Watch the latest or specified workflow run until completion.

  scripts/ci.sh fetch [run_id]
      Download all artifacts of the latest (or specified) run into
      logs/ci/run-<run_id>/ and print a compact summary.
EOF
}

latest_run_id() {
    gh run list -R "$repo" --limit 1 --json databaseId --jq '.[0].databaseId'
}

cmd=${1:-help}
shift || true

case "$cmd" in
    fast)
        ref=${1:-$branch}
        gh workflow run ci-fast.yml -R "$repo" --ref "$ref"
        echo "Triggered ci-fast.yml on $repo ($ref)."
        sleep 2
        gh run list -R "$repo" --workflow ci-fast.yml --limit 3
        ;;
    official)
        suite=${1:-default-entry}
        arch=${2:-both}
        ltp_profile=${3:-core}
        ltp_mode=${4:-normal}
        gh workflow run ci-official.yml -R "$repo" --ref "$branch" \
            -f "suite=$suite" \
            -f "arch=$arch" \
            -f "ltp_profile=$ltp_profile" \
            -f "ltp_mode=$ltp_mode"
        echo "Triggered ci-official.yml on $repo ($branch): suite=$suite arch=$arch"
        sleep 2
        gh run list -R "$repo" --workflow ci-official.yml --limit 3
        ;;
    status)
        limit=${1:-10}
        gh run list -R "$repo" --limit "$limit"
        ;;
    watch)
        run_id=${1:-$(latest_run_id)}
        [[ -n "$run_id" ]] || { echo "No workflow runs found in $repo" >&2; exit 1; }
        gh run watch "$run_id" -R "$repo"
        ;;
    fetch)
        run_id=${1:-$(latest_run_id)}
        [[ -n "$run_id" ]] || { echo "No workflow runs found in $repo" >&2; exit 1; }
        dest="logs/ci/run-${run_id}"
        mkdir -p "$dest"
        gh run view "$run_id" -R "$repo" >"$dest/run-view.txt"
        gh run download "$run_id" -R "$repo" -D "$dest" || {
            echo "Warning: some or all artifacts unavailable for run $run_id; fetching failed job logs..." >&2
            gh run view "$run_id" -R "$repo" --log-failed >"$dest/failed-jobs.log" 2>&1 || true
        }
        echo "Downloaded run $run_id into $dest"
        find "$dest" -maxdepth 3 -type f | sort
        python3 - "$dest" <<'PY'
import json, pathlib, sys
root = pathlib.Path(sys.argv[1])
for p in sorted(root.rglob("*.summary.json")):
    data = json.loads(p.read_text(encoding="utf-8"))
    print(f"\n=== {p.relative_to(root)} (arch={data.get('arch')}, qemu_status={data.get('qemu_status')}) ===")
    for k, v in data.get("groups", {}).items():
        if isinstance(v, dict):
            compact = ", ".join(f"{gk}={gv}" for gk, gv in v.items() if not isinstance(gv, (dict, list)))
            print(f"  {k}: {compact[:160]}")
PY
        ;;
    help|-h|--help)
        usage
        ;;
    *)
        echo "Unknown subcommand: $cmd" >&2
        usage >&2
        exit 2
        ;;
esac

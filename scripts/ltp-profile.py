#!/usr/bin/env python3
"""Validate fixed small LTP selections before running any build/QEMU command."""
from pathlib import Path
import hashlib
import json
import re
import sys

MANIFEST = Path(__file__).resolve().parents[1] / "tests/regression/ltp-profiles.json"
def selection(profile):
    raw = MANIFEST.read_bytes()
    data = json.loads(raw)
    if data.get("schema") != 1 or profile not in data["profiles"]:
        raise ValueError("unknown LTP profile")
    names = data["profiles"][profile]
    if not 1 <= len(names) <= 8 or len(set(names)) != len(names) or any(not re.fullmatch(r"[a-z][a-z0-9_]{0,63}", n) for n in names):
        raise ValueError("invalid or unbounded LTP selection")
    budget = data.get("case_budgets", {}).get(profile, 5)
    if type(budget) is not int or not 1 <= budget <= 25:
        raise ValueError("invalid LTP case budget")
    return {"schema": 1, "profile": profile, "programs": names, "case_budget_seconds": budget,
            "manifest_sha256": hashlib.sha256(raw).hexdigest()}
if __name__ == "__main__":
    item = selection(sys.argv[1])
    Path(sys.argv[2]).write_text(json.dumps(item, indent=2) + "\n", encoding="utf-8")
    print("\n".join(item["programs"]))

#!/usr/bin/env python3
"""Judge the real serial output of an official basic program.

This adapter does not judge anything itself. It extracts the output that the
user program produced between the upstream start and end markers, splits it
into lines the way the upstream runner does, and hands it to the unmodified
upstream checker of that program. The verdict of the upstream checker is the
verdict of this script, and the fields the upstream checker returns are printed
as the evidence of the run.

The program is named by the caller. The name selects the upstream checker
module and the upstream marker, both of which follow the upstream naming:
the checker of "write" lives in "write_test.py" and judges the markers of
"test_write". The kernel is never asked which program it runs.
"""

import importlib
import json
import sys
from pathlib import Path

log_path = sys.argv[1]
checker_dir = Path(sys.argv[2])
name = sys.argv[3] if len(sys.argv) > 3 else "write"
manifest = json.loads((Path(__file__).resolve().parents[1] / "tests/regression/basic.json").read_text())
# The upstream executable mkdir_ calls test_mkdir and uses mkdir_test.py.
# This is adapter metadata; neither source tests nor kernel names are changed.
name = manifest.get("aliases", {}).get(name, name)

# The upstream test functions are called "test_<name>", and they print the
# markers with that name.
marker_name = "test_" + name
start_marker = "========== START %s ==========" % marker_name
end_name = manifest.get("end_markers", {}).get(name, marker_name)
end_marker = "========== END %s ==========" % end_name

text = Path(log_path).read_text(errors="replace")

start = text.find(start_marker)
if start < 0:
    print("FAIL: the upstream start marker %r is missing" % start_marker)
    sys.exit(1)
end = text.find(end_marker, start)
if end < 0:
    print("FAIL: the upstream end marker %r is missing" % end_marker)
    sys.exit(1)
# The marker is printed on a line of its own, so the program output starts on
# the next line. The newline that ends the marker line is not part of it.
line_end = text.find("\n", start)
if line_end < 0 or line_end > end:
    print("FAIL: the upstream start marker is not terminated")
    sys.exit(1)
payload = text[line_end + 1:end]
data = payload.splitlines()
print("user output between the upstream markers: %r" % (data,))

sys.path.insert(0, str(checker_dir))
module = importlib.import_module("%s_test" % name)
checker_class = getattr(module, "%s_test" % name)

checker = checker_class()
checker.start(data)
result = checker.get_result()
print("upstream checker result: %s" % json.dumps(result, ensure_ascii=False))
if result["passed"] != result["all"]:
    print("FAIL: the upstream checker rejected the program output")
    sys.exit(1)
print("PASS: the upstream checker accepted the program output")

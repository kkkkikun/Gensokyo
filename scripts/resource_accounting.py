"""Verify the explicit whole-namespace heap audit before deferring heap checks.

Per-family frames/tasks remain independently checked. This is not attribution
of every transient heap delta to the retained filesystem.
"""
import re


def namespace_heap_verified(text):
    active = "Gensokyo: root namespace active: additive RAM, lower files readonly"
    if active not in text:
        return False
    assert text.count(active) == 1, "ambiguous namespace ownership"
    audits = re.findall(r"^Gensokyo: root namespace released: heap=(.+)->(.+) balanced=(true|false)$", text, re.M)
    assert len(audits) == 1, "missing/duplicate final namespace heap audit"
    before, after, balanced = audits[0]
    assert before == after and balanced == "true", "namespace heap did not reclaim"
    assert text.index(active) < text.index("Gensokyo: root namespace released:"), "audit order"
    return True

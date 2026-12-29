"""The shared filter terms (catalog/lists/filters.toml) for the scripts.

`terms("organs", "head of pancreas")` is `["pancreas"]`. The same rules are in
crates/patina-core/src/terms.rs; both are tested on
catalog/lists/filters-examples.json.
"""

import collections
import functools
import re
import tomllib
from pathlib import Path

LIST = Path(__file__).resolve().parents[1] / "catalog/lists/filters.toml"


def key(value):
    """Small letters and digits, with a plus sign kept (ER+ is not ER-),
    without a closing "NOS" (not otherwise specified)."""
    words = re.findall(r"[^\W_]+|\+", value.lower())
    return " ".join(words[:-1] if len(words) > 1 and words[-1] == "nos" else words)


@functools.cache
def _lists():
    out = {}
    file = tomllib.loads(LIST.read_text())
    if file.pop("schema") != 1:
        raise SystemExit(f"{LIST} has another version")
    for name, rows in file.items():
        found = out[name] = collections.defaultdict(list)
        for row in rows:
            for v in [row["term"], *row.get("also", [])]:
                if row["term"] not in found[key(v)]:
                    found[key(v)].append(row["term"])
    return out


def known(kind, value):
    """The terms the list has for a published value; none for a new word."""
    found = _lists()[kind].get(key(value), [])
    if kind != "stains":
        return list(found)
    method, _, target = (s.strip() for s in value.partition(":"))
    if not found and method.startswith("Multiplex") and re.fullmatch(r"\d+ markers?", target):
        found = [method]
    if not found and method in ("IHC", "ISH") and target:
        found = [value]
    methods = [t.split(":")[0] for t in found if ": " in t]
    return list(dict.fromkeys(methods + list(found)))


def terms(kind, value):
    """What a filter offers for a published value: its shared terms, or the
    value itself where the list has none."""
    return known(kind, value) or ([value] if value else [])

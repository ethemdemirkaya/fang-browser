"""Writes crates/fang-html/src/entities.txt from the official entity list.

Usage: python tools/gen_entities.py entities.json
The list is at https://html.spec.whatwg.org/entities.json
"""

import json
import pathlib
import sys

data = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))
lines = []
for name in sorted(key[1:-1] for key in data if key.endswith(";")):
    value = data["&" + name + ";"]["characters"]
    legacy = data.get("&" + name)
    assert legacy is None or legacy["characters"] == value
    # "," marks the old names that also work without a semicolon.
    lines.append(name + ("," if legacy else ";") + value)
assert len(lines) + sum("," in line[:33] for line in lines) >= len(data)
out = pathlib.Path(__file__).parent.parent / "crates/fang-html/src/entities.txt"
out.write_bytes(("\n".join(lines) + "\n").encode("utf-8"))
print(len(lines), "names,", out.stat().st_size, "bytes")

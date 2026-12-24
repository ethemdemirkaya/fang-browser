"""Downloads the HTML parser tests in fixed versions.

Usage: python tools/fetch_html_tests.py <folder>
Then:  FANG_HTML_TESTS=<folder> cargo test -p fang-html --test conformance -- --nocapture

The tree construction tests moved from html5lib-tests to web-platform-tests in 2026.
"""

import json
import pathlib
import sys
import urllib.request

SOURCES = [
    # Repository, commit, folder in the repository, file ending, folder to write.
    ("html5lib/html5lib-tests", "c5495c539ca8a79c3c5107f5f14010bcff9a35d5",
     "tokenizer", ".test", "tokenizer"),
    ("web-platform-tests/wpt", "8746bafe086e036b5e5be028ac200e4a595ef3d0",
     "html/syntax/parsing/resources", ".dat", "tree-construction"),
]


def get(url):
    with urllib.request.urlopen(url, timeout=60) as response:
        return response.read()


target = pathlib.Path(sys.argv[1])
for repository, commit, folder, ending, name in SOURCES:
    out = target / name
    out.mkdir(parents=True, exist_ok=True)
    listing = f"https://api.github.com/repos/{repository}/contents/{folder}?ref={commit}"
    files = [entry["name"] for entry in json.loads(get(listing)) if entry["name"].endswith(ending)]
    for file in files:
        # The names come from the network, so make sure that they stay in the folder.
        assert pathlib.PurePath(file).name == file, file
        raw = f"https://raw.githubusercontent.com/{repository}/{commit}/{folder}/{file}"
        (out / file).write_bytes(get(raw))
    print(len(files), "files in", out)

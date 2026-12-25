#!/bin/sh
# Downloads the part of Web Platform Tests that `crates/fang-app/examples/reftest` runs, always
# from the same commit. `sh tools/wpt.sh FOLDER [css/css-flexbox]...` takes only some areas.
# The files are not part of this repository and only our own engine should open them.
set -eu
commit=a505199f312a5d26a26cc9e79c6d054240ba142b
folder=${1:?usage: sh tools/wpt.sh FOLDER [AREA]...}
shift
if [ $# -eq 0 ]; then
    set -- css/CSS2 css/css-backgrounds css/css-cascade css/css-color css/css-flexbox \
        css/css-grid css/css-overflow css/css-position css/css-tables css/css-text \
        css/css-values css/selectors html/rendering
fi
mkdir -p "$folder"
cd "$folder"
if [ ! -d .git ]; then
    git init -q
    git remote add origin https://github.com/web-platform-tests/wpt
fi
# The first line is for files that tests share. Git for Windows would change paths in arguments.
printf '/%s/\n' fonts images common css/reference css/support css/css-sizing \
    css/filter-effects/reference quirks/reference "$@" |
    git sparse-checkout set --no-cone --stdin
git -c protocol.version=2 fetch -q --depth 1 --filter=blob:none origin "$commit"
git -c advice.detachedHead=false checkout -q FETCH_HEAD

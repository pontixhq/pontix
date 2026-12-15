#!/usr/bin/env bash
# Runs Pontix on the modules of the blind validation rounds and compares
# its findings with the snapshots in regression/snapshots.
#
# usage: regression/run.sh [--update] PONTIX SOURCES
#   PONTIX   the pontix binary to test
#   SOURCES  a directory for the pinned clones (reused between runs)
#   --update rewrite the snapshots instead of comparing
#
# Needs git and python3. The clones come from regression/sources.txt, at
# the commits it pins, so a run only changes when Pontix does.
set -euo pipefail

update=false
if [[ "${1:-}" == "--update" ]]; then update=true; shift; fi
pontix=$(realpath "$1")
sources=$(realpath -m "$2")
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$sources"

clone() {
    local repo=$1 series=$2 commit=$3
    local dir=$sources/$series/$repo url=https://github.com/OCA/$repo
    if [[ $repo == odoo ]]; then
        dir=$sources/odoo-$series
        url=https://github.com/odoo/odoo
    fi
    if [[ "$(git -C "$dir" rev-parse HEAD 2>/dev/null)" == "$commit" ]]; then return; fi
    rm -rf "$dir"
    git init -q "$dir"
    git -C "$dir" fetch -q --depth=1 "$url" "$commit"
    git -C "$dir" checkout -q FETCH_HEAD
}
export -f clone
export sources
grep -v '^#' "$here/sources.txt" | xargs -P 8 -L 1 bash -c 'clone "$@"' _

deps=()
for dir in "$sources"/18.0/*; do deps+=(--deps "$dir"); done
for dir in "$sources"/19.0/*; do deps+=(--deps-to "$dir"); done

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
failed=0
while read -r name modules; do
    [[ -z "$name" || "$name" == \#* ]] && continue
    mkdir -p "$work/$name"
    for module in $modules; do cp -r "$sources/18.0/$module" "$work/$name/"; done
    # Exit status 1 only says the report has errors; the JSON is checked below.
    NO_COLOR=1 "$pontix" plan --from 18.0 --to 19.0 \
        --core-from "$sources/odoo-18.0" --core-to "$sources/odoo-19.0" \
        --addons "$work/$name" "${deps[@]}" --format json > "$work/$name.json" || true
    python3 - "$work/$name.json" > "$work/$name.txt" <<'EOF'
import json, sys

def place(location):
    if not location:
        return "-"
    line = location.get("line")
    return f"{location['root']}:{location['path']}" + (f":{line}" if line else "")

report = json.load(open(sys.argv[1]))
lines = []
for finding in report["findings"]:
    basis = finding.get("basis") or {}
    lines.append(" | ".join([
        f"{finding['code']} {finding['severity']} {finding['scope']} {finding['module']}",
        finding["subject"],
        ", ".join(place(location) for location in finding["locations"]),
        f"{place(basis.get('before'))} -> {place(basis.get('after'))}",
        finding["message"],
    ]))
for notice in report["notices"]:
    lines.append("notice | " + json.dumps(notice, sort_keys=True))
print("\n".join(sorted(lines)))
EOF
    snapshot=$here/snapshots/$name.txt
    if $update; then
        cp "$work/$name.txt" "$snapshot"
        echo "$name: $(wc -l < "$snapshot") lines written"
    elif ! diff -u "$snapshot" "$work/$name.txt" > "$work/$name.diff"; then
        echo "$name: differs from its snapshot"
        cat "$work/$name.diff"
        failed=1
    else
        echo "$name: same"
    fi
done < "$here/rounds.txt"
exit $failed

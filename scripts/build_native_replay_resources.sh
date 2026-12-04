#!/usr/bin/env bash
set -euo pipefail

destination="$1"
mkdir -p "$destination"

build_resource() {
  local name="$1" lock="$2" license="$3"
  local source="$destination/$name.zip" release="$destination/$name"
  python3 -m tools.data_pipeline fetch --lock "$lock" --output "$source"
  python3 -m tools.data_pipeline build --lock "$lock" --source "$source" --license "$license" --output "$release"
  python3 -m tools.data_pipeline verify "$release"
}

build_resource cedict data/sources/locks/cccedict-20260604-mirror7019e1c.json data/licenses/CC-BY-SA-4.0.txt
build_resource unihan data/sources/locks/unihan-17.0.0.json data/licenses/Unicode-3.0.txt

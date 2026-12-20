#!/usr/bin/env bash
# Run `zoni analyze` over the fetched corpus, one root per project, from
# corpus/src (so roots read `date-fns/pkgs/core/src`). Extra arguments go to
# `zoni analyze`, for example `--json`, `--build` or `--prove`.
# ZONI selects the binary (default: target/release/zoni of this checkout).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
zoni="${ZONI:-$here/../target/release/zoni}"
roots=()
while IFS=$'\t' read -r name repo tag commit license_file analyze; do
  roots+=("$name/$analyze")
done < <(awk -f "$here/projects.awk" "$here/corpus.toml")
cd "$here/src"
exec "$zoni" analyze "$@" "${roots[@]}"

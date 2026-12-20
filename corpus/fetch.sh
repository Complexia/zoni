#!/usr/bin/env bash
# Shallow-clone every project in corpus.toml into corpus/src/<name> at its
# pinned tag, and check that it is at the pinned commit. Projects already at
# their commit are left alone. Exits non-zero if any project does not match.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
dest="$here/src"
mkdir -p "$dest"
status=0
while IFS=$'\t' read -r name repo tag commit license_file analyze; do
  if [[ ! "$name" =~ ^[a-z0-9][a-z0-9._-]*$ ]]; then
    echo "error: bad project name '$name'" >&2
    exit 2
  fi
  dir="$dest/$name"
  if [ -d "$dir/.git" ] && [ "$(git -C "$dir" rev-parse HEAD)" = "$commit" ]; then
    echo "ok       $name $tag $commit"
  else
    rm -rf -- "$dir"
    git -c advice.detachedHead=false clone --quiet --depth 1 --branch "$tag" "$repo" "$dir"
    if [ "$(git -C "$dir" rev-parse HEAD)" != "$commit" ]; then
      # The tag moved: fetch the pinned commit itself.
      echo "warning: $name tag $tag is no longer $commit; fetching the commit" >&2
      if ! { git -C "$dir" fetch --quiet --depth 1 origin "$commit" && git -C "$dir" -c advice.detachedHead=false checkout --quiet "$commit"; }; then
        echo "error: cannot fetch $name at $commit" >&2
        status=1
        continue
      fi
    fi
    echo "fetched  $name $tag $commit"
  fi
  if [ ! -f "$dir/$license_file" ]; then
    echo "error: $name has no $license_file" >&2
    status=1
  fi
  if [ ! -d "$dir/$analyze" ]; then
    echo "error: $name has no $analyze" >&2
    status=1
  fi
done < <(awk -f "$here/projects.awk" "$here/corpus.toml")
exit $status

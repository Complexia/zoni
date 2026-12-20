# Print one tab-separated line per [[project]] in corpus.toml:
# name, repo, tag, commit, license_file, analyze.
function flush() {
  if (p["name"] != "") print p["name"] "\t" p["repo"] "\t" p["tag"] "\t" p["commit"] "\t" p["license_file"] "\t" p["analyze"]
  delete p
}
/^\[\[project\]\]/ { flush(); next }
/^[a-z_]+ *= *"/ {
  key = $1
  val = $0
  sub(/^[^"]*"/, "", val)
  sub(/"[^"]*$/, "", val)
  p[key] = val
}
END { flush() }

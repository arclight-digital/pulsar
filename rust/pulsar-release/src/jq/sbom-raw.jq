
  def pkgmap:
    [ .packages[]? | select(.versionInfo != null and .name != null)
      | {key: .name, value: .versionInfo} ] | from_entries;
  ($old[0] | pkgmap) as $o |
  ($new[0] | pkgmap) as $n |
  {
    added:   [ $n | to_entries[] | select($o[.key] == null)
               | {name: .key, version: .value} ] | sort_by(.name),
    removed: [ $o | to_entries[] | select($n[.key] == null)
               | {name: .key, version: .value} ] | sort_by(.name),
    changed: [ $n | to_entries[] | select($o[.key] != null and $o[.key] != .value)
               | {name: .key, from: $o[.key], to: .value} ] | sort_by(.name)
  }
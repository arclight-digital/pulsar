
  $raws[0] as $raw | $dirs[0] as $dir |
  ($raw.changed | map(. + {direction: ($dir[.name] // "changed")})) as $changed |
  {
    generated: $generated,
    from: {ref: $from_ref, digest: $from_digest},
    to:   {ref: $to_ref,   digest: $to_digest},
    summary: {
      added:      ($raw.added   | length),
      removed:    ($raw.removed | length),
      upgraded:   ($changed | map(select(.direction == "upgraded"))   | length),
      downgraded: ($changed | map(select(.direction == "downgraded")) | length),
      changed:    ($changed | map(select(.direction == "changed"))    | length)
    },
    added:   $raw.added,
    removed: $raw.removed,
    changed: $changed
  }
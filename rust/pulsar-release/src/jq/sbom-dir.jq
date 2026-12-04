split("\n") | map(select(length > 0) | split("\t"))
                            | map({key: .[0], value: .[1]}) | from_entries
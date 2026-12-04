# shellcheck shell=bash
# git.sh -- git on a project's files from the host.
#
# An agent writes the project while Pulsar runs git on it: snapshots at
# every turn, diffs for the Agents app, the work handed to another machine.
# git runs commands out of a repository's own files (a hook, core.fsmonitor,
# an external diff, a submodule's config), and finds the repository by
# searching up from a folder, where an agent can make one of its own or
# point .git/commondir somewhere else. So every such call goes through
# ugit, which names the repository from the files and turns those off.
# tests/pulsar.bats holds the CLI to that: a bare `git` in cli/lib carries
# a "# host-git:" note saying why it is not ugit.

# worktree_dirs <wt>: "common git directory <TAB> its own git directory",
# when wt is a linked worktree (git worktree add), wherever it is. Read from
# the files, not by asking git, and every link checked both ways: a
# worktree whose pointers have been bent is not one.
worktree_dirs() {
    local wt=$1 line gd common main back
    [ -f "${wt}/.git" ] && [ ! -L "${wt}/.git" ] || return 1
    line=$(head -n 1 "${wt}/.git"); gd=${line#gitdir: }
    [ "$gd" != "$line" ] || return 1
    case "$gd" in /*) ;; *) gd="${wt}/${gd}" ;; esac
    gd=$(realpath -e "$gd" 2>/dev/null) || return 1
    [ -f "${gd}/commondir" ] && [ -f "${gd}/gitdir" ] || return 1
    common=$(head -n 1 "${gd}/commondir")
    case "$common" in /*) ;; *) common="${gd}/${common}" ;; esac
    common=$(realpath -e "$common" 2>/dev/null) || return 1
    [ "$(basename "$common")" = .git ] && [ "$(dirname "$gd")" = "${common}/worktrees" ] || return 1
    back=$(head -n 1 "${gd}/gitdir")
    [ "$(realpath -m "$back")" = "${wt}/.git" ] || return 1
    main=$(dirname "$common")
    [ -d "${main}/.git" ] && [ ! -L "${main}/.git" ] || return 1
    printf '%s\t%s\n' "$common" "$gd"
}

# worktree_main <wt>: "main checkout <TAB> git directory", when wt is a
# linked worktree that lives INSIDE its main checkout (where `agent run
# --worktree` puts them), so the sandbox can show that checkout and start
# the agent in the worktree.
worktree_main() {
    local m main
    m=$(worktree_dirs "$1") || return 1
    main=$(dirname "${m%%$'\t'*}")
    case "${1}/" in "${main}/"?*) printf '%s\t%s\n' "$main" "${m#*$'\t'}" ;; *) return 1 ;; esac
}

# ugit <top> <git args>: git on a project's files from the host, while an
# agent (sandboxed or not, maybe running) can write them. Nothing it would
# take from the repository's own files runs a command: the repository is
# <top>/.git itself, found from the files and not by git's search (a
# .git/commondir there is not followed, a sub-folder's .git is not taken
# for it; a linked worktree's, checked both ways (worktree_dirs), is); no fsmonitor, hooks, external diff or submodule
# recursion. With .git/config read-only in the sandbox (sandbox_git_mounts),
# the config git reads is the user's.
#
# What it can't turn off by name: a clean or smudge filter. .gitattributes
# (the agent's to write) only names a driver; the command is config's
# (filter.<name>.clean), and config is the user's, so git-lfs's still runs.
# commit-tree signs nothing whatever commit.gpgSign says.
UGIT_SAFE=(-c core.fsmonitor=false -c core.hooksPath=/dev/null -c diff.external= -c diff.ignoreSubmodules=all
           -c submodule.recurse=false -c status.submoduleSummary=false -c protocol.allow=never
           -c core.sshCommand=false -c credential.helper= -c core.askPass=false)
ugit_dirs() {
    local top=$1 m line gd
    if [ -d "${top}/.git" ] && [ ! -L "${top}/.git" ]; then
        UGIT_DIR="${top}/.git"; UGIT_COMMON=$UGIT_DIR
    elif m=$(worktree_dirs "$top"); then
        # a linked worktree, inside its main checkout or not
        UGIT_DIR=${m#*$'\t'}; UGIT_COMMON=${m%%$'\t'*}
    elif [ -f "${top}/.git" ] && [ ! -L "${top}/.git" ]; then
        # a submodule's or --separate-git-dir's: that folder, alone
        line=$(head -n 1 "${top}/.git"); gd=${line#gitdir: }
        [ "$gd" != "$line" ] || return 1
        case "$gd" in /*) ;; *) gd="${top}/${gd}" ;; esac
        gd=$(realpath -e "$gd" 2>/dev/null) && [ -d "$gd" ] || return 1
        UGIT_DIR=$gd; UGIT_COMMON=$gd
    else
        return 1
    fi
}
ugit() {
    local top=$1; shift
    local UGIT_DIR UGIT_COMMON
    ugit_dirs "$top" || { printf 'fatal: not a git repository: %s\n' "$top" >&2; return 128; }
    # host-git: the wrapper itself
    GIT_DIR=$UGIT_DIR GIT_COMMON_DIR=$UGIT_COMMON GIT_WORK_TREE=$top git -C "$top" "${UGIT_SAFE[@]}" "$@"
}

# undo_top <dir>: the top of the repository a folder is in, found by git's
# own search (so not proof against a repository an agent made inside it;
# session_top keeps the one a session started in).
# host-git: git's search, with ugit's options; runs nothing
undo_top() { git -C "$1" "${UGIT_SAFE[@]}" rev-parse --show-toplevel 2>/dev/null; }

#!/bin/sh
hook=${0##*/}
own=${0%/*}

common=${GIT_DIR:-.git}
[ -d "$common/objects" ] || common=$(git rev-parse --git-common-dir)
theirs=$common/hooks
while IFS= read -r dir; do
  [ -z "$dir" ] || [ "$dir" -ef "$own" ] || theirs=$dir
done <<EOF
$(git config --type=path --get-all core.hooksPath)
EOF
theirs=$theirs/$hook
[ -f "$theirs" ] && [ -x "$theirs" ] || theirs=

refuse() {
  cat >&2 <<EOF
OpenResearch stopped this command: $1

Runs record the commits they used, so agents can't amend, rebase, reset away or delete commits on a branch in this project.

Do this instead:
- To fix or undo something, make a new commit. \`git revert\` undoes an earlier one.
- To try a different version, start a child experiment with \`orx create-experiment\`.
- To combine branches, use \`git merge\`.
${2-}
EOF
  exit 1
}

guarded() {
  [ "${ORX_GIT_GUARD-}" != off ] || return 1
  [ ! -e "${ORX_GIT_GUARD_REPO-}" ] || [ -z "$common" ] || [ "$common" -ef "$ORX_GIT_GUARD_REPO" ]
}

check_updates() {
  leaving=
  while read -r old new ref; do
    case $ref in refs/heads/*) ;; *) continue ;; esac
    case $new in ref:*) continue ;; esac
    now=$(git rev-parse --verify --quiet "$ref") || continue
    [ "$now" != "$new" ] || continue
    case $new in
      *[!0]*)
        git merge-base --is-ancestor "$now" "$new"
        case $? in
          0) ;;
          1) refuse "it would remove commits from ${ref#refs/heads/}." "
The branch did not move, but a reset or an abort may already have changed the index and files. Check \`git status\`. \`git reset\` restores the index and keeps your files. \`git reset --hard HEAD\` restores both and discards uncommitted edits." ;;
          *) refuse "Git couldn't compare the old and new commits of ${ref#refs/heads/}." ;;
        esac
        ;;
      *)
        grep -qxF "$old $ref" "$common/packed-refs" 2>/dev/null && continue
        leaving="$leaving $ref"
        ;;
    esac
  done
  for ref in $leaving; do
    case $ref in refs/heads/orx/*) refuse "it would delete or rename the experiment branch ${ref#refs/heads/}." ;; esac
    kept=
    for holder in $(git for-each-ref --contains "$ref" --format='%(refname)' refs/heads); do
      case " $leaving " in *" $holder "*) ;; *) kept=$holder; break ;; esac
    done
    [ -n "$kept" ] || refuse "it would delete or rename ${ref#refs/heads/}, and no other branch has its commits."
  done
}

check_rebase() {
  tip=${2-$(git symbolic-ref --quiet HEAD)} || return 0
  git show-ref --verify --quiet "refs/heads/${tip#refs/heads/}" || return 0
  replayed=$(git rev-list -n 1 "$1..$tip" 2>/dev/null) && [ -z "$replayed" ] ||
    refuse "it would replace the commits on ${tip#refs/heads/}."
}

case $hook in
  pre-rebase) ! guarded || check_rebase "$@" ;;
  reference-transaction)
    if [ "$1" = prepared ] && guarded; then
      updates=$(cat)
      case $updates in *refs/heads/*) check_updates <<EOF ;; esac
$updates
EOF
      [ -n "$theirs" ] || exit 0
      printf '%s\n' "$updates" | "$theirs" "$@"
      exit
    fi
    ;;
esac
[ -z "$theirs" ] || exec "$theirs" "$@"

#!/usr/bin/env bash
# Brings a branch from before the ui/src move up to date with it.
# Usage, from the branch with nothing uncommitted: see the description of pull request 1607.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
[ -z "$(git status --porcelain)" ] || { echo "Commit your changes first, or stash them with git stash -u." >&2; exit 1; }

move="${1:-$(git log -1 --format=%H --diff-filter=A origin/main -- ui/src/api/api.ts)}"
before="$move^"
scripts=f17e32391e011c0b243d1a5441bae47bfc65cd00
tools="$(mktemp -d)"
trap 'git worktree remove --force "$tools/before" 2>/dev/null || true; rm -rf "$tools"' EXIT
git show "$scripts:scripts/move-ui-src/move.py" > "$tools/move.py"
git show "$scripts:scripts/move-ui-src/map.tsv" > "$tools/map.tsv"

git merge --no-edit "$before" || { echo "Resolve these conflicts, commit, then run this again." >&2; exit 1; }
python3 "$tools/move.py" .
git diff --cached --quiet || git commit -qm "chore: move ui/src into folders"

git worktree add -q --detach "$tools/before" "$before"
python3 "$tools/move.py" "$tools/before"
base="$(git commit-tree "$(git -C "$tools/before" write-tree)" -p "$before" -m base)"
if tree="$(git merge-tree --write-tree --merge-base="$base" HEAD "$move")"; then
  git merge -q --ff-only "$(git commit-tree "$tree" -p HEAD -p "$move" -m "Merge the ui/src move")"
  echo "Done. Put any file still loose in ui/src where AGENTS.md says, then run pnpm lint."
else
  echo "$tree" >&2
  exit 1
fi

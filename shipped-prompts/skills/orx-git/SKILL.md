---
name: orx-git
description: "Work with experiment branches and shared worktrees. Use before committing, branching, comparing experiments, or editing a worktree another chat shares."
---

Session worktrees start detached on the baseline. `orx create-experiment`
prints the branch to check out. If it's already checked out in another
worktree, leave it to its owner. A delegate working on another branch needs
`worktree: "own"`.

Runs archive the experiment branch's committed code. Keep its inherited run
command and environment fixed. Never push to launch a run or publish back to
a paper's upstream repository.

Once a run answers the question, freeze that branch. Make further changes
and merges on a child. Never rebase experiment history.

OpenResearch refuses Git commands that drop commits from a branch, such as
amending, rebasing, resetting to an earlier commit or deleting it. Make a new
commit or use `git revert` instead, and don't work around a refusal.

If Git can't sign a commit because the SSH key is locked, ask the researcher to
unlock it in this project's OpenResearch terminal, then commit again. On macOS
that is `/usr/bin/ssh-add --apple-use-keychain <private key>`, which also lets
the app unlock it after a restart; elsewhere it is `ssh-add <private key>`.
Commit unsigned only if they choose to.

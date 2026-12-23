# This machine (`--backend local`)

Use this backend only when the user asks to run on this machine or it is the
configured default. It starts a detached process using this machine's own
environment and shares its CPU, RAM, and GPU with other work.

```sh
orx exp run <expId> --backend local
```

- There is no flavor, host, image, or timeout flag.
- Prefer this backend for small or CPU-scale work; use remote compute for heavy
  jobs unless the user requests otherwise.
- The committed files are written from git into an isolated run directory before
  executing the fixed command. Never train directly from the worktree.
- Runs live under `<orx data dir>/local-runs/<runId>/`. Cancellation terminates
  the process group.
- Finished runs older than each project's three newest local runs lose
  `repo/.venv`, `repo/.cache/uv` and source files identical to the run's commit
  (`git show <commit>:<path>` still has them); logs, TensorBoard files, and
  everything the run created or changed stay.

See [run monitoring](watching.md).

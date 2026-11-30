---
name: orx-project-admin
description: "Share, publish, import or rename a project, move a chat into one, and look up ids. Use when the user asks for any of these, or you need a project, experiment, run or org id."
---

## Ids

Project commands act on this chat's project when you leave out its id;
experiment commands take an experiment id and run commands a run id. Don't mix
them.

```sh
orx projects [--json]                 # project ids
orx project view [projectId] [--all]  # details and the experiment tree, with experiment ids
orx runs [projectId] [--experiment <expId>]  # run ids, newest first
orx orgs [--json]                     # org ids for OpenResearch compute (needs login)
```

## Rename or set the run command

`orx project edit [projectId] [--name "<name>"] [--run-command "<cmd>"]`. New
experiments inherit the run command; `--run-command ''` clears it.

## Move a chat into another project

When the user asks to bring a chat into a project that already exists, run
`orx project move --project <projectId> [--chat <chatId>]` from this chat;
`--chat` defaults to this one. The user reviews the move in this chat. The
chat takes the chats it delegated to along, its worktree keeps every file and
commit on a history of its own, and its artifacts are copied into the
project's. Experiments run before the move stay where they were.

## Share, publish and import

Only when the user asks. `orx project share [projectId]` saves the project's
code, experiment tree, finished runs, logs, artifacts and every chat as a
`.orx` file for a collaborator (`--out <file>`; narrow chats with
`--chat <chatId>`, repeatable, or drop them with `--no-chats`; `--no-logs`
and `--no-artifacts` leave those out). Add `--publish` only when the user asks for a
link: it uploads the file to openresearch.sh, which anyone with the link can
open, and publishing again updates the same link.
`orx project unpublish [projectId]` deletes the link and its file.

`orx project import <file.orx | link> [--path <dir>]` opens a shared file or an
`openresearch.sh/p/...` link as a new local project with its tree, runs and
chosen chats.

## Sign-in

Local project, experiment and run commands need no sign-in. OpenResearch
compute, instances, publishing and account commands need `orx login`
(`--device` prints a link and code to approve on another device, the default
over SSH); `orx logout` removes the stored token. When a command reports
`Not logged in`, ask the user to run `orx login`.

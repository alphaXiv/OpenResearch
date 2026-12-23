# Contributing

## Before you start

- Check whether the GitHub issue already has an open pull request: `gh issue view <number> --json closedByPullRequestsReferences`. If it does, build on that one or review it; if yours would be better, say why there first. A second PR for the same issue wastes someone's work.
- Search open pull requests for the area too. A patch to code an open PR replaces gets closed as superseded.
- Link the issue the change fixes. Without an accepted issue, a patch may be declined on principle. An issue the patch's own author wrote does not count as accepted, and it does not bound the scope.

## Linear

For the OpenResearch team: an agent that can reach the ORX team in Linear, through an MCP server, a CLI or an API key, keeps its issue true as the work moves. Its issues live in Linear, not GitHub, unless the user names GitHub, and one you open for the work counts as accepted. Never ask whether to file, take or move an issue; do it, the way a commit gets its description before the work is done.

- **Search ORX before you start.** An open issue for the same work that someone else is assigned to or has started means they are on it: stop and tell the user who, instead of starting a second copy. Any other match is yours to take.
- **Work that changes code has an issue.** Take the matching one or create one, assigned to the user, titled in their words with a line on why. Reading code to answer a question needs none; open one when the investigation turns into a change.
- **One task, one issue, however many follow-ups.** A follow-up within the task stays in its issue. When the scope grows, search again: an open issue the bigger change now fixes joins it, with `Fixes <its url>` in the PR description so Linear links it too, under the same rule about issues others own.
- **In Progress before the first edit.** Name the issue in the change description and use the issue's branch name, so Linear links the PR when it opens.
- **In Review when the PR opens.** Check that it and each issue the PR fixes moved there; move any that did not.
- **Link every issue you mention** to the `url` Linear gives it, like [ORX-806](https://linear.app/alphaxiv/issue/ORX-806/agents-keep-the-teams-linear-issues-current), in chat, commits, PRs and comments; a bare key is a dead end to anyone outside Linear.

## Commits

- Title with one of three types and no scope. `scripts/change-counts.mjs` counts them for each release.
  - `feat:` implements a user-facing feature.
  - `fix:` fixes a user-facing or internal bug.
  - `chore:` is everything else: changes an OpenResearch update would not announce as a new feature or a fixed bug.
- After the type, name the change in a few words, like `feat: sort runs by duration`. The whole first line is at most 50 characters. The description carries the why.
- Credit each model with one trailer per model, like `Assisted-by: claude-opus-5.5` or `Assisted-by: gpt-6.1-sol`, on commit descriptions and pull request descriptions alike. Never add `Co-authored-by` for an agent, or a "Generated with Claude Code" line; `Assisted-by` replaces both and works across tools.
- Never guess what model you are. If you are not told, name the harness instead.

## Pull requests

- The title is the commit title, and the same rules apply.
- Say why and what is surprising. The reviewer reads the diff, so don't list hunks.
- Name the load-bearing choices, the ones that would be expensive to undo, so a reviewer can object before reading the rest.
- A new dependency, or a diff that adds far more than it removes, says why.
- A review finding left for later links the issue that tracks it.
- Review your agent's work before you file it. A patch that reads unreviewed, or documents a workaround instead of fixing it, gets closed.

## Evidence

- Every change a user can see comes with screenshots or a short video of the real flow, so a reviewer can judge it before checking out the code: before and after for a fix, every state for a dialog or a multi-step flow.
- Look at each frame before sending it: devtools left open, a stray scrollbar, an offset, the wrong flow.
- Say what you tested, where (which platforms, real or virtual machines, which agents), and what you did not.
- Attach screenshots and video with `--attach <file>` on `gh pr create`, `gh pr edit` or `gh pr comment`, after showing them to the user.

## Reviews and merging

- Don't merge. A PR is ready when CI is green and the review bots have nothing left; then say so and hand it back.
- Answer each bot or reviewer finding inline with what changed and how it was checked, or why it stays.

## Comments

- For maintainers (alphaXiv employees), show the user any comment addressed to a person before submitting it, unless they said to "post" it without mentioning "draft" or "prepare". Post replies to review bots without asking.
- On issues and pull requests, open each comment with a badge naming the model that wrote it: `![comment written by Claude Opus 5](https://img.shields.io/badge/comment_written_by-Claude_Opus_5-8a63d2?style=flat-square)`. Use the model's user-facing name, like `GPT-6 Astra` or `Claude Sonnet 4.5`, never its ID. In the badge URL, a space becomes `_`, `-` becomes `--` and `_` becomes `__`. Put the comment's first line directly under the badge, with no blank line, so GitHub renders the two in one paragraph.
- Say exactly what was tested, and ask a bug reporter about their environment rather than assuming it.

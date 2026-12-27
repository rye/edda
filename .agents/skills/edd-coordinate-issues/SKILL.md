---
name: edd-coordinate-issues
description: Coordinate several workers across a set of Eddington GitHub issues, decide what runs in parallel, and arrange dependent or overlapping changes into a stack of pull requests that merges in chunks. Use when asked to work through many issues at once, not for one issue or a couple of unrelated ones.
---

# Coordinate several Eddington issues

The thread the user is talking to is the coordinator. It owns the plan, the
stack and its history. Workers each own one issue and follow
[edd-implement-issue](../edd-implement-issue/SKILL.md).

Settle permissions first: whether this run may create worktrees, start workers,
push branches and open PRs, and whether it may merge. Without permission to
merge, stop at "ready to merge". Deployment, imports and server restarts always
need their own permission.

## Plan

1. List the open issues in scope. Leave out those that are covered, blocked or
   need a decision, and say why.
2. Compare the rest for dependencies and likely file overlap. Include shared
   files that collide without looking related: migration numbers, lockfiles,
   generated files, route and tool registries.
3. Sort each pair of issues:
   - **Wait:** one needs an interface, type or migration the other adds. Start
     it from the other's branch once that interface is settled; it need not be
     merged.
   - **Parallel, then stack:** independent, but touching nearby code. Start both
     from the same base and order them afterward.
   - **Separate:** no real overlap. Open an ordinary PR to `main`.
4. Order each stack by dependency first. Then put small, certain changes at the
   bottom and risky or slow-to-review ones at the top. Every PR must build and
   pass on its own with only the PRs below it.
5. Show the user the plan before starting workers.

Start with about three workers and at most five unmerged PRs in a stack. Overlap
is a guess until code exists: check it again against the real diff whenever a
worker finishes, and reorder if needed.

## Brief workers

Give each worker the issue, its base commit, its branch, its own worktree and
build output directory, the files it may touch, any reserved migration number,
and what neighboring workers are changing. A worker commits locally and returns
its branch, commit and test evidence. It does not restack, push or merge.

Review each result against the issue's acceptance criteria before adding it to a
stack.

## Build and restack

Only the coordinator changes a stack. Use the `gh stack` extension; if it is
missing, ask before installing it. `gh stack init` adopts existing branches from
bottom to top, `gh stack submit` opens the PRs, and `gh stack view --json` shows
the state. Replace generated PR titles and bodies with ones that follow
`AGENTS.md`.

Restack only when a lower PR changes, `main` conflicts with or breaks the stack,
or a chunk is about to merge and needs it. Each restack reruns CI for every
rewritten PR.

1. Wait until no worker is editing a branch in the stack, and have worktrees
   release those branches. Git won't rebase a branch checked out elsewhere.
2. Record the tip and base of every branch.
3. Run `gh stack rebase`, or add `--no-trunk` to leave `main` out. Don't use
   `gh stack sync` here: it pushes before the result can be checked.
4. Resolve trivial conflicts directly. Send a conflict that involves behavior to
   the worker whose PR is being replayed, with the lower PR's diff and intent.
   If that worker is gone, brief a new one with the issue and both diffs. The
   worker proposes the resolution; the coordinator applies it and continues.
   Use `gh stack rebase --abort` to restore every branch.
5. Compare each branch's old and new commits with `git range-diff`. Explain every
   difference, and make sure no commit was dropped or duplicated.
6. Run focused checks on the changed layers, then `gh stack push`. It updates
   branches one at a time, so confirm that all of them moved. If one is rejected,
   find out who changed it before trying again.

## Merge in chunks

A chunk is a run of PRs from the bottom up. It is ready when each PR in it passes
CI at its current commit, its review findings are settled, and the combined diff
at its top has been read for changes that merge cleanly but disagree in behavior.

With permission to merge, run `gh stack merge <top-PR-of-chunk> --merge --yes`.
It merges everything up to that PR, or nothing. Always name the PR: without one,
the command takes the whole stack. Merge commits keep the tested commits intact
for the branches above.

Afterward, fetch and check whether GitHub rewrote the remaining branches before
touching them. Watch CI on `main`: branches need not be up to date to merge, so
this is the first run that includes unrelated work. If it fails, stop merging and
fix that first. Verify that the intended issues closed; upper PRs did not start
out targeting `main`, so don't assume their closing references worked.

## Hand off

Keep the state in GitHub, not only in the conversation: the stack, PR
descriptions and native issue links should let another coordinator continue.
Report what merged, what is ready, what is waiting and on what, any failed
checks, and the operator steps that remain. Remove only worktrees this run
created, after confirming that they hold no unsaved work.

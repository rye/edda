---
name: edd-implement-issue
description: Pick up one Eddington GitHub issue, implement its acceptance criteria, verify it, and hand off a focused pull request. Use when asked to choose or implement an issue, not to plan an entire backlog.
---

# Implement one Eddington issue

1. **Check readiness.** Read `AGENTS.md`, the issue, and its acceptance criteria.
   If asked to choose, pick one open, actionable issue. Check linked PRs,
   assignees and active work, native blockers, and the project status if
   available. If the issue is already covered, blocked, or needs a maintainer
   decision, stop and report what would unblock it. A label is not permission
   to act. If readiness details are unavailable, say what you could not verify.
2. **Set the boundary.** Check the branch and working tree, and inspect the
   relevant code, tests, and repository skills. Name the files you expect to
   touch and check for overlap with other branches or agents. Use a dedicated
   branch from the agreed base. Preserve unrelated edits; coordinate real
   overlap before editing instead of starting competing work.
3. **Build and verify.** Make the smallest change that meets the criteria.
   Use [verification routing](../../../docs/AGENT-CONTEXT.md#verification)
   and the relevant existing checks or `mise` tasks. Keep routine checks
   database-free. Use synthetic fixtures and run an opt-in local PostgreSQL
   check only when applicable and authorized. Match each criterion to evidence;
   name any check you could not run. Do not use private data, start services,
   import, deploy, or merge without separate authorization.
4. **Hand off.** Inspect the diff and report the change, checks, and remaining
   work. If authorized to open a PR, keep it focused and use `Closes #N`
   only if it satisfies the whole issue; otherwise use `Part of #N` and
   say what's left. Follow `AGENTS.md` for issue, dependency, and project
   updates. Do not change unrelated issues or open another PR for the same work.

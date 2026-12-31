# Working agreements

## Start here

- Check `git status --short`, the branch and checkout before editing. Preserve
  unrelated work. Work in this checkout unless the user requests another.
- Read [agent context](docs/AGENT-CONTEXT.md) for task routing and current versus
  proposed storage. Read only the linked documents relevant to the task.
- For data questions, use [edd-query-data](.agents/skills/edd-query-data/SKILL.md).
  For schema/import work, use
  [edd-data-model](.agents/skills/edd-data-model/SKILL.md). For dump inventory
  and capacity work, use [edd-datasets](.agents/skills/edd-datasets/SKILL.md).
  These repository skills can be read directly by agents without skill discovery.
- For scoped Rust API design and documentation review, use
  [edd-api-review](.agents/skills/edd-api-review/SKILL.md).
- To make functions easier to read, or to find the ones that need it, use
  [edd-readability](.agents/skills/edd-readability/SKILL.md).
- To pick up and implement a GitHub issue, use
  [edd-implement-issue](.agents/skills/edd-implement-issue/SKILL.md).
- To work through many issues with several agents or a stack of PRs, use
  [edd-coordinate-issues](.agents/skills/edd-coordinate-issues/SKILL.md).
- For colony development, market-link design, outfitting or local construction
  supply, use [edd-colonisation](.agents/skills/edd-colonisation/SKILL.md) and the
  [mechanics reference](docs/COLONISATION.md). Recover earlier selections from
  available chat history before asking the user to repeat them.

## Evidence and operations

- Keep implemented code, test evidence, loaded data and running service behavior
  distinct. A successful build does not activate it; a completed source scan does
  not establish a complete index or geographic survey.
- Prefer bounded MCP/API reads for game questions. Public commodity results and
  private captured market history are separate in this checkout; check applicable
  snapshots before recommending purchases. Preserve source timestamps and identity.
- Do not bulk-load the live database, migrate/cut over services, or retire source
  artifacts based solely on authorization to implement code. Prepare the exact
  scope, budget, command and recovery procedure for operator approval when needed.
- Keep `.eddington` credentials, raw journals, companion envelopes and private scope
  evidence out of tracked documentation. Use aggregate metadata and synthetic
  examples. Do not print token files or credential-bearing connection strings.
- Use focused checks appropriate to the change; see
  [verification routing](docs/AGENT-CONTEXT.md#verification). Tests that launch
  servers still need the server consent below unless already authorized in the
  current task. Do not treat another conversation's fixture permission as global.

## GitHub issues

Write for a maintainer deciding whether to pick up the work. Use a short title
that names one concrete change. Put one independently verifiable outcome in
each issue; keep related steps together if they only make sense as one change.

File changes to the software, tests, or durable documentation that another
contributor can implement and verify without access to the maintainer's
computer, network, or private data. Use portable reproduction steps or
fixtures. Keep one-off setup, validation of a particular deployment, device
names, dated local progress, and handoff notes in private session state.
If a local obstacle exposes a general gap, file the reusable change, not
the machine-specific task.

- **Problem or change:** Say what is missing, wrong, or worth changing, and why
  it matters. Link the current code, failing check, or decision that supports
  it. For a bug, state expected and observed behavior.
- **Approach:** Outline the smallest useful change. Name relevant boundaries,
  dependencies, or open decisions; mark proposals as proposals.
- **Acceptance criteria:** List observable results and how to verify them.
  Say what needs a fixture, real data, or an operator check when it matters.

Before filing, check current code and tests, existing issues (including closed
ones), and open PRs. Use old plans as leads, not as proof work is still open.
Don't file completed work, duplicate issues, or vague cleanup. Amend a matching
issue only when authorized. If the next action or evidence is unclear, keep it
in the review list instead of filing it. Keep private inputs and credentials
out of issues; don't assume filing authorizes an import or rollout.

### Keep related work current

- When a change alters another issue's scope, status, acceptance criteria, or
  blocker, update that issue with what changed and what's left. Link the evidence;
  skip routine progress comments. Use GitHub's **Blocked by** and **Blocking**
  links for real prerequisites. Update the existing Project item, if there is
  one, instead of tracking the same status in two places.
- On PRs targeting the default branch, use `Closes #123` only when merging the
  PR will satisfy the whole issue. For partial work, use `Part of #123`, say
  what's left, and leave the issue open. If an operator step remains, say so.
- During review, check each closing link against the issue's acceptance criteria
  and the latest PR evidence. Downgrade incomplete closing links to plain
  references before merge. After merge, verify the intended issues closed and
  update affected dependencies or Project status as needed.

## Formatting

- Use tabs for code indentation. Preserve syntactically required whitespace and
  indentation inside literal data.
- Rust formatting uses the checked-in `rustfmt.toml` (`hard_tabs = true`). Run
  `cargo fmt --all` after Rust edits.

## Server ownership

- Do not start or restart a server without the user's explicit consent.
- The user manages the running Eddington server and can restart it themselves.
- Build and test authorized changes, then report when the user's server needs
  a restart. Do not activate changes by launching a replacement server, including
  in an agent-owned terminal or background session.
- Do not stop a running server unless the user explicitly asks.

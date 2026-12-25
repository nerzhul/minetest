# Rules for Agents and Contributors

## Language
Write all repository content in English, including code, comments,
documentation, tests, and commit/PR messages.

## Development and verification
- Work autonomously within the requested scope. A "task" means the requested
  outcome, not an individual edit, test run, or subtask; do not stop between
  them.
- For Rust, run `cargo fmt`, `cargo build --all-targets` (and `--all-features`
  when relevant), `cargo clippy`, and `cargo audit` before delivery or commit.
  Builds must have zero warnings.
- Run the relevant tests. If a failure requires choosing between changing code
  or tests without user direction, ask before changing either. Never disable
  or skip tests unless explicitly requested.
- Keep code self-explanatory. Comment only non-obvious intent, pitfalls,
  non-trivial decisions/references, and security invariants. HTML, CSS, and
  JS/TS files must have no comments.

## Commits and Git
- Use a Conventional Commit title of at most 120 characters with no trailing
  period. Separate it from a body of at most 5 sentences and 450 characters by
  a blank line.
- Never push. Pushing is always a manual user action.
- Do not commit, tag, rebase, amend, force-push, or otherwise mutate Git state
  without an explicit user instruction for that action. A feature request does
  not authorize a commit.
- At the end of a task, leave changes uncommitted and summarize the diff.
  Commit only after a separate explicit commit instruction.
- Preserve the configured Git identity. When the user requests a commit, add
  the appropriate `Co-authored-by:` trailer without changing `user.name` or
  `user.email`.
- Do not rewrite published history without explicit instruction.

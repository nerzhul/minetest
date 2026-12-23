# Rules for Agents and Contributors

This document defines the working rules that every agent (human or AI) must follow when contributing to this repository.

## 1. Language

All content produced in this repository must be written **in English**, including but not limited to:

- Commit messages (title and body).
- Source code, identifiers, strings, and inline comments.
- Documentation files (Markdown, READMEs, specs, etc.).
- Pull request and issue descriptions.
- Test names, assertions, and error messages.

Do not mix languages. When a feature originates from a non-English request or discussion, translate it before committing. Translations of existing documentation may be added later in a dedicated, clearly named file (e.g. `README.fr.md`), but the canonical version is always the English one.

## 2. Commit Convention

Before committing any change:

- Ensure code is properly tested
- run `cargo fmt`
- run `cargo build --all-targets` (and `--all-features` when relevant) with **zero warnings** — warnings are treated as errors; do not introduce code that compiles with `warning:` output under any default feature set the touched code is built with. Fix the warning at its source rather than silencing it (`#[allow(...)]` is only acceptable when explicitly justified in a comment and approved during review).
- run `cargo clippy` (if applicable) and resolve every reported lint
- run `cargo audit`

Commits must follow a strict format so the history stays readable and usable.

- **Title (first line)**:
  - Explicit: it must describe what the commit does, not just "update" or "fix".
  - **Maximum 120 characters**.
  - Single line, no trailing period.
- **Description (body)**:
  - **Maximum 5 sentences**.
  - **Maximum 450 characters** in total.
  - Explain the **why** more than the **what** when relevant.
  - Separate the title from the body by a blank line, per standard Git convention.

Example:

```
feat: add user authentication via OAuth2

Implements OAuth2 login flow to replace the legacy password-based auth.
Tokens are stored in HTTP-only cookies for better security. Adds unit tests
covering the success and failure paths. No breaking change on existing
public API.
```

## 3. Unit Tests

Unit tests are an integral part of the delivered work. They must be **run systematically** once the current task is finished, before considering the work done.

- Run the test suite appropriate for the project (`cargo test`, `pytest`, `npm test`, etc.) at the end of the work.
- Any failing test must be analyzed before moving on.
- **Arbitration between fixing the code or fixing the tests**:
  - If the user has not explicitly stated which solution to favor, **ask them** before changing anything.
  - Never assume that either the production code or the test is "obviously" the source of the bug: both hypotheses must be presented to the user.
- Do not disable, delete, or skip a test to make it pass, unless the user explicitly asks for it.

## 4. Code Quality and Comments

Code must be **self-explanatory** as much as possible: clear variable, function, and structure names, short functions, single responsibility.

A comment is required as soon as one of these cases applies:

- The intent of the code is not immediately obvious when reading it.
- There is a known pitfall, limitation, or counter-intuitive behavior.
- A non-trivial technical decision was made (workaround, dependency bug circumvention, etc.).
- An external reference is required (issue number, link to a spec, etc.).

On the contrary, avoid comments that:

- Repeat what the code already says ("increment i by 1" above `i++`).
- Comment on code that has been removed or disabled for a long time.
- Serve as a personal journal ("TODO: redo later" without context).

Zero comments must be present in HTML, CSS or JS files.

## 5. Commit Authorization and Authorship

**The single most violated rule in this codebase. Read this section twice before running `git commit`.**

- **The agent never pushes. Pushing is exclusively the user's manual action.** Even when the user authorises a commit, the agent must stop after `git commit` and wait for the user to run `git push` themselves. This is non-negotiable. Reasons:
  - Pushing publishes history; the agent cannot un-publish. A bad push forces the user to rewrite published commits, which is exactly what the "no amend / no force-push" rule below forbids the agent from doing.
  - The user owns the review-and-publish step. The agent does not get to decide when remote state changes.
  - The agent has no way to recover from a misconfigured remote (wrong upstream, force-push to a shared branch, accidental push of a WIP commit).
  
  If the user says "commit and push", the correct response is to commit, **stop**, and remind the user that they need to push manually. If the user says "ship it" or "deploy", that still does not authorise a push — commit, summarise the diff, and tell the user the local branch is ready for them to push.
- **Never commit, push, tag, or run any other state-mutating Git command without an explicit user instruction.** This holds *for every commit*, including follow-up fixes, refactors, and "obvious" next steps after a feature lands. A feature request is **not** a commit authorisation. The two are separate acts:
  1. The user describes what they want changed.
  2. The agent makes the change in the working tree, runs the tests, and **stops**.
  3. The user reviews and gives a separate, explicit "commit", "commit it", "git commit", or equivalent.
  4. Only then does the agent run `git add` / `git commit`.

  When in doubt, **ask** before committing. Asking costs seconds; an unwanted commit costs the user a force-push or a manual revert.

- **Default to "no commit" at the end of a task.** Even if the user said "fix X" three turns ago, and you've now finished fixing X, do not commit. Show the diff, summarise the change, and wait for the user to type the commit instruction.
- **Preserve the existing Git identity.** Do not change `user.name` or `user.email` (locally, globally, or per-repo) to commit under an agent name. The author of the commit is the user; impersonating a different author is forbidden.
  - This rule covers **all** ways of changing the identity of a commit, including the per-command `git -c user.name=... -c user.email=...` override flag. If a commit would be authored by anyone other than the existing `git config user.name` / `user.email`, do not run `git commit`. Use the user's configured identity, full stop.
  - When adding a `Co-authored-by:` trailer (see below), the trailer email goes in the **trailer**, not in `user.email`. The primary `Author` line is always the user's identity; the model only appears as a co-author.
- **Add the model as a co-author.** When the user asks an AI agent to commit, append a `Co-authored-by:` trailer identifying the model that produced the change. Use the format below; replace `<Model Name>` with the actual model identifier (e.g. `Claude Opus 4.1`, `GPT-5`, `MiniMax-M3`):

  ```
  Co-authored-by: <Model Name> <noreply@anthropic.com>
  ```

  Use a `<Model Name>@<vendor>` address that identifies the provider (e.g. `Claude Opus 4.1 <noreply@anthropic.com>`, `GPT-5 <noreply@openai.com>`). If the exact vendor address is unknown, prefer `<Model Name> <noreply@local>` rather than fabricating a real-looking address.
- **Do not amend, force-push, rebase, skip hooks, or rewrite published history** without an explicit user instruction. If a commit fails or hooks reject it, fix the cause and create a new commit instead.


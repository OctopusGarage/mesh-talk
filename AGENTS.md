# Repository Guidelines

## Project decisions

Consult the [decision log](docs/decisions.md) when a task touches a prior design
choice or revisits a recurring question. Add or update a concise entry when
discussion, implementation or verification settles something that will affect
future work.

## Reliability before implementation

- Before adding or changing persisted data, including a frontend store or cache,
  apply [Choose the storage owner](docs/ai-coding-reliability.md#choose-the-storage-owner).
  Identify the authoritative writer, whose data it is, and what must survive
  clearing the WebView. Use those answers when selecting implementation and tests.

- For new events, subscriptions, timers and polling changes, consult the
  [event-driven design guide](docs/architecture/event-driven-design.md) and
  [scheduled work guide](docs/architecture/scheduled-work.md) before editing.

- For background work, synchronization, storage, caching or UI-state changes, read
  [performance requirements](docs/performance-requirements.md). Identify the work
  trigger, resource budget, accumulation/reclamation policy and applicable
  performance regression before editing; record measured limits and remaining
  gaps. Apply its [startup, idle and active-business checklist](docs/performance-requirements.md#apply-to-every-feature)
  to every affected phase, including return to idle after use. Extend its general
  rules when a confirmed defect reveals a new pattern.
  Apply the [headless post-office checklist](docs/performance-requirements.md#headless-post-office-nodes)
  to relay changes and register background work with the
  [existing event or scheduling owner](docs/architecture/event-driven-design.md#register-relay-work-with-its-owner).

- Before implementing, refactoring, fixing or reviewing code, read the
  [AI coding reliability guide](docs/ai-coding-reliability.md), select the rules
  triggered by the changed boundaries, and inspect the owning code and callers.
  For concurrency/lifecycle changes, trace lock order, wait dependencies, actual
  work ownership, cancellation and commit authority before editing.
- Validate the applicable failure and recovery paths, not only the happy path.
  Record concrete evidence and remaining limits; a timeout, successful build or
  passing subset is not proof that UI freezes or all deadlocks are impossible.
- When a confirmed defect exposes a reusable failure pattern, update that guide's
  existing rule or add a distinct rule with its owner and regression evidence.
  Maintain the owning contract and test selectors; keep incident logs out of the guide.

- Before adding or changing a log statement, diagnostic event or support export,
  consult the [operational logging contract](docs/ARCHITECTURE.md#operational-logging-and-diagnostic-exports).
  Check which host receives the record and which fields it may retain or export.
  For SDK instrumentation, also consult [Receiving SDK diagnostics](docs/architecture/sdk-business-boundary.md#receiving-sdk-diagnostics).

## Project Structure & Module Organization

- Rust workspace. `crates/mesh-talk-protocol/` owns the application-specific compatibility formats. `crates/mesh-talk-core/` is the UI-free protocol core (lib
  `mesh_talk_core` + the `mesh-talk-node` CLI bin in `src/bin/`): feature modules `node/`,
  `identity/`, `transport/`, `discovery/`, `eventlog/`, `ratchet/`, `channel/`, `dm.rs`,
  `file/`, `postoffice/`, `storage/`. `src-tauri/` is the Tauri desktop app: entry
  `src/main.rs` → `lib.rs`, IPC glue in `commands.rs` (auth) + `chat_commands/` (messaging)
  - `events.rs`, plus `state.rs`, `tray.rs`, `services/` (auth only).
- `crates/mesh-talk-integrations/` owns scoped local messaging grants, private IPC,
  and the dedicated bot host/admin CLI; `crates/mesh-talk-mcp/` adapts its four
  send/context/status tools to the official MCP SDK. Neither owns mesh crypto.
- Integration/e2e suites live in `crates/mesh-talk-core/tests/` (`two_node_cli`,
  `persistent_history`, `post_office_offline`, `decoder_smoke`); keep unit tests inline via
  `mod tests` (e.g. `node/node_tests.rs`).
- React client sits in `frontend/src`; Vite tooling in `frontend/package.json`.
- Operational scripts in `scripts/` (`setup-hooks.sh`, `check-health.sh`); architecture in
  `docs/ARCHITECTURE.md`; conventions in `docs/development/`. The
  [documentation map](docs/README.md) routes readers to maintained guides; the
  [documentation guidelines](docs/development/documentation-guidelines.md) define ownership
  across the README, guides, and project site.

## Build, Test, and Development Commands

- `make dev` primes Rust + Node deps and installs git hooks.
- `make build` / `make frontend-build` — release build / Vite production build.
- During feature development, preview changed-boundary validation with `make test-plan`
  and run it with `make test-changed`. Unmapped changes require an explicit owner
  and reason; inspect escalation notes for browser/native or consumer checks.
  Use `make verify-plan` / `make verify-changed` at task completion to compose the
  same affected tests with applicable formatting, lint/types and builds. The
  test-only commands do not include static checks; neither mode replaces required
  PR/review, browser/native or release gates. `make validation-report` separates
  queue and execution costs; `make validation-audit` compares a clean affected
  plan with same-source broader failure evidence before narrowing any gate.
  Read selected capability references and inspect pending browser/native requirements.
  Execution prints a structured feedback report; follow the
  [validation protocol](docs/testing-feedback-loop.md#validation-stages-and-agent-responsibilities)
  for completed work, remaining evidence and additive semantic selections.
- During feature development, run affected tests only: `make test-focused
TEST_PACKAGE=mesh-talk-core TEST_FILTER=node::account_sync` selects Rust unit
  tests. To run an integration target, use
  `make test-focused TEST_PACKAGE=mesh-talk-core TEST_TARGET=decoder_smoke`.
  An optional `TEST_FILTER` then selects matching tests within that target.
  `cd frontend && npm test -- src/features/chat/settingsDialogSession.test.ts`
  selects a frontend unit file. `make test` runs the full workspace suite
  (`cargo test --workspace`) for pre-PR and CI gates;
  `make e2e` runs the `#[ignore]`d multi-process backend rigs; `cd frontend && npm run e2e`
  runs the Playwright UI suite. Test builds use cheap KDF params (the `fast-test-kdf`
  feature), and `.cargo/config.toml` caps test/compile parallelism.
- UI / node spot checks: `make tauri-dev`, `make frontend-dev`,
  `cargo run -p mesh-talk-core --bin mesh-talk-node -- --keystore /tmp/mesh-talk-alice/device.keystore
--password pw --name alice` (add `--post-office` for relay mode).

## Coding Style & Naming Conventions

- Rust: `cargo fmt` (4-space, `snake_case` modules, `UpperCamelCase` types) +
  **`make lint`** (`cargo clippy --workspace --all-targets -- -D warnings`).
- From `frontend/`: `npm run format` (Prettier) + `npm run lint` (ESLint flat config).
- Write documentation and reusable prompts in English unless a specific exception is needed.
- Reference `docs/development/conventions.md` for naming nuances.
- For desktop menus and popovers with radio or checkbox options, keep rows
  flat. Never put a focus ring around the whole label or its explanatory text.
  Show selection on the control and keep keyboard focus visible there. Verify
  opening, pointer selection and arrow-key navigation using the
  [focus regression rule](docs/ai-coding-reliability.md#desktop-choice-rows).

## Domain Language

- `docs/glossary.md` is the canonical domain glossary. `docs/architecture/domain-design.md` indexes
  the modeling references and defines DDD vocabulary and naming translations.
- Distinguish local users, accounts and devices; desktop, transport and ratchet
  sessions; discovery, presence, custody, recipient delivery and read state.
- Use explicit identity/lifetime names in new code. Preserve public, wire and
  stored identifiers unless a separately validated compatibility change is intended.
- Update the glossary and affected owning guides when a domain meaning changes;
  link to definitions instead of maintaining duplicate glossaries.

## Architecture & Components

- Before adding a send, sync or retrieval path, select its audience, entry point and
  completion evidence in the [communication channel guide](docs/architecture/communication-channels.md).
- For changes to shared communication, crypto, replication or storage mechanisms, apply the
  [SDK ownership decision](docs/architecture/sdk-business-boundary.md#choosing-an-owner-for-new-or-changed-mechanisms).
- Before adding business logic, consult [module ownership and reuse](docs/architecture/module-boundaries.md),
  inspect the owning module and its callers, and extend its existing implementation.
  Parallel tasks should name their owned paths and shared-interface dependencies;
  coordinate changes to shared interfaces through one integration owner. Keep
  feature-specific helpers local and share rules when their meaning and lifecycle
  are the same. The guide owns the detailed assignment and handoff contract.
- Stack: Rust 2024 on Tokio; Tauri 2 + React shell. No vendor-operated server.
- The `Node` (`node/node.rs`) wires identity + signed UDP **multicast** discovery
  (group `224.0.0.167`, desktop port 47474, post-office discovery port 47478) + Noise-encrypted TCP transport (`transport/`,
  low-level socket in `transport/net.rs`) + the content-addressed event log + DM/channel/
  file crypto. Messages are events synced as a bounded append-only log, account-addressed
  across a user's devices; optional offline custody via equal eligible post offices.
  Routed discovery and opt-in post-office federation connect reachable sites without
  joining their IP subnets. Wire formats are versioned bincode.
- See **`docs/ARCHITECTURE.md`** before changing crypto, sync, or transport;
  **`docs/network-design-reference.md`** owns the communication invariants,
  module contracts, resource budgets and topology acceptance boundaries.

## Maintaining standards as requirements change

- When changing production dependencies, bundled assets, compiler profiles or
  installer settings, check [package size budgets](docs/updates.md#manual-package-size-budgets).
  Compare download bytes against a baseline for the same platform, architecture
  and installer format. Record installed footprint separately and explain each
  meaningful increase. If a production package was unavailable, record that
  evidence gap. Preserve native install, update and signature verification.

- Before changing tests, fixtures, dependencies or workflows in ways that affect
  CI cost or reliability, follow the [CI runner selection rule](docs/ci-maintenance.md#choose-the-runner-for-each-check).
  Run portable checks once on Ubuntu. Use Windows or macOS only for the
  steps that require that OS, and explain why in the PR. Reuse existing jobs,
  measure the cost and verify equivalent coverage before moving a check.
  Keep required-check policy in its existing owner.
- Before implementation, identify the existing decision owner, authoritative rule,
  observable acceptance criteria, affected consumers and required boundary evidence.
  Extend the owning implementation and `validation.json`; new business capabilities
  should link their guide and invariants. Explain an unchanged contract in the PR.
- Run `make standards-check` after adding/moving source or changing contracts. It
  checks structural ownership and maintained references, including new files; it
  does not prove assertion quality, semantic completeness or candidate readiness.
  Hooks inspect the working tree, so partially staged commits still need a clean
  committed-candidate check in CI. Frontend dependencies must be installed.
- When CI exposes a local omission or flaky fixture, fix the owning selector, task
  or fixture and add a focused regression. Review timing and selection evidence
  before changing policy. Follow the maintained
  [requirement maintenance loop](docs/testing-feedback-loop.md#maintaining-standards-across-requirements).

## Testing Guidelines

- Keep automated local tests off the developer’s foreground desktop. Use headless
  browser tests or background-only native checks. Follow the [desktop isolation
  rule](docs/development/platform-validation.md#run-routine-checks-without-activating-the-desktop) before starting a GUI fixture.

- Integration coverage in `crates/mesh-talk-core/tests/` and `node/node_tests.rs`; embed
  unit tests near the code. Networking/crypto changes ship a loopback integration assertion.
- Backend multi-process E2E via `make e2e` (CI: `e2e-backend.yml`); Playwright UI E2E via
  `cd frontend && npm run e2e` (CI: `e2e-ui.yml`).
- Do not run full suites or E2E automatically during ordinary feature work. Run
  the affected unit or integration tests as changes are made; run E2E and the
  comprehensive health gate on explicit request, for optional full local preparation,
  or in CI.
- See `docs/testing-feedback-loop.md` for selection examples and escalation triggers.
- Follow the [verification evidence rules](docs/testing-feedback-loop.md#reuse-verification-evidence)
  when extending tests or recording what a run verified.
- Document executed validation commands in every PR; ensure `make test` passes
  locally or through its matching CI workspace suite before merge.

When a user asks for the same macOS version as production, install the published
Stable artifact for their architecture. A locally rebuilt app with the same
bundle identifier can have a different executable signature and entitlements.
Identify local development builds explicitly before replacing an installed release.
For development installs, follow [Development cleanup](#development-cleanup).
Verify the candidate before replacing the installed app. If the user explicitly
requests a backup, follow [macOS rollback handling](docs/development/build-retention.md#macos-rollback-copies).
After a swap or rollback, verify that macOS resolves the bundle identifier to
the installed app. Hidden directories can still expose old apps to Launch Services.

For managed post-office updates, including direct executable swaps, follow
the [indexed budget check](docs/network/post-office-federation.md#verify-the-indexed-office-budget).
Preserve the running capacity unless intentionally changing it. Check the
staged build before stopping the service and the fresh budget after restart.

## Commit & Pull Request Guidelines

- Before changing product versions or release automation, read [the version lifecycle](docs/updates.md#version-ownership-and-lifecycle).
  Root `Cargo.toml` `[workspace.package].version` is authoritative. Use
  `node scripts/release/version.mjs check|sync|prepare VERSION` (the `VERSION` argument belongs
  to `prepare` only); do not hand-edit generated npm/Cargo lock metadata or introduce another
  version constant. Root private npm metadata is a checked release-tooling projection;
  frontend private metadata is versionless and Tauri inherits Cargo. Never broadly replace
  matching dependency, fixture, history, wire or schema versions. Keep source builds `BASE-dev`,
  Nightlies `BASE-nightly.RUN.ATTEMPT`, official tagged builds `BASE`, and standard SemVer ordering.
- For release copy, follow the [editor prompt](docs/evals/prompts/release-notes.md)
  and [preview checks](docs/evals/README.md#release-notes). Keep version-specific
  copy in `CHANGELOG.md` and shared presentation in `.github/release-notes.md`.
- Version/changelog preparation and next-development-target changes use reviewed PRs. Ordinary main
  pushes must not create automatic release proposals or commit-derived product notes. Stable publication
  remains explicit through the existing verified tagged-release workflow; no direct main push,
  public empty release, mutable published tag or gate bypass. Nightly publication requires trusted
  `main` and a target above the latest Stable. Future changes must extend the existing version
  owner, its tests, standards/CI enforcement and capability contracts together; the owning guide
  documents permissions, bot-PR checks, dispatch and recovery requirements. Manual Stable draft
  preparation uses the reviewed exact-version CHANGELOG section and requires exact-source checks
  before creating its immutable tag/draft. The fixed release-history
  migration floor is historical provenance; never advance it during ordinary version bumps.

- Conventional commits (`feat:`, `fix:`, `refactor:`); scopes like `feat(node):` align with
  `docs/development/git-workflow.md`. Squash WIP; link issues. When asked to merge,
  default to squash merge unless the user explicitly requests another strategy;
  follow the [merge policy](docs/development/git-workflow.md#pull-request-merge-strategy)
  and current-head required checks.
- Create PRs through `./scripts/create-pr.sh -- <gh pr create options>`.
  The default checks the clean committed candidate, comparison base, argument safety,
  whitespace, cheap affected static checks, ownership blockers, structural standards,
  repository hygiene and applicable verified frontend patch coverage before publication.
  Use `make pr-check` for the same cheap static phase; missing current coverage
  evidence reports its explicit generation command and never starts suites implicitly.
  CI runs after publication; full-scope candidates retain cross-platform execution.
  Only the proven [scoped PR profiles](docs/ci-maintenance.md#documentation-only-pr-scope)
  may omit unrelated product tests. All required checks must pass on the current PR head before merging. Creating a PR does not certify test acceptance.
- To run comprehensive checks locally before publication, use
  `./scripts/create-pr.sh --full-preflight <selectors/specs> -- <gh pr create options>`.
  This invokes `prepare-pr.sh` (platform preflight plus full health). For an existing
  PR, `./scripts/prepare-pr.sh <selectors/specs>` provides the same optional local gate.
  Use Playwright specs relevant to changed frontend behavior and repeated
  `--protocol-filter` / `--core-filter` / `--host-filter` / `--integration-filter` / `--mcp-filter` selectors
  for changed Rust crates. Preflight runs selected tests in Linux Docker and through
  SSH to `windows10`; Windows workspaces, caches and temporary data stay on drive D.
  Owning scenario rules add visual specs and require real native evidence for
  lifecycle/discovery changes. Missing environments or empty Rust selections fail
  full preflight. Include `e2e/ui-visual-regression.spec.ts` for theme/layout changes.
  See `docs/testing-feedback-loop.md` for configuration, coverage and plan preview.
  Fetch `origin/main` first if the comparison base is stale.
- Record focused validation and outstanding checks in the PR. Use
  `./scripts/check-health.sh` when comprehensive local evidence is needed; protected
  CI remains required before merge regardless of local results.

## Security & Adjustments

- `./scripts/check-health.sh` chains fmt, Clippy `--all-targets`, ESLint, tests, typos,
  cargo-deny, cargo-machete, gitleaks, shellcheck, audits, and both builds.
- Triage vulnerabilities immediately or document mitigation in the PR.
- If plans shift, update the relevant committed design or architecture docs. Keep
  `docs/superpowers/` and the root `plans/` directory local and untracked.

## Repository Hygiene

### Development cleanup

- Do not create backups during development unless the user explicitly requests
  one. This includes file copies, rollback archives, backup branches and archive
  tags. Use existing Git history for tracked files.
- Keep staging files only as long as the operation needs them. On success,
  failure or cancellation, remove temporary files and build directories created
  for the task. Leave user data, unrelated files and shared caches untouched.
  If cleanup would lose work, keep the original and report what remains and why.

### Worktree lifecycle

- Create a worktree only when isolation is needed. Before creating one, inspect
  `git worktree list --porcelain` and record the task-owned path, branch and any
  dedicated build directory in ignored `tmp/` task notes. Treat pre-existing
  worktrees and unrelated changes as user-owned; never sweep them automatically.
- The coordinating session owns cleanup of every worktree it creates or delegates,
  including `.worktrees/` and `.claude/worktrees/agent-*`. Delegate completion does
  not transfer that responsibility. Before ending the task, stop task-owned
  processes and remove its worktrees, disposable branches and dedicated Cargo
  target directories, subject to the checks below. Never delete a
  shared target directory or a directory whose ownership is uncertain.
- Before removing a worktree, verify it is clean and its final commit remains
  reachable from a surviving branch. Keep the original branch for unmerged
  work. Retain a detached worktree if removal would lose its commits.
- From a surviving checkout, run `git worktree remove <path>` and use
  `git branch -d <branch>` only for merged task branches. Never force removal,
  reset or discard changes to complete cleanup. Cleanup does not authorize
  merging, pushing, bypassing review or running `entire clean`.
- A pending PR, unresolved conflict, user decision, active concurrent session or
  failed cleanup step is an explicit retention exception. Preserve
  the required branch for an open PR; remove its clean worktree if no active work
  needs it. Recheck `git worktree list --porcelain` and task-owned branches/build
  paths before the final reply. Report cleanup performed and name every retained
  path/branch, its reason and the next action; never silently leave task worktrees.

- Keep implementation plans, research, investigation notes and scratch scripts
  under ignored `tmp/`; remove them when the work is complete.
- Merge durable decisions into the maintained owning guide. Do not commit
  completed-work reports, score histories, duplicate runbooks or archive copies.
- `docs/evals/` owns reusable suites/inventories, prompts and its README only.
  Generated evidence belongs in ignored output or PR/CI artifacts.
- Run `node scripts/check-repository-hygiene.mjs` before committing. The shared
  index check also runs in pre-commit, CI and health, rejecting ignored files
  even when force-added. See `docs/development/documentation-guidelines.md` for ownership.

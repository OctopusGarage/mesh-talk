# Contributing

Mesh-Talk is an end-to-end-encrypted desktop messenger for local and connected
networks. Its UI-free Rust protocol core lives in `crates/mesh-talk-core/`, the
[Tauri](https://tauri.app/) host in `src-tauri/`, and the React + Vite client in
`frontend/`. Integrations and messaging MCP adapters have their own crates. The
headless CLI (`mesh-talk-node`) uses the same core without the GUI. See
[`docs/ARCHITECTURE.md`](../docs/ARCHITECTURE.md) for the design and
[documentation guidelines](../docs/development/documentation-guidelines.md) when changing
user-facing copy or guides.

Use the [change alignment checklist](../docs/development/maintenance-checklist.md) to identify
the help, site, AI exports, interfaces, release artifacts and other consumers
affected by a change. Record applicable items, evidence and unresolved follow-ups
in the PR rather than maintaining separate copies of product facts.

## Development setup

Install the [source build prerequisites](../docs/operations/deployment-guide.md#prerequisites)
first, including Python 3.11+ and Node.js 22.12+.

```bash
git clone https://github.com/OctopusGarage/mesh-talk.git
cd mesh-talk
make dev            # installs Rust + Node deps and sets up git hooks
```

Common loops:

```bash
make tauri-dev      # run the desktop app (backend + frontend) with hot reload
make frontend-dev   # frontend only (Vite dev server)
# Give each CLI node its own directory for its identity, account and history.
cargo run -p mesh-talk-core --bin mesh-talk-node -- \
  --keystore /tmp/mesh-talk-alice/device.keystore --password pw --name alice
```

## Build, test, lint

| Command                                                                        | What it does                                                        |
| ------------------------------------------------------------------------------ | ------------------------------------------------------------------- |
| `make build`                                                                   | `cargo build --release`                                             |
| `make test-focused TEST_PACKAGE=mesh-talk-core TEST_FILTER=node::account_sync` | Affected Rust unit tests during development                         |
| `cd frontend && npm test -- src/features/chat/settingsDialogSession.test.ts`   | Affected frontend unit test file                                    |
| `make test`                                                                    | Full Rust workspace suite, run locally or in CI before merge             |
| `make e2e`                                                                     | Multi-process backend E2E (real `mesh-talk-node` rigs over UDP/TCP) |
| `make lint`                                                                    | `cargo clippy --workspace --all-targets -- -D warnings`             |
| `make format`                                                                  | `cargo fmt` + `prettier` on the frontend                            |
| `make check`                                                                   | full health check (`scripts/check-health.sh`)                       |

### Test layers

Use the [testing guidelines](../docs/development/testing-guidelines.md) for unit test placement
and focused commands. Backend E2E exercises real node processes over UDP and TCP.
Playwright drives React with mocked Tauri IPC. Use the [platform guide](../docs/development/platform-validation.md)
for native WebView checks and the [fuzz guide](../fuzz/README.md) for decoder testing.

The [testing feedback loop](../docs/testing-feedback-loop.md) explains when to run
each layer. The [script index](../scripts/README.md) lists the entry points.

## Coding style

- **Rust**: `cargo fmt` (4-space indent, `snake_case` modules, `UpperCamelCase`
  types) and `make lint`. Keep unit tests inline in a
  `#[cfg(test)] mod tests`.
- **Frontend**: `npx prettier --write src/` in `frontend/`.
- Match the surrounding code; see `docs/development/conventions.md`.

## Editor / Claude Code feedback

Code-quality feedback in this repo is **tool-agnostic and committed**, so you get
it on clone without configuring an editor:

- A `PostToolUse` hook in `.claude/settings.json` runs `rustfmt` on Rust files
  Claude Code edits.
- CI (`.github/workflows/ci.yml`) gates formatting, Clippy (`-D warnings`),
  tests + coverage, the frontend build + ESLint, supply-chain policy
  (`cargo deny`), unused deps (`cargo machete`), spelling (`typos`), and
  shellcheck. Mutation testing (`cargo mutants`) runs in `mutants.yml`.

Quick local equivalents are wrapped in the **`/audit`** Claude command.

## Architecture

Use the [canonical glossary](../docs/glossary.md) and [DDD conventions](../docs/architecture/domain-design.md)
for domain terms, identity kinds and identifier translations. See
[module ownership](../docs/architecture/module-boundaries.md) for layering and
[`AGENTS.md`](../AGENTS.md) for repository conventions. The frontend invokes Tauri
commands and subscribes to host events. Follow the [event-driven design guide](../docs/architecture/event-driven-design.md)
when adding a listener and the [network design reference](../docs/network-design-reference.md)
when changing discovery or transport.

## Commit & pull request guidelines

Run `make verify-plan` and `make verify-changed` locally or in your own fork.
To validate the committed branch without publishing, update `origin/main` and
run `./scripts/create-pr.sh --check-only --`. While iterating against `main`, use `./scripts/create-pr.sh -- --draft --fill`.
For a fork, include the local results and wait for a maintainer to approve hosted
execution. That permission only starts CI.
Mark the PR ready for review when you want the full candidate checks to start.
A PR to `main` needs passing checks and one approval from someone other than
the author with write access or higher. Request another review after pushing
changes to the diff.
See [PR checks and capacity](../docs/ci-maintenance.md#pull-request-admission-and-capacity).

When changing CI, [choose the runner for each check](../docs/ci-maintenance.md#choose-the-runner-for-each-check).
Run portable work once on Ubuntu. For each new Windows or macOS step, explain
which failure requires that OS and why the existing checks cannot catch it.

- Sign commits with GPG (`git commit -S`). See [signing and hooks](../docs/development/git-workflow.md#signing--hooks) for key setup and enforcement.
- Use [Conventional Commits](https://www.conventionalcommits.org/) with scopes,
  e.g. `feat(network): …`, `fix(contacts): …`. See
  `docs/development/git-workflow.md`.
- Squash WIP commits; link related issues.
- Run the affected checks and record the commands, results and remaining evidence in the PR.
  Publish the committed candidate with `./scripts/create-pr.sh -- <gh pr create options>`.
  See the [validation stages](../docs/testing-feedback-loop.md#validation-stages-and-agent-responsibilities)
  for optional full local preflight and required checks before merge.
- Networking changes should ship an integration assertion proving discovery or
  relay behavior.

## Reporting issues

- 🐛 [Report a bug](https://github.com/OctopusGarage/mesh-talk/issues/new?template=bug_report.yml)
- ✨ [Request a feature](https://github.com/OctopusGarage/mesh-talk/issues/new?template=feature_request.yml)
- 🔒 Security: see [`SECURITY.md`](../SECURITY.md) — do **not** open a public issue.

## Build cache maintenance

Managed builds and tests share a five-build archive limit and a 40 GiB compiler
cache budget across registered checkouts/worktrees. Preview with
`make clean-builds-dry-run`; apply with `make clean-builds`. The coordinated policy
protects active builds and preserves binaries, bundles and application data.
See [build retention](../docs/development/build-retention.md) for configuration and the macOS
cleanup schedule installed by `make dev`. `MT_TARGET_CLEAN=0` disables cleanup.

## Sharing customization packs

See [`docs/features/customization-packs.md`](../docs/features/customization-packs.md) for the avatar, theme, and sticker ZIP format, build/check commands, and the marketplace submission process. Use the [pack submission issue form](https://github.com/OctopusGarage/marketplace/issues/new?template=pack_submission.yml) to propose a pack; a pull request is needed to publish it in the curated catalog.

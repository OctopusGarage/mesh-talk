# Git Commit Standards for Mesh-Talk

To maintain clear and consistent commit history, we follow professional Git commit standards.

## Commit Message Format

```
<type>(<scope>): <subject>

<body>

<footer>
```

## Commit Types

- `feat`: New feature
- `fix`: Bug fix
- `bug`: Bug fix (synonymous with `fix`)
- `docs`: Documentation update
- `style`: Code formatting adjustment
- `refactor`: Code refactoring
- `perf`: Performance optimization
- `test`: Test-related
- `build`: Build system or external dependency changes
- `ci`: CI configuration files and script changes
- `chore`: Other changes that don't modify src or test files
- `revert`: Rollback previous commit

## Scope

Scope should identify the component or module affected by the commit:

- `network`
- `crypto`
- `ui`
- `db`
- `core`
- `cli`
- `tests`
- `config`

## Commit Message Standards

1. Write commit messages in English
2. First line is a brief description (<72 characters)
3. Second line must be a genuine blank line
4. Third line onwards is detailed description (optional)
5. Detailed description can include change reasons, impact scope, and other information
6. Make sure not to include temporary files generated during builds

## Examples

```
feat(discovery): sign UDP announce and group devices by account

- Add Ed25519 signature over the announce payload
- Carry the device certificate and verify it against the account key
- Group discovered devices by account in the roster
```

```
fix(ratchet): resolve session establishment failure

- Fix race condition in double ratchet initialization
- Add proper error handling for key exchange failures
- Update unit tests to cover edge cases
```

## Signing & Hooks

Commits **must be GPG-signed**. `scripts/setup-hooks.sh` (run by `make dev`) points
`core.hooksPath` at `hooks/` and sets `commit.gpgsign=true` when the setting is absent.
The commit-message hook checks that signing is enabled. The pre-push hook checks
outgoing commits for a signature header. The `pre-commit` hook checks staged whitespace and
source formatting, ownership, hygiene and changed-script/workflow syntax; run
affected tests during development and the required gates before merge. Hook
installation does not run comprehensive health. Generate a key with `gpg --full-generate-key` and set it via
`git config --global user.signingkey <KEY_ID>` if you don't have one.

## Pull Request Merge Strategy

When the user asks to merge a pull request, use **squash merge by default**
(`gh pr merge --squash <PR>`), unless the user explicitly requests another
strategy. Use a clear Conventional Commit title and a final message describing
the completed change rather than its intermediate debugging history.

A merge request authorizes the merge only after the current PR head passes all
required checks and repository review requirements. Recheck the exact head before
merging; local checks, earlier green runs and the default strategy do not bypass
those gates. Follow the repository's worktree cleanup and branch-preservation
rules after integration.

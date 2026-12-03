---
description: Prepare an authorized version release using the maintained draft-verification workflow
argument-hint: "[patch|minor|major|X.Y.Z]"
allowed-tools: Bash, Read, Edit
---

Follow the [version lifecycle](../../docs/updates.md#version-ownership-and-lifecycle)
and the workflows in `.github/workflows/prepare-stable.yml` and
`.github/workflows/release.yml`.

1. Confirm the authorized scope and intended Stable version. If the target changes,
   use `node scripts/release/version.mjs prepare VERSION`. Prepare the exact-version
   product notes in `CHANGELOG.md` and merge the preparation PR through review.
2. When draft creation is authorized, dispatch **Prepare Stable Draft** on trusted
   `main` with `tag=vVERSION`. The workflow verifies the reviewed source before
   creating the immutable tag and unpublished draft and dispatching the asset build.
3. Inspect the signed assets and verification results. Publication requires separate
   authorization and the **Tauri Release** workflow on the version tag with
   `publish_release=true`. Keep the tag pinned to the verified source.

Report the source commit/tag, exact workflow result, draft/verified/published
state and artifact evidence. Do not publish or send announcements without the
user's authorization.

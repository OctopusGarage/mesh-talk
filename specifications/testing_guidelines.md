# Testing guidelines

Place Rust unit tests next to their implementation in a `#[cfg(test)]` module.
Put cross-module core scenarios in `crates/mesh-talk-core/tests/`. Place Vitest
tests under `frontend/src/` using the configured `*.test.ts` suffix. For component
interactions, use the existing jsdom fixtures and React `act`. Assert what the
user can observe, including failure and recovery for interruptible operations.

During development, run the affected test. For example:

```bash
make test-focused TEST_PACKAGE=mesh-talk-core TEST_FILTER=node::account_sync
make test-focused TEST_PACKAGE=mesh-talk-core TEST_TARGET=decoder_smoke
(cd frontend && npm test -- src/features/chat/settingsDialogSession.test.ts)
```

Use the [testing feedback loop](../docs/testing-feedback-loop.md) for changed-file
selection, coverage, preflight and CI. Choose the layer that exercises the claim:

- [Quality gates](../docs/quality-gates.md) define the required scenarios and release evidence.
- [Platform validation](../docs/development/platform-validation.md) covers native WebView and physical-device checks beyond mocked browser IPC.
- [Decoder fuzzing](../fuzz/README.md) covers untrusted protocol input.
- [Evaluation suites](../docs/evals/README.md) cover delivery and AI workflow contracts. Run `make eval-smoke` for deterministic checks and use the suite guide for model-backed evaluation.

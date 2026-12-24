# Development Conventions and Coding Standards

This document outlines the development conventions, coding standards, and best practices for the Mesh-Talk project.

## Domain language and modeling

Use [GLOSSARY.md](../GLOSSARY.md) for canonical domain definitions and the
[DDD guide](../docs/architecture/domain-design.md) for modeling terms, identifier meanings and
translation conventions. Do not equate a local user UUID with an account or device
ID, or a UI projection with authorization. New names should make identity kind
and lifecycle explicit; existing public/wire/storage names require compatibility
review before renaming.

## Code Organization

1. **Module Structure**: Follow the module structure described in [`docs/ARCHITECTURE.md`](../docs/ARCHITECTURE.md)
2. **Separation of Concerns**: Keep UI, business logic, and data access layers separate
3. **Reusability**: Design components and functions to be reusable where appropriate
4. **Single Responsibility**: Each module should have a single responsibility
5. **Logical Grouping**: Group related functionality in the same module
6. **Public API**: Clearly define public APIs with documentation

## Naming Conventions

1. **Rust**: Use snake_case for modules, functions and variables; PascalCase for structs and enums
2. **TypeScript**: Use camelCase for functions and variables; PascalCase for components and types, matching existing feature conventions
3. **Domain concepts**: Keep the same canonical meaning across languages; syntax may differ
4. **Constants**: Use UPPER_SNAKE_CASE for constants
5. **Descriptive Names**: Use descriptive names that convey purpose

## Code Documentation

1. **Module Documentation**: Each module should have a header comment explaining its purpose
2. **Function Documentation**: Public functions should have documentation comments
3. **Complex Logic**: Complex logic should have explanatory comments

## Error Handling

1. **Consistent Error Types**: Use consistent error types throughout the application
2. **Error Propagation**: Use the `?` operator for error propagation where appropriate
3. **Custom Errors**: Define custom error types for modules with specific error cases
4. **Result Types**: Use `Result` for functions that can fail
5. **Error Chaining**: Use error chaining for better debugging

## Sensitive diagnostics

- Keep logs and test failure output free of whole access, operation, forwarding,
  custody and message values. Public DTOs can still carry private metadata.
- Prefer static assertion messages or explicitly selected non-sensitive counts and
  booleans. `assert_eq!` and `assert_ne!` print both operands on failure; use a
  boolean comparison when the operands contain sensitive data.
- Match URL origins through parsed hostnames and exact allowed URI forms, never
  hostname substring checks. Cover lookalike hosts, credentials, paths and queries
  in regression tests. Keep the CodeQL sensitive-logging and URL checks enabled.

## Testing Standards

- Put focused Rust unit tests next to the behavior they cover and frontend
  state/component tests next to their modules. Give tests names that describe
  an observable result, including important failure and account-switch paths.
- Use integration tests when the boundary itself matters: storage persistence,
  authenticated network delivery, Tauri IPC, or browser rendering. Keep
  multi-process backend rigs in `crates/mesh-talk-core/tests/` and UI scenarios
  in `frontend/e2e/`.
- Run affected tests during development. Reserve full workspace, multi-process,
  and browser suites for explicit requests, PR/review gates, and CI. See
  [`testing_guidelines.md`](testing_guidelines.md) and the
  [local feedback loop](../docs/testing-feedback-loop.md).

## Rust Language Standards

From the repository root, use `cargo fmt --all -- --check` to check formatting
and `make lint` to run workspace Clippy on all targets with warnings treated as
errors. To check the React client, use `npm run lint --prefix frontend`.

## Changes and review

Keep dependencies minimal and use features for optional functionality.
Follow the [contributor workflow](../CONTRIBUTING.md#commit--pull-request-guidelines)
and [Git standards](git_standards.md) for branches, signed commits and review.
Use the [validation stages](../docs/testing-feedback-loop.md#validation-stages-and-agent-responsibilities)
to select checks. CI applies the [documentation-only scope](../docs/ci-maintenance.md#documentation-only-pr-scope)
to qualifying changes.

## Security Best Practices

1. **Key Management**:
   - Never store private keys in plain text
   - Use the existing keystore, indexed database or encrypted media owner for
     the data being persisted. Follow the [local storage design](../docs/ARCHITECTURE.md#local-storage-design)
     and zeroize sensitive key material on drop.
   - Forward secrecy via the Double Ratchet (DMs) and the sender-key ratchet (channels);
     rotate channel epochs on membership change
2. **Data Protection**:
   - Encrypt sensitive data at rest
   - Use secure communication channels (Noise protocol) for data in transit
   - Implement proper access controls for sensitive operations
3. **Input Validation**:
   - Validate decoded input against its protocol contract before accepting it.
     Verify content hashes and author signatures when ingesting signed events.
   - Bound allocations driven by attacker-controlled lengths when decoding frames
4. **Error Handling**:
   - Never expose sensitive information in error messages
   - Log errors securely for debugging without exposing sensitive data
   - Implement proper error handling for cryptographic operations

## Performance Best Practices

- Extend the existing storage owner. Indexed profile stores use SQLCipher;
  managed media and legacy record logs have their own formats. Preserve
  compatibility and page large histories at the storage and API boundaries.
- Preserve the framing of each wire format, including legacy untagged payloads.
  Budget synchronization rounds against the transport frame limit. See the
  [SDK ownership and compatibility guide](../docs/architecture/sdk-business-boundary.md).
- Bound network waits and release resources when the owning operation ends.
  Apply the [performance requirements](../docs/performance-requirements.md)
  when changing startup, background work or active operations.

## User Experience Best Practices

1. **Error Messages**:
   - Provide clear, user-friendly error messages
   - Offer actionable steps to resolve errors
   - Log detailed error information for developers separately
2. **Performance Feedback**:
   - Provide feedback during long-running operations
   - Implement progress indicators for file transfers or synchronization
   - Optimize UI rendering for large data sets
3. **Accessibility**:
   - Follow accessibility guidelines for UI design
   - Ensure keyboard navigation support
   - Provide sufficient color contrast for text

## Cross-Platform Best Practices

1. **Platform Abstraction**:
   - Use platform abstraction layers for platform-specific functionality
   - Test on all supported platforms regularly
   - Handle platform-specific errors gracefully
2. **File System**:
   - Use appropriate file paths for each platform
   - Handle file permissions correctly
   - Follow platform conventions for data storage locations
3. **System Integration**:
   - Desktop background CLI queries must use `crate::background_command::command`
     for asynchronous subprocesses. It suppresses Windows console creation with
     `CREATE_NO_WINDOW`; redirecting output alone does not prevent periodic window
     flashes. Synchronous background commands must apply the same flag.
   - Keep `scripts/diagnostics/background-command.test.mjs` passing. It runs in the
     health gate and prevents bypassing the shared asynchronous command factory.
   - Integrate with system notifications appropriately
   - Respect platform-specific user settings
   - Handle system events (sleep, shutdown, etc.) properly

## Dependency Management

1. **Updates**: Keep dependencies up to date
2. **Audits**: Regularly audit dependencies for security vulnerabilities
3. **Minimization**: Minimize the number of dependencies when possible

## Release Management

1. **Versioning**: Follow semantic versioning
2. **Release Notes**: Provide clear release notes for each version
3. **Testing**: Test releases thoroughly before publishing

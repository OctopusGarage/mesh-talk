# Development Conventions and Coding Standards

This document outlines the development conventions, coding standards, and best practices for the Mesh-Talk project.

## Domain language and modeling

Use [CONTEXT.md](../CONTEXT.md) for canonical domain definitions and the
[DDD guide](../docs/domain-design.md) for modeling terms, identifier meanings and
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

1. **Clippy Linting**: Enable all clippy lints in `Cargo.toml`
2. **Rustfmt**: Use standard rustfmt for code formatting
3. **Error Handling**: Use `Result` and `Option` types appropriately

## Tooling Standards

1. **Cargo**:
   - Keep dependencies minimal and up-to-date
   - Use features to enable optional functionality
   - Consider workspace organization for multi-crate projects
2. **Git Hooks**:
   - The pre-commit hook checks repository hygiene, staged whitespace and source formatting
   - Run affected tests during development. Follow the [validation stages](../docs/testing-feedback-loop.md#validation-stages-and-agent-responsibilities) for publication and merge.

## Git Workflow

1. **Branch Naming**: Use descriptive branch names (e.g., `feature/user-authentication`)
2. **Commit Messages**: Follow the commit message standards in `git_standards.md`
3. **Pull Requests**: Create pull requests for all changes, with appropriate descriptions and reviewers
4. **Feature Branches**: Use feature branches for development work
5. **Branch Syncing**: Keep branches regularly synced with the main branch

## Code Review

1. **Review Process**: All code changes must be reviewed before merging
2. **Review Checklist**: Use a code review checklist to ensure consistency and quality
3. **Constructive Feedback**: Provide constructive feedback during code reviews

## Continuous Integration

1. **Automated Testing**: All CI pipelines should run tests automatically
2. **Code Quality**: CI pipelines should include code quality checks (linting, formatting)
3. **Security Scans**: CI pipelines should include security scans for dependencies
4. **CI Checks**: Ensure all CI checks pass before merging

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
   - Validate all user inputs and re-verify every decoded wire payload (hash + signature
     on ingest); treat all network input as untrusted
   - Bound allocations driven by attacker-controlled lengths when decoding frames
4. **Error Handling**:
   - Never expose sensitive information in error messages
   - Log errors securely for debugging without exposing sensitive data
   - Implement proper error handling for cryptographic operations

## Performance Best Practices

1. **Storage**:
   - There is no database — state is held in encrypted, append-only file logs
     (`storage::EncryptedRecordLog`); keep on-disk formats versioned and forward-compatible
   - Page large histories at the API boundary rather than loading everything at once
2. **Network Efficiency**:
   - Wire formats are versioned **bincode** (magic + version byte, multi-version decode);
     keep them compact and stable
   - Sync large conversations in bounded rounds (frame-budgeted) rather than one payload
3. **Resource Management**:
   - Properly manage memory allocation and deallocation
   - Close connections and files when no longer needed
   - Implement timeouts for network operations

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

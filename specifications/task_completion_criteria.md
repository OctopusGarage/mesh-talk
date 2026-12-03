# Task completion criteria

- Verify the requested behavior against its owning guide and the [development conventions](development_conventions.md). Update affected documentation.
- Exercise normal, failure and recovery paths with affected tests. Include a loopback integration assertion for crypto or networking changes.
- Follow the [validation stages](../docs/testing-feedback-loop.md#validation-stages-and-agent-responsibilities) for local checks, PR publication and merge. Record executed commands and remaining evidence in the PR.
- Run `make eval-smoke` for delivery and evaluation contracts. Prompt, model, agent-rule or evaluation-suite changes require a real model run with `make ai-eval`. Release-critical flows require `make smoke-full` or equivalent backend and UI evidence from CI.
- Preserve encryption and check for exposed secrets and dependency advisories. Document mitigations and outstanding security findings in the PR.

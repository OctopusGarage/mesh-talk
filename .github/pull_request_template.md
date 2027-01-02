## Summary

<!-- One sentence describing what this changes and why. -->

## Requirement and validation ownership

<!-- Identify the requirement/issue, existing decision owner and authoritative rule.
State observable acceptance criteria, affected consumers and browser/native risks.
List validation.json updates, or explain why its existing selections remain sufficient.
For a CI miss or flaky fixture, identify the owning correction and focused regression.
For CI changes, explain which failures require Windows or macOS and how you
verified equivalent coverage for any work moved to Ubuntu. See
docs/ci-maintenance.md#choose-the-runner-for-each-check. -->

## Checklist

- [ ] `make standards-check` passes (structural ownership/references only)
- [ ] Affected tests and static checks are recorded below, with pending checks identified.
- [ ] Before merge, required CI checks pass on the current PR head. For full-scope changes, verify the workspace tests and strict Clippy results. For a documentation-only selection, record the scope decision.
- [ ] New behaviour is covered by assertions that fail for the old/incorrect behaviour
- [ ] Applicable restart, revocation, persistence failure, boundary and account-switch races are covered (or gaps explained below)
- [ ] Platform-specific changes have native evidence on affected platforms; browser mocks alone do not establish native correctness
- [ ] Networking changes ship an integration assertion (discovery/relay)
- [ ] AI eval / smoke gate run when code, prompts, model config, agent rules, or core flows changed (`make eval-smoke`; `make ai-eval` for prompt/model/agent changes; `make smoke-full` for release-critical flow changes)
- [ ] Owning guides in `docs/` updated for changes to protocols or user flows
- [ ] Applicable maintenance inventory items reviewed, with evidence, justified exclusions and owned follow-ups recorded below

## Change alignment

<!-- Use docs/development/maintenance-checklist.md. List only applicable M01–M20 items.
For each, record aligned / action required / not applicable / not checked,
the reviewed source/scope, evidence and justified exclusions. Name an owner/role,
tracking issue or companion PR, and completion condition for unresolved work.
Keep local validation, deployed publication and external/native/model evidence
separate. A follow-up does not waive required merge or release gates. -->

## Validation

<!-- List executed local checks and CI links separately. If you ran optional
comprehensive local preparation (scripts/prepare-pr.sh or scripts/check-health.sh),
include its result and tested revision here. -->

<!-- See docs/quality-gates.md. Record the exact tested commit, platform,
test names/actions links and failing-baseline evidence. Separate PASS, FAIL,
SKIPPED and INCONCLUSIVE. Coverage percentages alone are not proof of correctness. -->

## Risks and evidence gaps

<!-- List applicable scenarios not exercised, surviving mutations and their
triage, runner limitations, compatibility risks, and rollback. "Not applicable"
is acceptable with a reason; do not claim an unobserved platform is verified. -->

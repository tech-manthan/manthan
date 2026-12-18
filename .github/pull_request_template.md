## What and why

<!-- What this change does and why. Link the phase doc item (docs/phases/PHASE-N-*.md) and any spec or ADR it touches. -->

## Workstream

<!-- e.g. Phase 1.C. Paths changed outside this workstream's ownership need a row in docs/phases/requests.md. -->

## Definition of done (docs/phases/README.md section 5)

- [ ] Tests first where practical (unit tests in the crate, integration tests in `tests/`)
- [ ] `just check` passes: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo deny check`
- [ ] Public items documented; module header says what the module is for
- [ ] Spec/doc updated if behaviour changed
- [ ] New behaviour is behind a feature flag (ARCHITECTURE-PLAN section 12.3)
- [ ] The phase doc's checklist item is ticked with the commit hash
- [ ] Verified by running the commands and reading the output; failures reported as failures

## Hard rules

- [ ] No secrets in git; no hard-coded domains, ports or model names (config or flags only)
- [ ] New dependencies are permissively licensed (`cargo deny check` passes)
- [ ] No new `unsafe` outside crates that list it in their README

## Verification

<!-- Commands you ran and the key output. -->

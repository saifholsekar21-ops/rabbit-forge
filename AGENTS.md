# Rabbit Forge engineering guide

## Product contract

Rabbit Forge is a webhook delivery system, not a workflow builder. Preserve these guarantees in code and documentation:

- Target at-least-once delivery; never claim exactly-once delivery.
- Acknowledge event acceptance only after the durable database transaction commits.
- Never hold a database transaction open while making an outbound HTTP request.
- Use stable delivery IDs so consumers can deduplicate repeated attempts.
- Treat ordering as best-effort until a stronger ordering contract is implemented and tested.
- Do not expose a feature as working until its backend path exists.

## Code standards

- Prefer small modules with one clear responsibility.
- Use descriptive names and explicit error types; avoid generic catch-all handling.
- Validate data at trust boundaries, not only in the UI.
- Keep secrets out of source, logs, browser bundles, and error messages.
- Add tests with each behavior change. Include failure-path tests, not only happy paths.
- Avoid placeholder abstractions, empty directories, generated boilerplate, and arbitrary file-count targets.
- Document non-obvious trade-offs in ADRs.

## Frontend

- Use Meta Astryx components and tokens for shared UI primitives.
- Use custom React components for webhook-specific workflows.
- Follow the Astryx guide and CLI output rather than guessing component APIs.
- Keep preview/sample data explicitly labeled. Disable controls that do not have a real action yet.
- Preserve keyboard access, focus visibility, responsive layouts, and accessible names.

## Rust services

- Keep handlers thin; move business rules into testable modules.
- Use typed domain values and structured errors.
- Keep I/O boundaries explicit.
- Use short database transactions for claims and persistence.
- Add integration tests for database and delivery behavior before calling it production-ready.

## Before changing UI

Install the pinned Astryx CLI and initialize the project guide:

```bash
pnpm --filter @rabbit-forge/dashboard exec astryx init
```

Official reference: https://github.com/meta/astryx/tree/main/packages/core#quick-start

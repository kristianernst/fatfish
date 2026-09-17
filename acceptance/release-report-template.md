# M1 release evidence report

Status: NOT RUN. This template does not establish release readiness.

Native-session class bookkeeping (fake vs live vs physical vs personal-authz)
lives in [`docs/acceptance/`](../docs/acceptance/). It is not this release
report and does not pass SP-01/02/03.

## Build and environment
Record app commit, toolchains, signed identity (no private keys), dependency/source IDs, macOS/browser/app versions, hardware, battery/power mode, capture grants, fixture versions and configuration digest.

## Blocking native spikes
For SP-01 through SP-06: method, raw non-content measurements, findings, supported configurations, residual limitations, fallback and owner sign-off.

## Safety and privacy
Attach SEC-01 through SEC-14 results, threat review, data-flow/egress review, SQLCipher/wrong-key results, temp/log review, and deletion tests. Every failure has a disposition. No generic “all passed” without traceable evidence.

## Coverage and usefulness
Per adapter and modality: eligible states, successful states, unsupported states, exclusions, dropped captures, exact fidelity, attribution errors, and capture latency. Show all denominators. Include FID and UX tests.

## Performance and reliability
Attach PERF and REL results, percentiles, sustained memory/CPU/handle timelines, storage sizes and failure injections. Values in the specification remain targets until measured.

## Release decision
List supported and disabled capabilities. State all remaining risks and required operator instructions. Record reviewer names/date and a yes/no release decision.

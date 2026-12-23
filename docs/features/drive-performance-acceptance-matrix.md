# Drive and transfer performance acceptance matrix

This matrix is the execution checklist for the shared transfer and range-read
optimizations. The performance guide remains the owner of resource limits and
the feature guides remain the owners of protocol behavior.

## Recording rules

Every result records the commit, build profile, operating system, topology,
payload size, sample count, route, and whether the run used a clean temporary
directory. Report median, range, and unresolved failures. A functional pass
does not establish a performance pass.

| Workload | Command or fixture | Required measurements | Acceptance evidence | Current state |
| --- | --- | --- | --- | --- |
| Range recovery over authenticated loopback | `cargo test -p mesh-talk-core --lib measure_large_file_range_transfer_over_loopback -- --ignored --nocapture` | wall time, turns, first verified chunk, completion, export time | matching digest and no partial publication | Executed when resources permit |
| Direct encrypted transfer | `measure_direct_file_transfer_phases` fixture | offer, admission, first byte, verified export, CPU, RSS, I/O | phase timings remain separate and bytes match | Existing fixture, fresh baseline required |
| Single-source large transfer | `large_file_range_resumes_verified_export_over_loopback` | throughput, retransmitted bytes, worker turns, peak staging | resumed prefix is reused and final digest matches | Functional coverage exists |
| Two-source repair | drive replica resume tests | per-source useful bytes, damaged segment recovery, duplicate requests | damaged source is replaced without corrupting ordered output | Functional coverage exists |
| Slow and fast sources | adaptive concurrency simulation plus real two-source run | total time, source contribution, in-flight ranges | slow source is deprioritized and returns when needed | Simulation exists, physical run missing |
| Mailbox concurrent writes | post-office drive stress fixture | admitted writes, busy responses, retry time, disk peak | bounded queue, no data mixing, all accepted payloads match | Stress evidence exists, real-network throughput missing |
| Random range reads | progressive range fixture | p50/p95 latency, bytes read, cancellation time, reader count | bounded response, cancellation releases reader and storage | Functional limits documented, benchmark missing |
| Idle resource behavior | headless resource benchmark | CPU, RSS, sockets, tasks, disk bytes | no new polling or retained work while idle | Existing resource benchmark required |
| Failure recovery | injected disconnect, bad segment, stale authorization, full disk | recovery time, retained bytes, cleanup result | no clobber, no orphan staging, explicit failure | Functional tests exist, resource samples missing |

## Verdict rules

- **Pass** means the functional assertions pass and all required measurements
  are present against a matched baseline.
- **Insufficient evidence** means behavior passed but a required route,
  platform, resource sample, or repeated measurement is absent.
- **Fail** means a boundedness, integrity, cancellation, authorization, or
  cleanup assertion failed.

Do not convert loopback results into WAN or relay claims. Do not treat a busy
response count as throughput. A throughput comparison requires the same
payload, route, build profile, host class, and sample count on both revisions.

## Current review verdict

The shared implementation has functional coverage for integrity, ordered
repair, bounded concurrency, cancellation, and failure recovery. Performance
acceptance remains **insufficient evidence** for physical multi-source
throughput, post-office network throughput, random range latency, and sustained
disk pressure. Those are the next benchmark targets. No additional production
optimization should be selected until these rows have matched measurements.

### Latest loopback sample

On 2026-12-23, revision `afc77a02c` passed
`measure_large_file_range_transfer_over_loopback` on macOS 15.4.1
(`aarch64-apple-darwin`) using an isolated direct-Cargo target. The 8 MiB
payload used 171 chunks and 22 turns. The measured transfer phase was
4.888750417 seconds and the test wall time was 7.91 seconds. This is a single
loopback sample and is evidence of functional completion, not a throughput
baseline for LAN, WAN, relay, or multi-source paths.

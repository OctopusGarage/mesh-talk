# Distributed group voice Opus media

After [per-speaker negotiation](../network-design-reference.md#distributed-audio-codec-negotiation),
each listener decodes the selected codec for that generation. The feedback
and repair rules below apply only to `opus-adaptive`.

## Rate feedback

Adaptive Opus starts at 24 kbps. Each listener measures original arrivals in
the existing three-second window with more than 60 expected frames. Count
repaired frames as missing for feedback. At 4% loss request 16 kbps. Require
two consecutive windows at or below 1% loss to recover from 16 and three to
request 32. Other windows request 24 unless still recovering. Send a
`quality` signal on change or after nine seconds of qualified traffic, at
most one outstanding per subscription. Accept only newer sequence reports
from the current listener grant, stream and generation. Take the lowest
request, treating unknown or 16-second-old reports as 24. Decrease immediately
and space increases by at least three seconds. Rate changes keep the same
generation.

## Packet repair

Each packet carries one 20 ms mono frame. The 16, 24 and 32 kbps payloads
are 40, 60 and 80 bytes respectively. For a complete 16 kbps triplet starting
at a multiple of three, append the XOR of the first two frames and a final
marker byte of 1 to the third frame before sealing (81 bytes total). Within
the reorder window, either missing protected frame can be reconstructed from
its authenticated partner and carrier. A missing carrier or two erasures
leave a gap. WebCodecs receives a continuous decoder clock with a bounded
mapping back to the original sequence numbers.

## Capture and playout

Only during explicit mute with one adaptive generation, keep 300 ms of
quiet audio (absolute samples at most 0.0003) and then send one frame per
400 ms. Resume immediately on unmute or activity. Assign sequence numbers
only to transmitted capture slots. The change in cadence can reveal mute
state. Ordinary pauses in speech leave the cadence unchanged.

Opus playout tracks each speaker's arrival variation, targets
60–100 ms and varies playback speed by at most 1%. Long pauses reset the
estimate. The nine-node and 140 ms lookahead limits still apply.

## Replacement and fallback

Retire a working subscription only after its replacement decodes. Order
authenticated Opus packets within a two-frame window and skip gaps beyond
that window. Cap pending work at four frames per codec. Close codecs on
retirement and ignore their late callbacks. An encoder failure disables
Opus publication for the call. A decoder failure requests PCMU from that
speaker for the rest of its roster membership. Neither failure authorizes
interpreting an Opus packet as PCMU.

## Verification

Run `npm run e2e -- e2e/group-voice-fanout.spec.ts` in `frontend/`.
Check default Opus packet sizes, all receive directions, a listener forcing
PCMU and a listener without WebCodecs. Compare the
[offline benchmark](../evals/README.md#distributed-voice-benchmark) separately.
Validate physical WebViews and mixed installed releases separately.

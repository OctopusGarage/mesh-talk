package main

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/netip"
	"sync/atomic"
	"testing"
	"testing/synctest"
	"time"

	"tailscale.com/client/local"
	"tailscale.com/ipn/ipnstate"
	"tailscale.com/types/key"
)

type probeTransport func(*http.Request) (any, error)

func (f probeTransport) RoundTrip(r *http.Request) (*http.Response, error) {
	value, err := f(r)
	if err != nil {
		return nil, err
	}
	body, err := json.Marshal(value)
	if err != nil {
		return nil, err
	}
	return &http.Response{StatusCode: 200, Body: io.NopCloser(bytes.NewReader(body))}, nil
}

// Drive the real LocalAPI client with virtual time, including cancellation
// of a lost request and a pong that arrives after the second attempt starts.
func TestProbeDeadline(t *testing.T) {
	const second = time.Second
	const ms = time.Millisecond
	for _, tc := range []struct {
		name                          string
		status, first, second, cancel time.Duration
		want                          string
		count                         int32
		elapsed                       time.Duration
	}{
		{"normal", 10 * ms, 40 * ms, 0, 0, `{"kind":"direct","latency_ms":40}`, 1, 50 * ms},
		{"blocked status", 4 * second, 0, 0, 0, `{"kind":"status_timed_out"}`, 0, 3 * second},
		{"first lost", 0, 4 * second, 40 * ms, 0, `{"kind":"derp","latency_ms":40,"retried":true}`, 2, 1040 * ms},
		{"first slow", 0, 1200 * ms, 4 * second, 0, `{"kind":"direct","latency_ms":1200,"retried":true}`, 2, 1200 * ms},
		{"both lost", 80 * ms, 4 * second, 4 * second, 0, `{"kind":"timed_out","retried":true}`, 2, 3 * second},
		{"slow status", 2500 * ms, 4 * second, 0, 0, `{"kind":"timed_out"}`, 1, 3 * second},
		{"cancelled", 0, 2 * second, 0, 80 * ms, `{"kind":"unavailable"}`, 1, 80 * ms},
		{"cancel both", 0, 2 * second, 2 * second, 1100 * ms, `{"kind":"unavailable","retried":true}`, 2, 1100 * ms},
	} {
		t.Run(tc.name, func(t *testing.T) {
			synctest.Test(t, func(t *testing.T) {
				var reads, pings, active atomic.Int32
				transport := probeTransport(func(r *http.Request) (any, error) {
					active.Add(1)
					defer active.Add(-1)
					var data any
					delay := tc.status
					switch r.URL.Path {
					case "/localapi/v0/status":
						reads.Add(1)
						data = ipnstate.Status{BackendState: "Running", Peer: map[key.NodePublic]*ipnstate.PeerStatus{
							{}: {ID: "bound", Online: true, TailscaleIPs: []netip.Addr{netip.MustParseAddr("100.64.0.2")}},
						}}
					case "/localapi/v0/ping":
						if r.URL.Query().Get("ip") != "100.64.0.2" || r.URL.Query().Get("type") != "disco" {
							t.Error("expected discovery ping to the bound node")
						}
						if pings.Add(1) == 1 {
							delay = tc.first
							data = ipnstate.PingResult{Endpoint: "private", LatencySeconds: delay.Seconds()}
						} else {
							delay = tc.second
							data = ipnstate.PingResult{DERPRegionID: 1, LatencySeconds: delay.Seconds()}
						}
					default:
						t.Error("unexpected LocalAPI call")
					}
					select {
					case <-r.Context().Done():
						return nil, r.Context().Err()
					case <-time.After(delay):
						return data, nil
					}
				})
				n := node{client: &local.Client{OmitAuth: true, UseSocketOnly: true, Transport: transport}}
				ctx, cancel := context.WithCancel(t.Context())
				defer cancel()
				if tc.cancel != 0 {
					time.AfterFunc(tc.cancel, cancel)
				}
				start := time.Now()
				got, err := json.Marshal(n.probePath(ctx, "bound").Path)
				if err != nil || string(got) != tc.want || reads.Load() != 1 || pings.Load() != tc.count || time.Since(start) != tc.elapsed || active.Load() != 0 {
					t.Fatalf("got %s after %v, reads=%d pings=%d still active=%d", got, time.Since(start), reads.Load(), pings.Load(), active.Load())
				}
			})
		})
	}
}

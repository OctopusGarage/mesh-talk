package main

import (
	"context"
	"encoding/json"
	"io"
	"net"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strconv"
	"testing"
	"time"

	"tailscale.com/ipn/ipnstate"
	"tailscale.com/net/netns"
	"tailscale.com/tstest/integration"
	"tailscale.com/tstest/integration/testcontrol"
	"tailscale.com/types/logger"
)

func TestMain(m *testing.M) {
	clearEnrollmentEnvironment()
	if marker := os.Getenv("MESH_TSNET_EXIT_MARKER"); marker != "" && len(os.Args) == 1 {
		runCrashFixture(marker)
		return
	}
	os.Exit(m.Run())
}

func TestProbeEvidence(t *testing.T) {
	for _, test := range []struct {
		pong *ipnstate.PingResult
		want string
	}{
		{nil, `{"kind":"unavailable"}`},
		{&ipnstate.PingResult{Err: "sensitive error", Endpoint: "private"}, `{"kind":"unavailable"}`},
		{&ipnstate.PingResult{Endpoint: "private", NodeName: "secret", LatencySeconds: .017}, `{"kind":"direct","latency_ms":17}`},
		{&ipnstate.PingResult{DERPRegionID: 1, DERPRegionCode: "private", LatencySeconds: .031}, `{"kind":"derp","latency_ms":31}`},
		{&ipnstate.PingResult{PeerRelay: "private", LatencySeconds: .001}, `{"kind":"peer_relay","latency_ms":1}`},
		{&ipnstate.PingResult{NodeIP: "private"}, `{"kind":"unknown"}`},
	} {
		got, err := json.Marshal(classifyPath(test.pong))
		if err != nil || string(got) != test.want {
			t.Errorf("path evidence: got %s, want %s", got, test.want)
		}
	}
}

func TestPrivateProfile(t *testing.T) {
	root := t.TempDir()
	dir := filepath.Join(root, "primary")
	release, err := claim(dir)
	if err != nil {
		t.Fatal(err)
	}
	defer release()
	if _, err := claim(dir); err == nil {
		t.Fatal("two writers for the same node")
	}
	if err := os.Symlink(dir, filepath.Join(root, "link")); err == nil {
		if _, err := claim(filepath.Join(root, "link")); err == nil {
			t.Fatal("followed profile symlink")
		}
	}
}

func TestEmbeddedNodes(t *testing.T) {
	netns.SetEnabled(false)
	defer netns.SetEnabled(true)
	control := &testcontrol.Server{DERPMap: integration.RunDERPAndSTUN(t, logger.Discard, "127.0.0.1"), RequireAuth: true, Logf: logger.Discard}
	control.HTTPTestServer = httptest.NewServer(control)
	defer control.HTTPTestServer.Close()
	ctx, cancel := context.WithTimeout(t.Context(), 40*time.Second)
	defer cancel()
	open := func(dir, name string) *node {
		n, err := startNode(dir, name, control.HTTPTestServer.URL)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(n.close)
		return n
	}
	wait := func(n *node, match func(snapshot) bool) snapshot {
		t.Helper()
		var state snapshot
		for ctx.Err() == nil {
			var err error
			state, err = n.status(ctx, true)
			if err != nil {
				t.Fatal(err)
			}
			if match(state) {
				return state
			}
			time.Sleep(50 * time.Millisecond)
		}
		t.Fatalf("timeout at %s with %d peers", state.State, len(state.Peers))
		return snapshot{}
	}
	enroll := func(n *node) snapshot {
		login := wait(n, func(s snapshot) bool { return s.LoginURL != "" })
		redacted, err := n.status(ctx, false)
		if err != nil || redacted.LoginURL != "" {
			t.Fatal("login URL leaked through status")
		}
		if !control.CompleteAuth(login.LoginURL) {
			t.Fatal("missing login challenge")
		}
		return wait(n, func(s snapshot) bool { return s.State == "Running" && s.ID != "" })
	}
	dir := filepath.Join(t.TempDir(), "a")
	a := open(dir, "alpha")
	alice := enroll(a)
	a.close()
	a = open(dir, "alpha")
	restored := wait(a, func(s snapshot) bool { return s.State == "Running" || s.LoginURL != "" })
	if restored.ID != alice.ID || restored.LoginURL != "" {
		t.Fatal("node identity was lost on restart")
	}
	b := open(filepath.Join(t.TempDir(), "b"), "beta")
	bob := enroll(b)
	if bob.ID == alice.ID {
		t.Fatal("profiles share identity")
	}
	for _, n := range []*node{a, b} {
		wait(n, func(s snapshot) bool { return len(s.Peers) == 1 })
	}
	if _, err := a.dial(ctx, "tcp", "127.0.0.1"); err == nil {
		t.Fatal("accepted arbitrary target")
	}
	t.Run("private path probe", func(t *testing.T) {
		s := session{n: a}
		expired, stop := context.WithDeadline(ctx, time.Now().Add(-time.Second))
		defer stop()
		dial, _ := s.execute(expired, request{Op: "mesh_dial", Peer: bob.ID})
		if dial.Error != "mesh_dial_timeout" {
			t.Fatalf("lost helper deadline: %s", dial.Error)
		}
		missing, _ := s.execute(ctx, request{Op: "mesh_dial", Peer: "absent"})
		if missing.Error != "mesh_unavailable" {
			t.Fatal("missing route mistaken for timeout")
		}
		bad, _ := s.execute(ctx, request{Op: "mesh_path", Peer: "127.0.0.1"})
		if bad.Error == "" {
			t.Fatal("accepted a host endpoint")
		}
		res, _ := s.execute(ctx, request{Op: "mesh_path", Peer: bob.ID})
		if res.Error != "" {
			t.Fatal("a known embedded peer must support a path probe", res.Error)
		}
		raw, err := json.Marshal(res)
		var result struct {
			Path struct {
				Kind    string
				Latency uint64 `json:"latency_ms"`
			}
		}
		if err != nil || json.Unmarshal(raw, &result) != nil || (result.Path.Kind != "direct" && result.Path.Kind != "derp" && result.Path.Kind != "peer_relay") {
			t.Fatal("no usable path evidence")
		}
		if os.Getenv("TS_DEBUG_ALWAYS_USE_DERP") == "true" && result.Path.Kind != "derp" {
			t.Fatal("a relay-only discovery reply was misclassified")
		}
		t.Log("initial path", result.Path.Kind)
	})
	for _, network := range []string{"tcp", "udp"} {
		t.Run(network, func(t *testing.T) {
			listener, err := b.listen(network)
			if err != nil {
				t.Fatal(err)
			}
			defer listener.Close()
			result := make(chan error, 1)
			go func() {
				conn, err := b.accept(ctx, listener, alice.ID)
				if err == nil {
					defer conn.Close()
					err = exchange(conn, "ping", "pong")
				}
				result <- err
			}()
			conn, err := a.dial(ctx, network, bob.ID)
			if err != nil {
				t.Fatal(err)
			}
			defer conn.Close()
			conn.SetDeadline(time.Now().Add(10 * time.Second))
			if _, err := conn.Write([]byte("ping")); err != nil {
				t.Fatal(err)
			}
			if err := exchange(conn, "pong", ""); err != nil {
				t.Fatal(err)
			}
			if err := <-result; err != nil {
				t.Fatal(err)
			}
		})
	}
	t.Run("warm path", func(t *testing.T) {
		res := b.probePath(ctx, alice.ID)
		if res.Path == nil || res.Path.Latency == 0 {
			t.Fatal("missing reverse probe response after exchange")
		}
		if os.Getenv("TS_DEBUG_ALWAYS_USE_DERP") == "true" && res.Path.Kind != "derp" {
			t.Fatal("the reverse probe did not use the test relay")
		}
		t.Log("reverse path", res.Path.Kind)
	})
	t.Run("mesh packet budget", func(t *testing.T) {
		testMeshPacketBudget(t, ctx, a, b, alice.ID)
	})
	t.Run("interrupted mesh dial", func(t *testing.T) {
		// Both peers are enrolled, but no mesh listener is armed on b yet.
		s := session{n: a}
		dial, _ := s.execute(ctx, request{Op: "mesh_dial", Peer: bob.ID})
		if dial.Error != "mesh_connect_failed" || dial.Bridge != nil {
			t.Fatalf("unexpected mesh connection result %q", dial.Error)
		}
	})
	t.Run("unexpected peer", func(t *testing.T) {
		l, err := b.listen("tcp")
		if err != nil {
			t.Fatal(err)
		}
		defer l.Close()
		c, err := a.dial(ctx, "tcp", bob.ID)
		if err != nil {
			t.Fatal(err)
		}
		defer c.Close()
		if conn, err := b.accept(ctx, l, "unrelated"); err != errUnavailable {
			if conn != nil {
				conn.Close()
			}
			t.Fatal("accepted a connection without verifying the expected identity")
		}
	})
	t.Run("passive mesh listener", func(t *testing.T) {
		session := session{n: b}
		defer session.stopMesh()
		claim := func(h *handoff) net.Conn {
			t.Helper()
			if h == nil {
				t.Fatal("missing handoff")
			}
			c, err := net.DialTimeout("tcp4", "127.0.0.1:"+strconv.Itoa(h.Port), claimTimeout)
			if err != nil {
				t.Fatal(err)
			}
			t.Cleanup(func() { c.Close() })
			c.SetDeadline(time.Now().Add(10 * time.Second))
			if _, err = io.WriteString(c, h.Token); err != nil {
				t.Fatal(err)
			}
			return c
		}
		feed := claim(session.mesh(ctx, request{Op: "mesh_watch"}).Bridge)
		notices := json.NewDecoder(feed)
		for range 2 {
			// A pending accept must not occupy the status or shutdown path.
			if res, _ := session.execute(ctx, request{Op: "status"}); res.Status == nil || res.Status.ID != bob.ID {
				t.Fatal("lost control channel")
			}
			remote, err := a.dialPort(ctx, "tcp", bob.ID, meshPort)
			if err != nil {
				t.Fatal(err)
			}
			defer remote.Close()
			var notice struct {
				Peer   string
				Bridge *handoff
			}
			if err := notices.Decode(&notice); err != nil || notice.Peer != alice.ID {
				t.Fatalf("wrong incoming identity: %v", err)
			}
			local := claim(notice.Bridge)
			if _, err := io.WriteString(remote, "mesh"); err != nil {
				t.Fatal(err)
			}
			if err := exchange(local, "mesh", ""); err != nil {
				t.Fatal(err)
			}
			local.Close()
		}
	})
	if err := a.logout(ctx); err != nil {
		t.Fatal(err)
	}
	if _, err := a.dial(ctx, "tcp", bob.ID); err == nil {
		t.Fatal("dial allowed after logout")
	}
	a.close()
	a = open(dir, "alpha")
	loggedOut := wait(a, func(s snapshot) bool { return s.State == "Running" || s.LoginURL != "" })
	if loggedOut.State == "Running" || loggedOut.ID != "" {
		t.Fatal("logout did not survive restart")
	}
}

func exchange(c net.Conn, want, reply string) error {
	c.SetDeadline(time.Now().Add(10 * time.Second))
	buf := make([]byte, len(want))
	if _, err := io.ReadFull(c, buf); err != nil {
		return err
	}
	if string(buf) != want {
		return io.ErrUnexpectedEOF
	}
	if reply != "" {
		_, err := c.Write([]byte(reply))
		return err
	}
	return nil
}

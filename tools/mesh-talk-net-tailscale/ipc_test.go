package main

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net"
	"os"
	"strconv"
	"strings"
	"testing"
	"time"
)

func TestPackageProbeDoesNotEnroll(t *testing.T) {
	var out bytes.Buffer
	serve(t.Context(), strings.NewReader("{\"op\":\"check\"}\n{\"op\":\"status\"}\n{\"op\":\"stop\"}\n"), &out)
	if out.String() != "{\"probe\":\"mesh-talk-tsnet/1\"}\n{\"error\":\"not_started\"}\n{}\n" {
		t.Fatal("package probe must leave helper unstarted")
	}
}

func TestControlProtocol(t *testing.T) {
	// A request must not start a node implicitly. Validation runs without a profile.
	for _, request := range []string{`{"op":"login"}`, `{"op":"dial","id":"127.0.0.1"}`, `{"op":"start","auth_key":"sensitive"}`, `{"op":"status","op2":true}`, `not-json`} {
		var b bytes.Buffer
		serve(context.Background(), strings.NewReader(request+"\n"), &b)
		var r map[string]any
		if json.Unmarshal(b.Bytes(), &r) != nil || r["error"] == nil || strings.Contains(b.String(), "sensitive") {
			t.Errorf("invalid response for rejected request: %q", b.String())
		}
	}
	var b bytes.Buffer
	serve(t.Context(), strings.NewReader(strings.Repeat("a", 8193)+"\n"), &b)
	if b.Len() != 0 {
		t.Error("oversized input must close IPC")
	}
}

func TestSeparateControlProfiles(t *testing.T) {
	root := t.TempDir()
	a, err := profileDir(root, "")
	if err != nil {
		t.Fatal(err)
	}
	b, err := profileDir(root, "https://headscale.example.com")
	if err != nil || a == b {
		t.Fatal("control servers share profile")
	}
	for _, bad := range []string{"http://example.com", "https://user:pw@host", "https://host?token=x", "file:///tmp/path", "https://"} {
		if _, err := profileDir(root, bad); err == nil {
			t.Fatal("accepted invalid control URL")
		}
	}
}

func TestClearEnrollmentEnvironment(t *testing.T) {
	for _, name := range []string{"TS_AUTHKEY", "TS_AUTH_KEY", "TS_CONTROL_URL", "TS_CLIENT_SECRET", "TSNET_FORCE_LOGIN"} {
		t.Setenv(name, "should-not-be-used")
		clearEnrollmentEnvironment()
		if _, ok := os.LookupEnv(name); ok {
			t.Errorf("inherited %s", name)
		}
	}
}

func TestBridgeScope(t *testing.T) {
	s := session{n: &node{}}
	if res, _ := s.execute(t.Context(), request{Op: "mesh_accept"}); res.Error != "not_listening" {
		t.Fatal("unarmed accept")
	}
	remote, peer := net.Pipe()
	defer peer.Close()
	var bridges bridgeSet
	defer bridges.close()
	lease, err := bridges.attach(remote)
	if err != nil {
		t.Fatal(err)
	}
	local, err := net.Dial("tcp4", net.JoinHostPort("127.0.0.1", strconv.Itoa(lease.Port)))
	if err != nil {
		t.Fatal(err)
	}
	defer local.Close()
	if _, err = local.Write([]byte(strings.Repeat("x", 64) + "invalid")); err != nil {
		t.Fatal(err)
	}
	peer.SetReadDeadline(time.Now().Add(2 * time.Second))
	if n, err := peer.Read(make([]byte, 1)); n != 0 || err != io.EOF {
		t.Fatalf("invalid local credential reached mesh: %d %v", n, err)
	}
}

func TestBridgeRetirementAndCapacity(t *testing.T) {
	var bridges bridgeSet
	defer bridges.close()
	peers := make([]net.Conn, 0, maxBridges)
	for i := 0; i < maxBridges; i++ {
		stream, peer := net.Pipe()
		defer peer.Close()
		peers = append(peers, peer)
		if _, err := bridges.attach(stream); err != nil {
			t.Fatal(err)
		}
	}
	stream, peer := net.Pipe()
	defer peer.Close()
	if _, err := bridges.attach(stream); err == nil {
		t.Fatal("admitted over capacity")
	}
	bridges.close()
	for _, p := range append(peers, peer) {
		if _, err := p.Read(make([]byte, 1)); err != io.EOF {
			t.Fatalf("leaked pending stream: %v", err)
		}
	}
}

func TestWatchRetirement(t *testing.T) {
	l, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	s := session{n: &node{}}
	res := s.startWatch(l)
	if res.Bridge == nil {
		t.Fatal("missing watch handoff")
	}
	if res := s.mesh(t.Context(), request{Op: "mesh_listen"}); res.Error != "busy" {
		t.Fatal("overlapping listener")
	}
	s.stopMesh()
	if c, err := net.Dial("tcp4", l.Addr().String()); err == nil {
		c.Close()
		t.Fatal("watch listener leaked")
	}
	if len(s.bridges.slots) != 0 {
		t.Fatal("watch handoff leaked")
	}
}

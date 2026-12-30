package main

import (
	"bufio"
	"context"
	"encoding/json"
	"fmt"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"tailscale.com/tstest/integration"
	"tailscale.com/tstest/integration/testcontrol"
	"tailscale.com/types/logger"
)

// Exercise the production pipes, with no external account or host daemon.
func TestRustHost(t *testing.T) {
	host, helper := os.Getenv("MESH_TSNET_HOST"), os.Getenv("MESH_TSNET_HELPER")
	if host == "" && helper == "" {
		t.Skip("run the headless host check to supply both binaries")
	}
	newControl := func() *testcontrol.Server {
		control := &testcontrol.Server{DERPMap: integration.RunDERPAndSTUN(t, logger.Discard, "127.0.0.1"), RequireAuth: true, Logf: logger.Discard}
		control.HTTPTestServer = httptest.NewServer(control)
		t.Cleanup(control.HTTPTestServer.Close)
		return control
	}
	control := newControl()
	ctx, cancel := context.WithTimeout(t.Context(), 55*time.Second)
	t.Cleanup(cancel)
	type client struct {
		send  func(string)
		read  func() string
		stop  func()
		crash func()
	}
	start := func(root, name string) client {
		cmd := exec.CommandContext(ctx, host, helper, root, name, control.HTTPTestServer.URL)
		cmd.Env = append(os.Environ(), "TS_AUTHKEY=invalid-test-key", "TSNET_FORCE_LOGIN=1")
		input, err := cmd.StdinPipe()
		if err != nil {
			t.Fatal(err)
		}
		output, err := cmd.StdoutPipe()
		if err != nil {
			t.Fatal(err)
		}
		if err = cmd.Start(); err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() {
			if cmd.ProcessState == nil {
				input.Close()
				cmd.Wait()
			}
		})
		scanner := bufio.NewScanner(output)
		read := func() string {
			t.Helper()
			if !scanner.Scan() {
				t.Fatal("host closed its output")
			}
			return scanner.Text()
		}
		if read() != "ready" {
			t.Fatal("host did not start")
		}
		return client{
			send: func(line string) {
				if _, err := fmt.Fprintln(input, line); err != nil {
					t.Fatal(err)
				}
			},
			read: read,
			crash: func() {
				t.Helper()
				if err := cmd.Process.Kill(); err != nil {
					t.Fatal(err)
				}
				input.Close()
				if cmd.Wait() == nil {
					t.Fatal("expected an abnormal host exit")
				}
			},
			stop: func() {
				input.Close()
				if err := cmd.Wait(); err != nil {
					t.Fatal(err)
				}
			},
		}
	}
	await := func(c client, authorize bool, peers int) snapshot {
		t.Helper()
		for ctx.Err() == nil {
			c.send("status")
			var s snapshot
			raw := c.read()
			if json.Unmarshal([]byte(raw), &s) != nil || strings.Contains(raw, "login_url") {
				t.Fatal("invalid or sensitive status")
			}
			if s.State == "Running" && len(s.Peers) == peers {
				return s
			}
			if authorize {
				c.send("login")
				url := c.read()
				if strings.HasPrefix(url, control.HTTPTestServer.URL+"/auth/") {
					if !control.CompleteAuth(url) {
						t.Fatal("unrecognized login")
					}
					authorize = false
				}
			}
			time.Sleep(50 * time.Millisecond)
		}
		t.Fatal("node did not reach the expected state")
		return snapshot{}
	}
	root := t.TempDir()
	a := start(root, "host-a")
	first := await(a, true, 0)
	a.stop() // EOF must release the lock and preserve identity.
	a = start(root, "host-a")
	if await(a, false, 0).ID != first.ID {
		t.Fatal("identity changed")
	}
	// Simulate the desktop process disappearing without a stop command.
	// Its private pipe must close and the helper must release the profile.
	dir, err := profileDir(root, control.HTTPTestServer.URL)
	if err != nil {
		t.Fatal(err)
	}
	if release, err := claim(dir); err == nil {
		release()
		t.Fatal("live profile did not hold its lock")
	}
	a.crash()
	deadline := time.Now().Add(5 * time.Second)
	for {
		if release, err := claim(dir); err == nil {
			release()
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("helper retained profile after host exit")
		}
		time.Sleep(50 * time.Millisecond)
	}
	a = start(root, "host-a")
	if await(a, false, 0).ID != first.ID {
		t.Fatal("enrollment lost after host crash")
	}
	b := start(t.TempDir(), "host-b")
	second := await(b, true, 1)
	await(a, false, 1)
	// Two independent networks deliberately issue identical IPs and node IDs.
	// Hosts share a parent profile directory, but never node state or routes.
	control = newControl()
	otherA := start(root, "other-a")
	otherFirst := await(otherA, true, 0)
	otherB := start(t.TempDir(), "other-b")
	otherSecond := await(otherB, true, 1)
	if first.ID != otherFirst.ID || second.ID != otherSecond.ID ||
		len(first.IPs) == 0 || len(otherFirst.IPs) == 0 || first.IPs[0] != otherFirst.IPs[0] {
		t.Fatal("fixture did not create overlapping networks")
	}
	if await(otherA, false, 1).Peers[0].Name != "other-b" || await(a, false, 1).Peers[0].Name != "host-b" {
		t.Fatal("peer inventory crossed control domains")
	}
	a.send("probe tcp 127.0.0.1")
	if a.read() != "error dial_failed" {
		t.Fatal("arbitrary dial accepted")
	}
	for _, network := range []string{"tcp", "udp"} {
		b.send("listen " + network + " " + first.ID)
		if b.read() != "ok" {
			t.Fatal("listen failed")
		}
		b.send("answer")
		a.send("probe " + network + " " + second.ID)
		if a.read() != "ok" || b.read() != "ok" {
			t.Fatalf("%s probe failed", network)
		}
	}
	a.send("logout")
	if a.read() != "ok" {
		t.Fatal("logout failed")
	}
	a.stop()
	// Logging out on one controller must leave the other usable.
	otherB.send("listen tcp " + otherFirst.ID)
	if otherB.read() != "ok" {
		t.Fatal("second network unavailable")
	}
	otherB.send("answer")
	otherA.send("probe tcp " + otherSecond.ID)
	if otherA.read() != "ok" || otherB.read() != "ok" {
		t.Fatal("logout affected another network")
	}
	otherA.stop()
	otherB.stop()
	b.send("stop")
	b.stop()
}

// The core fixture uses independent Mesh Talk keys. Only the local test
// controller auto-enrolls the two tsnet nodes.
func TestMeshTalkCore(t *testing.T) {
	binary := os.Getenv("MESH_TSNET_CORE_TEST")
	if binary == "" {
		t.Skip("requires the core test executable")
	}
	control := &testcontrol.Server{DERPMap: integration.RunDERPAndSTUN(t, logger.Discard, "127.0.0.1"), Logf: logger.Discard}
	control.HTTPTestServer = httptest.NewServer(control)
	defer control.HTTPTestServer.Close()
	ctx, cancel := context.WithTimeout(t.Context(), 90*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, binary, "--ignored", "--test-threads=1", "node::privacy_runtime::overlay::tests::")
	cmd.Env = append(os.Environ(), "MESH_TSNET_TEST_CONTROL="+control.HTTPTestServer.URL)
	output, err := cmd.CombinedOutput()
	if err != nil || !strings.Contains(string(output), "2 passed; 0 failed") {
		t.Fatalf("Mesh Talk integration failed: %v\n%s", err, output)
	}
}

// Test-only child: run the production pipe handler and userspace stack but
// permit the fixture to terminate this process without shutdown or logout.
func runCrashFixture(marker string) {
	dir := filepath.Dir(marker)
	if !filepath.IsAbs(marker) || filepath.Base(marker) != "crash" || !strings.HasPrefix(os.Getenv("MESH_TSNET_TEST_CONTROL"), "http://127.0.0.1:") {
		os.Exit(2)
	}
	starts := filepath.Join(dir, "crash.starts")
	file, err := os.OpenFile(starts, os.O_CREATE|os.O_WRONLY|os.O_APPEND, 0600)
	if err != nil {
		os.Exit(2)
	}
	if _, err := file.Write([]byte{1}); err != nil {
		os.Exit(2)
	}
	if err := file.Close(); err != nil {
		os.Exit(2)
	}
	info, err := os.Stat(starts)
	if err != nil {
		os.Exit(2)
	}
	if info.Size() == 1 {
		go func() {
			for {
				if err := os.Remove(marker); err == nil {
					os.Exit(23)
				}
				time.Sleep(50 * time.Millisecond)
			}
		}()
	} else if err := os.WriteFile(filepath.Join(dir, "crash.restarted"), nil, 0600); err != nil {
		os.Exit(2)
	}
	main()
}

func TestDesktopRecovery(t *testing.T) {
	binary := os.Getenv("MESH_TSNET_DESKTOP_TEST")
	if binary == "" {
		t.Skip("requires the desktop unit-test executable")
	}
	control := &testcontrol.Server{DERPMap: integration.RunDERPAndSTUN(t, logger.Discard, "127.0.0.1"), Logf: logger.Discard}
	control.HTTPTestServer = httptest.NewServer(control)
	defer control.HTTPTestServer.Close()
	child, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(t.Context(), 75*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, binary, "--ignored", "--test-threads=1", "desktop_recovers_idle_child_and_reuses_pins")
	cmd.Env = append(os.Environ(), "MESH_TSNET_TEST_CONTROL="+control.HTTPTestServer.URL,
		"MESH_TSNET_TEST_CHILD="+child, "MESH_TSNET_EXIT_MARKER="+filepath.Join(t.TempDir(), "crash"))
	output, err := cmd.CombinedOutput()
	if err != nil || !strings.Contains(string(output), "1 passed; 0 failed") {
		t.Fatalf("desktop recovery failed: %v\n%s", err, output)
	}
}

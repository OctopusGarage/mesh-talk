import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

// Build tiny fixtures from source. Never launch an app or change trust,
// Keychain contents, quarantine or any TCC service on the test machine.
test(
  "local signing verifies nested code, entitlements and designated requirements",
  {
    skip: process.platform !== "darwin",
  },
  () => {
    const root = mkdtempSync(join(tmpdir(), "mesh-signing-"));
    try {
      function bundle(path, executable, id, value, plugin = false) {
        const contents = join(path, "Contents");
        mkdirSync(join(contents, "MacOS"), { recursive: true });
        writeFileSync(
          join(contents, "Info.plist"),
          `<plist version="1.0"><dict>
        <key>CFBundleIdentifier</key><string>${id}</string>
        <key>CFBundleExecutable</key><string>${executable}</string>
        <key>CFBundlePackageType</key><string>${plugin ? "BNDL" : "APPL"}</string>
      </dict></plist>`,
        );
        execFileSync(
          "clang",
          ["-x", "c", "-", "-o", join(contents, "MacOS", executable)],
          {
            input: `int main(void) { return ${value}; }`,
          },
        );
        if (!plugin) {
          bundle(
            join(contents, "PlugIns", "MeshTalkTile.docktileplugin"),
            "MeshTalkTile",
            "com.mesh-talk.desktop.tile",
            0,
            true,
          );
        }
        execFileSync(
          "/usr/bin/codesign",
          [
            "--force",
            "--sign",
            "-",
            "--identifier",
            id,
            ...(plugin
              ? []
              : [
                  "--options",
                  "runtime",
                  "--entitlements",
                  "src-tauri/entitlements.plist",
                ]),
            path,
          ],
          { stdio: "pipe" },
        );
        return path;
      }
      const first = bundle(
        join(root, "First.app"),
        "mesh-talk",
        "com.mesh-talk.desktop",
        1,
      );
      const second = bundle(
        join(root, "Second.app"),
        "mesh-talk",
        "com.mesh-talk.desktop",
        2,
      );
      const fixture = join(root, "verify");
      execFileSync(
        "clang",
        [
          "-fobjc-arc",
          "-fblocks",
          "-Wall",
          "-Werror",
          "-x",
          "objective-c",
          "-",
          "-framework",
          "Foundation",
          "-framework",
          "Security",
          "-o",
          fixture,
        ],
        {
          input: `
#import "src-tauri/macos/PermissionSigning.m"
#include <assert.h>
int main(int argc,char **argv) {
    @autoreleasepool {
        NSString *a = @(argv[1]), *b = @(argv[2]);
        NSDictionary *rights = [NSDictionary dictionaryWithContentsOfFile:@"src-tauri/entitlements.plist"];
        assert(mesh_permission_signing_state() == Unavailable);
        NSData *key = nil;
        NSData *der = generateCertificate(a.stringByDeletingLastPathComponent,&key);
        assert(der.length && key.length);
        id cert = CFBridgingRelease(SecCertificateCreateWithData(NULL, (__bridge CFDataRef)der));
        NSDictionary *identity = @{(__bridge id)kSecCodeInfoCertificates:@[cert]};
        assert(isLocal(identity) && matchesSigner(identity,der));
        NSData *other = generateCertificate(a.stringByDeletingLastPathComponent,&key);
        assert(other.length && !matchesSigner(identity,other));
        assert(![fingerprint(der,YES) isEqual:fingerprint(other,YES)]);
        assert(fingerprint(der,NO).length==64 && fingerprint(der,YES).length==40);
        assert(!trustedForSigning(der));
        assert(validBundle(a,rights,nil) && validBundle(b,rights,nil));
        assert(!validBundle(a,@{},nil));
        assert(!validBundle(a,rights,[NSData data]));
        id first = staticCode(a), second = staticCode(b);
        assert(accepts((__bridge SecStaticCodeRef)first, (__bridge SecStaticCodeRef)first));
        assert(!accepts((__bridge SecStaticCodeRef)first, (__bridge SecStaticCodeRef)second));
        assert(!accepts((__bridge SecStaticCodeRef)second, (__bridge SecStaticCodeRef)first));
        NSString *tile = [b stringByAppendingPathComponent:TilePath];
        assert(signCode(tile,TileID,nil));
        assert(signCode(b,AppID,nil));
        assert(validBundle(b,rights,nil));
        assert(signCode(tile,@"com.example.unexpected",nil));
        assert(signCode(b,AppID,nil));
        assert(!validBundle(b,rights,nil));
        assert([@"modified" writeToFile:[a stringByAppendingPathComponent:@"Contents/Info.plist"]
            atomically:YES encoding:NSUTF8StringEncoding error:NULL]);
        assert(!validBundle(a,rights,nil));
    }
    return 0;
}
`,
        },
      );
      assert.equal(execFileSync(fixture, [first, second]).length, 0);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  },
);

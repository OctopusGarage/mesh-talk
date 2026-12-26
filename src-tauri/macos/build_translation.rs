// Link the bridge into the signed executable. Hardened ad-hoc builds have
// no signing team, so library validation would reject a bundled Swift dylib.
pub fn build() {
    use std::{env, path::PathBuf, process::Command};
    println!("cargo:rerun-if-changed=macos/TranslationBridge.swift");
    println!("cargo:rerun-if-changed=macos/SpeechBridge.swift");
    println!("cargo:rerun-if-env-changed=DEVELOPER_DIR");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let target = match env::var("CARGO_CFG_TARGET_ARCH").unwrap().as_str() {
        "aarch64" => "arm64-apple-macosx11.0",
        "x86_64" => "x86_64-apple-macosx10.13",
        other => panic!("Unsupported macOS architecture: {other}"),
    };
    let query = |args: &[&str]| {
        let output = Command::new("xcrun").args(args).output().unwrap();
        assert!(output.status.success(), "xcrun failed: {args:?}");
        PathBuf::from(String::from_utf8(output.stdout).unwrap().trim())
    };
    let sdk = query(&["--sdk", "macosx", "--show-sdk-path"]);
    let swift = query(&["--find", "swiftc"]);
    let runtime = swift
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("lib/swift/macosx");
    assert!(
        Command::new(&swift)
            .args([
                "-parse-as-library",
                "-O",
                "-emit-library",
                "-static",
                "-target",
                target,
                "-sdk"
            ])
            .arg(&sdk)
            .args([
                "-module-name",
                "MeshTranslation",
                "macos/TranslationBridge.swift",
                "macos/SpeechBridge.swift",
                "-o"
            ])
            .arg(out.join("libMeshTranslation.a"))
            .status()
            .unwrap()
            .success()
    );
    for dir in [out, sdk.join("usr/lib/swift"), runtime] {
        println!("cargo:rustc-link-search=native={}", dir.display());
    }
    println!("cargo:rustc-link-lib=static=MeshTranslation");
    // Swift emits availability-aware autolinks for newer frameworks.
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    println!("cargo:rustc-link-arg=-Wl,-weak-lswiftCore,-weak-lswiftFoundation");
}

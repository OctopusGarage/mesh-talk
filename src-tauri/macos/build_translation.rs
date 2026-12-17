// A loadable library keeps Translation and SwiftUI out of the startup dependency
// graph on older Macs. Tauri signs the nested library with the app.
pub fn build() {
    use std::{env, path::PathBuf, process::Command};
    println!("cargo:rerun-if-changed=macos/TranslationBridge.swift");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut merge = Command::new("xcrun");
    merge.args(["lipo", "-create"]);
    for arch in ["arm64", "x86_64"] {
        let slice = out.join(format!("{arch}.dylib"));
        assert!(
            Command::new("xcrun")
                .args([
                    "swiftc",
                    "-O",
                    "-emit-library",
                    "-target",
                    &format!("{arch}-apple-macosx15.0"),
                    "-module-name",
                    "MeshTranslation",
                    "-Xlinker",
                    "-install_name",
                    "-Xlinker",
                    "@rpath/libMeshTranslation.dylib",
                    "macos/TranslationBridge.swift",
                    "-o"
                ])
                .arg(&slice)
                .env_remove("MACOSX_DEPLOYMENT_TARGET")
                .status()
                .unwrap()
                .success()
        );
        merge.arg(slice);
    }
    let dir = PathBuf::from("../tmp/mac-translation");
    std::fs::create_dir_all(&dir).unwrap();
    let library = dir.canonicalize().unwrap().join("libMeshTranslation.dylib");
    let staged = library.with_extension(format!("{}.tmp", std::process::id()));
    assert!(
        merge
            .arg("-output")
            .arg(&staged)
            .status()
            .unwrap()
            .success()
    );
    std::fs::rename(staged, &library).unwrap();
    println!("cargo:rustc-env=MESH_TRANSLATION_DEV={}", library.display());
}

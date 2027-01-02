#[cfg(target_os = "macos")]
#[path = "macos/build_translation.rs"]
mod build_translation;
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=windows/LinkedInput.c");
        cc::Build::new()
            .file("windows/LinkedInput.c")
            .compile("mesh_linked_input");
        println!("cargo:rustc-link-lib=wtsapi32");
        println!("cargo:rustc-link-lib=user32");
    }
    #[cfg(target_os = "macos")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        // Size optimization leaves Rust generic and nested names in the export table.
        // Only the executable can hide them. Dependencies may use an explicit export list.
        if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64")
            && std::env::var("OPT_LEVEL").as_deref() == Ok("s")
        {
            for prefix in ["__RI", "__RN"] {
                println!("cargo:rustc-link-arg-bin=mesh-talk=-Wl,-unexported_symbol,{prefix}*");
            }
        }
        build_translation::build();
        println!("cargo:rerun-if-changed=macos/MediaPicker.m");
        println!("cargo:rerun-if-changed=macos/LinkedInput.m");
        println!("cargo:rerun-if-changed=macos/LinkedDesktop.m");
        println!("cargo:rerun-if-changed=macos/SelectionOverlay.m");
        println!("cargo:rerun-if-changed=macos/PermissionGuide.m");
        println!("cargo:rerun-if-changed=macos/PermissionSigning.m");
        println!("cargo:rustc-link-arg=-Wl,-weak_framework,ScreenCaptureKit");
        let mut picker = cc::Build::new();
        picker
            .file("macos/MediaPicker.m")
            .file("macos/LinkedInput.m")
            .file("macos/LinkedDesktop.m")
            .file("macos/SelectionOverlay.m")
            .file("macos/PermissionGuide.m")
            .file("macos/PermissionSigning.m")
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .compile("mesh_media_picker");
        // Clang lowers @available to compiler-rt calls. Rust drives the final
        // executable link with -nodefaultlibs, so supply the matching archive.
        let runtime = picker
            .get_compiler()
            .to_command()
            .arg("--print-file-name=libclang_rt.osx.a")
            .output()
            .expect("query macOS Clang runtime");
        assert!(
            runtime.status.success(),
            "could not locate the Clang runtime"
        );
        let path = std::str::from_utf8(&runtime.stdout).unwrap().trim();
        assert!(
            std::path::Path::new(path).is_file(),
            "missing Clang runtime: {path}"
        );
        println!("cargo:rustc-link-arg={path}");
        for framework in [
            "Security",
            "Photos",
            "ImageIO",
            "AVFoundation",
            "Speech",
            "QuartzCore",
            "ApplicationServices",
            "Carbon",
        ] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
        // PhotosUI is optional on older deployment targets.
        println!("cargo:rustc-link-arg=-Wl,-weak_framework,PhotosUI");
    }
    println!("cargo:rerun-if-env-changed=MESH_TALK_GOOGLE_CLIENT_ID");
    println!("cargo:rerun-if-env-changed=MESH_TALK_GOOGLE_CLIENT_SECRET");
    // Tauri warns whenever this legacy variable is present, even on non-Windows
    // builds. Remove it before tauri-build and preserve its Windows override.
    println!("cargo:rerun-if-env-changed=STATIC_VCRUNTIME");
    let legacy_static_vc_runtime =
        std::env::var_os("STATIC_VCRUNTIME").map(|value| value != "false");
    if legacy_static_vc_runtime.is_some() {
        // SAFETY: This build script does not spawn threads before changing its own environment.
        unsafe { std::env::remove_var("STATIC_VCRUNTIME") };
    }

    // Expose the build target triple to the binary (cargo sets TARGET for build scripts
    // only) so the Diagnostics "Environment" section can show it via `option_env!("TARGET")`.
    if let Ok(target) = std::env::var("TARGET") {
        println!("cargo:rustc-env=TARGET={target}");
    }
    println!("cargo:rerun-if-env-changed=MESH_TALK_UPDATER_PUBLIC_KEY");
    println!("cargo:rerun-if-env-changed=MESH_TALK_BUILD_TAG");
    let base_tag = format!("v{}", std::env::var("CARGO_PKG_VERSION").unwrap());
    let build_tag =
        std::env::var("MESH_TALK_BUILD_TAG").unwrap_or_else(|_| format!("{base_tag}-dev"));
    let valid_hotfix = build_tag
        .strip_prefix(&format!("{base_tag}."))
        .is_some_and(|suffix| {
            suffix
                .parse::<u64>()
                .is_ok_and(|n| n > 0 && n <= 9_007_199_254_740_991 && n.to_string() == suffix)
        });
    let valid_nightly = build_tag
        .strip_prefix(&format!("{base_tag}-nightly."))
        .is_some_and(|suffix| {
            let numbers: Vec<_> = suffix.split('.').collect();
            numbers.len() == 2
                && numbers.iter().all(|value| {
                    value
                        .parse::<u64>()
                        .is_ok_and(|number| number > 0 && number.to_string() == *value)
                })
        });
    // Unlabelled local builds are development builds. Only the release workflow
    // supplies a stable or Nightly identity; native package versions stay numeric.
    assert!(
        build_tag == base_tag
            || build_tag == format!("{base_tag}-dev")
            || valid_nightly
            || valid_hotfix,
        "invalid published build identity"
    );
    println!("cargo:rustc-env=MESH_TALK_BUILD_TAG={build_tag}");
    println!(
        "cargo:rustc-env=MESH_TALK_BUILD_VERSION={}",
        &build_tag[1..]
    );
    let windows_msvc = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if windows_msvc {
        // Tauri normally embeds its Common Controls v6 manifest only in binaries.
        // Mock-runtime IPC tests also link native menu APIs (TaskDialogIndirect),
        // so library test executables need the same activation-context dependency.
        // Let the linker embed it for every executable; remove only the RC manifest
        // to avoid duplicate resources while preserving application icons/version.
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!("cargo:rerun-if-changed=windows.manifest");
        let manifest = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
            .join("windows.manifest");
        println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", manifest.display());
        let mut windows_attributes = tauri_build::WindowsAttributes::new_without_app_manifest();
        if let Some(static_vc_runtime) = legacy_static_vc_runtime {
            windows_attributes = windows_attributes.static_vc_runtime(static_vc_runtime);
        }
        let attributes = tauri_build::Attributes::new().windows_attributes(windows_attributes);
        tauri_build::try_build(attributes).expect("failed to build Windows application resources");
    } else {
        tauri_build::build();
    }
}

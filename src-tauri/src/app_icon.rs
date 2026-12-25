#[cfg(any(test, target_os = "macos", target_os = "windows", target_os = "linux"))]
mod png {
    use image::{DynamicImage, ImageFormat, ImageReader, Limits, imageops::FilterType};
    use std::io::Cursor;

    pub(super) const MAX_INPUT: usize = 4 * 1024 * 1024;
    const SIZE: u32 = 512;

    pub(super) fn decode_png(bytes: &[u8]) -> Result<DynamicImage, String> {
        if bytes.len() > MAX_INPUT {
            return Err("App icon exceeds 4 MiB".into());
        }
        let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png);
        let mut limits = Limits::default();
        limits.max_image_width = Some(2048);
        limits.max_image_height = Some(2048);
        limits.max_alloc = Some(32 * 1024 * 1024);
        reader.limits(limits);
        reader.decode().map_err(|e| e.to_string())
    }

    pub(super) fn normalize(bytes: &[u8]) -> Result<Vec<u8>, String> {
        let image = decode_png(bytes)?.resize(SIZE, SIZE, FilterType::Lanczos3);
        let mut canvas = image::RgbaImage::new(SIZE, SIZE);
        image::imageops::overlay(
            &mut canvas,
            &image.to_rgba8(),
            i64::from((SIZE - image.width()) / 2),
            i64::from((SIZE - image.height()) / 2),
        );
        let mut output = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(canvas)
            .write_to(&mut output, ImageFormat::Png)
            .map_err(|e| e.to_string())?;
        Ok(output.into_inner())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn normalizes_png_and_rejects_invalid_or_oversized_data() {
            let valid = normalize(include_bytes!("../icons/32x32.png")).unwrap();
            let image = image::load_from_memory(&valid).unwrap();
            assert_eq!((image.width(), image.height()), (SIZE, SIZE));
            assert!(normalize(b"not a PNG").is_err());
            assert!(normalize(&vec![0; MAX_INPUT + 1]).is_err());
        }
    }
}

#[derive(Default, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct IconTheme {
    #[serde(rename = "imageWait", skip_serializing_if = "Option::is_none")]
    image_wait: Option<ImageWaitArtwork>,
    desktop: Option<String>,
    tray: Option<String>,
    brand: Option<String>,
    #[serde(rename = "brandText", skip_serializing_if = "Option::is_none")]
    brand_text: Option<String>,
    window: Option<String>,
}

#[derive(PartialEq, serde::Deserialize, serde::Serialize)]
struct ImageWaitArtwork {
    path: String,
    color: String,
    duration: u16,
}

#[derive(Default, serde::Serialize)]
pub struct IconPresentation {
    #[serde(rename = "imageWait")]
    image_wait: Option<ImageWaitArtwork>,
    desktop: Option<String>,
    brand: Option<String>,
    #[serde(rename = "brandText")]
    brand_text: Option<String>,
    #[cfg(target_os = "macos")]
    #[serde(rename = "defaultPreset", skip_serializing_if = "Option::is_none")]
    default_preset: Option<crate::app_icon_defaults::Preset>,
    customized: bool,
    warning: bool,
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod desktop {
    use super::{
        IconPresentation, IconTheme,
        png::{MAX_INPUT, decode_png, normalize},
    };
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::{
        fs::{self, File},
        io::{Read, Write},
        path::{Path, PathBuf},
    };
    use tauri::{AppHandle, Manager, image::Image};

    const MAX_STORED_PNG: usize = 2 * 1024 * 1024;
    const MAX_THEME: usize = 4 * MAX_STORED_PNG.div_ceil(3) * 4 + 1024;
    pub(super) static EDIT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

    pub(super) fn path(app: &AppHandle) -> Result<PathBuf, String> {
        Ok(app
            .path()
            .app_data_dir()
            .map_err(|e| e.to_string())?
            .join("custom-app-icon-theme.json"))
    }

    fn read(path: &Path, limit: usize) -> Result<Option<Vec<u8>>, String> {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        let mut bytes = Vec::new();
        file.take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() > limit {
            return Err("Stored app icon theme exceeds its size limit".into());
        }
        Ok(Some(bytes))
    }

    pub(super) fn load(path: &Path) -> Result<IconTheme, String> {
        if let Some(bytes) = read(path, MAX_THEME)? {
            return serde_json::from_slice(&bytes).map_err(|e| e.to_string());
        }
        Ok(IconTheme {
            desktop: read(&path.with_file_name("custom-app-icon.png"), MAX_STORED_PNG)?
                .map(|png| STANDARD.encode(png)),
            ..IconTheme::default()
        })
    }

    #[cfg(target_os = "macos")]
    pub(super) fn saved_dock_png(path: &Path) -> Result<Option<Vec<u8>>, String> {
        // Only deserialize the desktop image before entering the AppKit event loop.
        #[derive(serde::Deserialize)]
        struct DockArtwork<'a> {
            #[serde(borrow)]
            desktop: Option<std::borrow::Cow<'a, str>>,
        }
        match read(path, MAX_THEME)? {
            Some(bytes) => serde_json::from_slice::<DockArtwork>(&bytes)
                .map_err(|e| e.to_string())?
                .desktop
                .as_deref()
                .map(decode)
                .transpose(),
            None => read(&path.with_file_name("custom-app-icon.png"), MAX_STORED_PNG),
        }
    }

    pub(super) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
        let directory = path
            .parent()
            .ok_or("App icon storage directory unavailable")?;
        fs::create_dir_all(directory).map_err(|e| e.to_string())?;
        let mut staged = tempfile::NamedTempFile::new_in(directory).map_err(|e| e.to_string())?;
        staged
            .write_all(bytes)
            .and_then(|()| staged.as_file().sync_all())
            .map_err(|e| e.to_string())?;
        staged.persist(path).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub(super) fn decode(encoded: &str) -> Result<Vec<u8>, String> {
        if encoded.len() > MAX_INPUT.div_ceil(3) * 4 {
            return Err("App icon exceeds 4 MiB".into());
        }
        STANDARD.decode(encoded).map_err(|e| e.to_string())
    }

    fn normalize_field(field: &mut Option<String>) -> Result<(), String> {
        if let Some(encoded) = field {
            let png = normalize(&decode(encoded)?)?;
            *encoded = STANDARD.encode(png);
        }
        Ok(())
    }

    fn customized(theme: &IconTheme) -> bool {
        theme.desktop.is_some()
            || theme.tray.is_some()
            || theme.brand.is_some()
            || theme.brand_text.is_some()
            || theme.window.is_some()
            || theme.image_wait.is_some()
    }

    fn presentation(mut theme: IconTheme, warning: bool) -> IconPresentation {
        // Earlier packs persisted normalized brand pixels but no variant ID.
        // Recognize only exact published artwork, including on an offline launch.
        if let Some(brand) = &theme.brand {
            use sha2::{Digest, Sha256};
            let key = hex::encode(Sha256::digest(brand.as_bytes()));
            let mut known: std::collections::HashMap<String, Vec<super::ImageWaitArtwork>> =
                serde_json::from_str(include_str!("legacy_icon_wait.json"))
                    .expect("bundled legacy icon artwork");
            if let Some(mut previous) = known.remove(&key)
                && let Some(current) = previous.pop()
                && theme
                    .image_wait
                    .as_ref()
                    .is_none_or(|saved| previous.contains(saved))
            {
                theme.image_wait = Some(current);
            }
        }
        IconPresentation {
            #[cfg(target_os = "macos")]
            default_preset: None,
            customized: customized(&theme),
            image_wait: theme.image_wait,
            desktop: theme.desktop,
            brand: theme.brand,
            brand_text: theme.brand_text,
            warning,
        }
    }

    fn raster(encoded: &str, size: u32) -> Result<Image<'static>, String> {
        let png = decode_png(&decode(encoded)?)?
            .resize_exact(size, size, image::imageops::FilterType::Lanczos3)
            .into_rgba8();
        Ok(Image::new_owned(png.into_raw(), size, size))
    }

    fn tray_artwork<'a>(theme: &'a IconTheme, target_os: &str) -> Option<&'a str> {
        let tray = theme.tray.as_deref()?;
        if matches!(target_os, "windows" | "linux") {
            theme
                .window
                .as_deref()
                .or(theme.desktop.as_deref())
                .or(theme.brand.as_deref())
                .or(Some(tray))
        } else {
            Some(tray)
        }
    }

    struct NativeIcons {
        tray: Option<Image<'static>>,
        #[cfg(target_os = "macos")]
        dock: Option<Vec<u8>>,
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        window: Option<Image<'static>>,
    }

    impl NativeIcons {
        fn prepare(theme: &IconTheme) -> Result<Self, String> {
            Ok(Self {
                tray: tray_artwork(theme, std::env::consts::OS)
                    .map(|icon| raster(icon, if cfg!(target_os = "macos") { 36 } else { 32 }))
                    .transpose()?,
                #[cfg(target_os = "macos")]
                dock: theme.desktop.as_deref().map(decode).transpose()?,
                #[cfg(any(target_os = "windows", target_os = "linux"))]
                window: theme
                    .window
                    .as_deref()
                    .map(|icon| raster(icon, 64))
                    .transpose()?,
            })
        }

        async fn apply(self, app: &AppHandle) -> bool {
            #[cfg(target_os = "macos")]
            let dock = self.dock;
            let tray_icon = self.tray;
            #[cfg(target_os = "linux")]
            let window_icon = self.window;
            let handle = app.clone();
            let warning = match tokio::task::spawn_blocking(move || {
                let mut warning = false;
                if let Some(tray) = handle.tray_by_id(crate::tray::TRAY_ID) {
                    let icon = tray_icon.or_else(|| handle.default_window_icon().cloned());
                    if let Err(error) =
                        tray.set_icon_with_as_template(icon, cfg!(target_os = "macos"))
                    {
                        log::warn!("Could not apply the tray icon: {error}");
                        warning = true;
                    }
                }
                #[cfg(target_os = "linux")]
                if let Some(window) = handle.get_webview_window("main")
                    && let Some(icon) =
                        window_icon.or_else(|| handle.default_window_icon().cloned())
                    && let Err(error) = window.set_icon(icon)
                {
                    log::warn!("Could not apply the window icon: {error}");
                    warning = true;
                }
                warning
            })
            .await
            {
                Ok(warning) => warning,
                Err(error) => {
                    log::warn!("Could not apply desktop icons: {error}");
                    true
                }
            };
            #[cfg(target_os = "macos")]
            let warning = match super::apply_dock(app, dock).await {
                Ok(()) => warning,
                Err(error) => {
                    log::warn!("Could not apply the Dock icon: {error}");
                    true
                }
            };
            #[cfg(target_os = "windows")]
            let warning = match super::windows_taskbar::apply(app, self.window).await {
                Ok(()) => warning,
                Err(error) => {
                    log::warn!("Could not apply the Windows window and taskbar icons: {error}");
                    true
                }
            };
            warning
        }
    }

    fn present(theme: IconTheme, warning: bool, _path: &Path) -> Result<IconPresentation, String> {
        let value = presentation(theme, warning);
        #[cfg(target_os = "macos")]
        if crate::app_icon_defaults::Kit::current().is_some() {
            return preset_presentation(value, _path);
        }
        Ok(value)
    }

    #[cfg(target_os = "macos")]
    fn preset_presentation(
        mut value: IconPresentation,
        path: &Path,
    ) -> Result<IconPresentation, String> {
        let selected = crate::app_icon_defaults::selected(path)?;
        value.default_preset = Some(selected);
        if !value.customized {
            use crate::app_icon_defaults::Preset;
            let preview: &[u8] = match selected {
                Preset::Classic => return Ok(value),
                Preset::Glacier => {
                    include_bytes!("../../frontend/src/assets/default-icons/glacier.png")
                }
                Preset::Aurora => {
                    include_bytes!("../../frontend/src/assets/default-icons/aurora.png")
                }
                Preset::Sorbet => {
                    include_bytes!("../../frontend/src/assets/default-icons/sorbet.png")
                }
                Preset::Pearl => {
                    include_bytes!("../../frontend/src/assets/default-icons/pearl.png")
                }
                Preset::Pine => include_bytes!("../../frontend/src/assets/default-icons/pine.png"),
                Preset::Graphite => {
                    include_bytes!("../../frontend/src/assets/default-icons/graphite.png")
                }
            };
            let art = STANDARD.encode(preview);
            value.desktop = Some(art.clone());
            value.brand = Some(art);
        }
        Ok(value)
    }

    #[cfg(target_os = "macos")]
    fn save_default(path: &Path, preset: crate::app_icon_defaults::Preset) -> Result<(), String> {
        atomic_write(
            &path.with_file_name("default-app-icon.json"),
            &serde_json::to_vec(&preset).map_err(|e| e.to_string())?,
        )
    }

    #[cfg(target_os = "macos")]
    fn select_preset(
        path: &Path,
        kit: &crate::app_icon_defaults::Kit,
        preset: crate::app_icon_defaults::Preset,
    ) -> Result<(IconPresentation, Option<Vec<u8>>), String> {
        let theme = load(path)?;
        let dock = if theme.desktop.is_none() {
            Some(kit.artwork(preset)?)
        } else {
            None
        };
        save_default(path, preset)?;
        kit.notify();
        Ok((preset_presentation(presentation(theme, false), path)?, dock))
    }

    #[cfg(target_os = "macos")]
    pub(super) async fn set_default(
        app: AppHandle,
        preset: crate::app_icon_defaults::Preset,
    ) -> Result<IconPresentation, String> {
        let slot = EDIT
            .try_acquire()
            .map_err(|_| "An app icon change is already in progress")?;
        let path = path(&app)?;
        let (mut value, dock, _slot) = tokio::task::spawn_blocking(move || {
            let kit = crate::app_icon_defaults::Kit::current()
                .ok_or("Offline icon kit is unavailable")?;
            let (value, dock) = select_preset(&path, kit, preset)?;
            Ok::<_, String>((value, dock, slot))
        })
        .await
        .map_err(|e| e.to_string())??;
        if let Some(dock) = dock {
            value.warning = super::apply_dock(&app, Some(dock)).await.is_err();
        }
        Ok(value)
    }

    pub(super) async fn get(app: AppHandle) -> Result<IconPresentation, String> {
        let path = path(&app)?;
        tokio::task::spawn_blocking(move || {
            load(&path).and_then(|theme| present(theme, false, &path))
        })
        .await
        .map_err(|e| e.to_string())?
    }

    pub(super) async fn set(
        app: AppHandle,
        mut theme: IconTheme,
        shortcut: bool,
    ) -> Result<IconPresentation, String> {
        let slot = EDIT
            .try_acquire()
            .map_err(|_| "An app icon change is already in progress")?;
        let path = path(&app)?;
        #[cfg(not(target_os = "windows"))]
        let _ = shortcut;
        let (value, native, shortcut_warning, _slot) = tokio::task::spawn_blocking(move || {
            if let Some(art) = &theme.image_wait
                && (!(2..=255).contains(&art.path.len())
                    || !art.path.starts_with('M')
                    || !art
                        .path
                        .bytes()
                        .all(|b| b"MLHQCVZ0123456789 .,-".contains(&b))
                    || art.color.len() != 7
                    || !art.color.starts_with('#')
                    || !art.color.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
                    || !(800..=2400).contains(&art.duration))
            {
                return Err("Invalid image waiting artwork".into());
            }
            if let Some(text) = theme.brand_text.take() {
                let trimmed = text.trim();
                if text
                    .chars()
                    .any(|ch| ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}'))
                    || trimmed.chars().count() > 32
                {
                    return Err("Invalid app icon brand text".into());
                }
                theme.brand_text = (!trimmed.is_empty()).then(|| trimmed.to_owned());
            }
            for field in [
                &mut theme.desktop,
                &mut theme.tray,
                &mut theme.brand,
                &mut theme.window,
            ] {
                normalize_field(field)?;
            }
            #[allow(unused_mut)]
            let mut native = NativeIcons::prepare(&theme)?;
            #[cfg(target_os = "macos")]
            if native.dock.is_none()
                && let Some(kit) = crate::app_icon_defaults::Kit::current()
            {
                let selected = crate::app_icon_defaults::selected(&path)?;
                native.dock = Some(kit.artwork(selected)?);
            }
            let stored = serde_json::to_vec(&theme).map_err(|e| e.to_string())?;
            atomic_write(&path, &stored)?;
            #[cfg(target_os = "macos")]
            if let Some(kit) = crate::app_icon_defaults::Kit::current() {
                kit.notify();
            }
            #[cfg(target_os = "windows")]
            let shortcut_warning = if shortcut {
                match super::windows_shortcut::refresh(&path, &theme, theme.desktop.is_some()) {
                    Ok(()) => false,
                    Err(error) => {
                        log::warn!("Could not apply the desktop shortcut icon: {error}");
                        true
                    }
                }
            } else {
                false
            };
            #[cfg(not(target_os = "windows"))]
            let shortcut_warning = false;
            Ok::<_, String>((
                present(theme, false, &path)?,
                native,
                shortcut_warning,
                slot,
            ))
        })
        .await
        .map_err(|e| e.to_string())??;
        let warning = native.apply(&app).await;
        Ok(IconPresentation {
            warning: warning || shortcut_warning,
            ..value
        })
    }

    fn restored_icons(
        path: &Path,
        #[cfg(target_os = "macos")] kit: Option<&crate::app_icon_defaults::Kit>,
    ) -> Result<Option<NativeIcons>, String> {
        let theme = load(path)?;
        #[cfg(target_os = "macos")]
        if let Some(kit) = kit {
            let selected = crate::app_icon_defaults::selected(path)?;
            if theme.desktop.is_none() {
                let mut icons = NativeIcons::prepare(&theme)?;
                icons.dock = Some(kit.artwork(selected)?);
                return Ok(Some(icons));
            }
        }
        let any_native = theme.desktop.is_some() || theme.tray.is_some() || theme.window.is_some();
        let native = if any_native {
            Some(NativeIcons::prepare(&theme)?)
        } else {
            None
        };
        Ok(native)
    }

    pub(super) async fn restore(app: AppHandle) -> Result<(), String> {
        let Ok(slot) = EDIT.try_acquire() else {
            return Ok(());
        };
        let path = path(&app)?;
        let (native, _slot) = tokio::task::spawn_blocking(move || {
            let native = restored_icons(
                &path,
                #[cfg(target_os = "macos")]
                crate::app_icon_defaults::Kit::current(),
            )?;
            Ok::<_, String>((native, slot))
        })
        .await
        .map_err(|e| e.to_string())??;
        if let Some(native) = native {
            native.apply(&app).await;
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn desktop_trays_prefer_full_color_artwork_and_macos_uses_tray_variant() {
            let mut theme = IconTheme {
                window: Some("window".into()),
                desktop: Some("desktop".into()),
                brand: Some("brand".into()),
                tray: Some("tray".into()),
                ..IconTheme::default()
            };
            assert_eq!(tray_artwork(&theme, "macos"), Some("tray"));
            assert_eq!(tray_artwork(&theme, "windows"), Some("window"));
            assert_eq!(tray_artwork(&theme, "linux"), Some("window"));
            theme.window = None;
            assert_eq!(tray_artwork(&theme, "linux"), Some("desktop"));
            theme.desktop = None;
            assert_eq!(tray_artwork(&theme, "linux"), Some("brand"));
            theme.brand = None;
            assert_eq!(tray_artwork(&theme, "linux"), Some("tray"));
            theme.window = Some("window".into());
            theme.tray = None;
            assert_eq!(tray_artwork(&theme, "linux"), None);
            assert_eq!(tray_artwork(&IconTheme::default(), "linux"), None);
        }

        #[test]
        fn restores_saved_sidebar_brand_text() {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("custom-app-icon-theme.json");
            let theme = IconTheme {
                brand_text: Some("弗利萨 Talk".into()),
                image_wait: Some(super::super::ImageWaitArtwork {
                    path: "M1 2L2 3".into(),
                    color: "#a16bc4".into(),
                    duration: 1500,
                }),
                ..IconTheme::default()
            };
            atomic_write(&path, &serde_json::to_vec(&theme).unwrap()).unwrap();
            let restored = presentation(load(&path).unwrap(), false);
            assert!(restored.customized);
            assert_eq!(restored.image_wait.unwrap().duration, 1500);
            assert_eq!(restored.brand_text.as_deref(), Some("弗利萨 Talk"));
        }

        #[cfg(target_os = "macos")]
        #[test]
        fn selects_bundled_artwork_preserves_custom_dock_and_recovers_from_missing_asset() {
            use crate::app_icon_defaults::{Kit, Preset, selected};
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let path = root.join("custom-app-icon-theme.json");
            let identifier = format!("com.mesh-talk.test.{}", std::process::id());
            assert!(Kit::from_bundle(root, identifier.clone()).is_none());
            let resources =
                root.join("Contents/PlugIns/MeshTalkTile.docktileplugin/Contents/Resources");
            fs::create_dir_all(&resources).unwrap();
            let kit = Kit::from_bundle(root, identifier).unwrap();
            for (preset, name, preview) in [
                (Preset::Classic, "classic", None),
                (
                    Preset::Aurora,
                    "aurora",
                    Some(
                        include_bytes!("../../frontend/src/assets/default-icons/aurora.png")
                            .as_slice(),
                    ),
                ),
                (
                    Preset::Glacier,
                    "glacier",
                    Some(
                        include_bytes!("../../frontend/src/assets/default-icons/glacier.png")
                            .as_slice(),
                    ),
                ),
                (
                    Preset::Sorbet,
                    "sorbet",
                    Some(
                        include_bytes!("../../frontend/src/assets/default-icons/sorbet.png")
                            .as_slice(),
                    ),
                ),
                (
                    Preset::Pearl,
                    "pearl",
                    Some(
                        include_bytes!("../../frontend/src/assets/default-icons/pearl.png")
                            .as_slice(),
                    ),
                ),
                (
                    Preset::Pine,
                    "pine",
                    Some(
                        include_bytes!("../../frontend/src/assets/default-icons/pine.png")
                            .as_slice(),
                    ),
                ),
                (
                    Preset::Graphite,
                    "graphite",
                    Some(
                        include_bytes!("../../frontend/src/assets/default-icons/graphite.png")
                            .as_slice(),
                    ),
                ),
            ] {
                let artwork = preview.unwrap_or(include_bytes!(
                    "../../frontend/src/assets/default-icons/classic.png"
                ));
                fs::write(resources.join(format!("{name}.png")), artwork).unwrap();
                let (value, dock) = select_preset(&path, &kit, preset).unwrap();
                assert_eq!(selected(&path).unwrap(), preset);
                assert_eq!(value.default_preset, Some(preset));
                assert_eq!(dock.as_deref(), Some(artwork));
                assert_eq!(value.brand, preview.map(|bytes| STANDARD.encode(bytes)));
                assert_eq!(value.desktop, value.brand);
                assert!(!value.customized);
            }
            let restored = restored_icons(&path, Some(&kit)).unwrap().unwrap();
            assert_eq!(
                restored.dock.as_deref(),
                Some(
                    include_bytes!("../../frontend/src/assets/default-icons/graphite.png")
                        .as_slice()
                )
            );
            assert!(restored_icons(&path, None).unwrap().is_none());
            fs::remove_file(resources.join("graphite.png")).unwrap();
            assert!(restored_icons(&path, Some(&kit)).is_err());
            fs::remove_file(resources.join("aurora.png")).unwrap();
            assert!(select_preset(&path, &kit, Preset::Aurora).is_err());
            assert_eq!(selected(&path).unwrap(), Preset::Graphite);
            fs::write(&path, br#"{"desktop":"Y3VzdG9t"}"#).unwrap();
            let (value, dock) = select_preset(&path, &kit, Preset::Aurora).unwrap();
            assert!(dock.is_none());
            assert!(value.customized);
            assert_eq!(value.desktop.as_deref(), Some("Y3VzdG9t"));
            assert_eq!(selected(&path).unwrap(), Preset::Aurora);
        }

        #[test]
        #[cfg(target_os = "macos")]
        fn changing_default_preserves_the_imported_theme_and_recovers_after_read_failure() {
            use crate::app_icon_defaults::{Preset, selected};
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("custom-app-icon-theme.json");
            let bytes = br#"{"brandText":"My theme"}"#;
            fs::write(&path, bytes).unwrap();
            assert_eq!(selected(&path).unwrap(), Preset::Classic);
            fs::write(path.with_file_name("default-app-icon.json"), b"broken").unwrap();
            assert!(selected(&path).is_err());
            save_default(&path, Preset::Aurora).unwrap();
            assert_eq!(selected(&path).unwrap(), Preset::Aurora);
            assert_eq!(fs::read(path).unwrap(), bytes);
        }

        #[cfg(target_os = "macos")]
        #[test]
        fn early_dock_read_respects_saved_theme_and_legacy_precedence() {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("custom-app-icon-theme.json");
            atomic_write(&path.with_file_name("custom-app-icon.png"), b"old").unwrap();
            assert_eq!(
                saved_dock_png(&path).unwrap().as_deref(),
                Some(b"old".as_slice())
            );
            atomic_write(&path, br#"{"desktop":"bmV3","brand":"ignored"}"#).unwrap();
            assert_eq!(
                saved_dock_png(&path).unwrap().as_deref(),
                Some(b"new".as_slice())
            );
            atomic_write(&path, b"{}").unwrap();
            assert!(saved_dock_png(&path).unwrap().is_none());
            atomic_write(&path, br#"{"desktop":"!!!"}"#).unwrap();
            assert!(saved_dock_png(&path).is_err());
        }

        #[test]
        fn reads_legacy_icon_until_a_theme_including_explicit_defaults_is_saved() {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("custom-app-icon-theme.json");
            atomic_write(&path.with_file_name("custom-app-icon.png"), b"legacy").unwrap();
            assert!(load(&path).unwrap().desktop.is_some());
            atomic_write(&path, &serde_json::to_vec(&IconTheme::default()).unwrap()).unwrap();
            assert!(!presentation(load(&path).unwrap(), false).customized);
        }
    }
}

#[cfg(target_os = "macos")]
fn set_dock_on_main(png: Option<&[u8]>) -> Result<(), &'static str> {
    use objc2::{AllocAnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    let main = MainThreadMarker::new().ok_or("Dock icon requires the main thread")?;
    let image = png
        .map(|bytes| {
            NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(bytes))
                .ok_or("Cannot load the Dock icon")
        })
        .transpose()?;
    unsafe { NSApplication::sharedApplication(main).setApplicationIconImage(image.as_deref()) };
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) fn restore_custom_dock_before_run(handle: &tauri::AppHandle) {
    if let Ok(Some(png)) = desktop::path(handle).and_then(|path| desktop::saved_dock_png(&path)) {
        // A normal Ready-time restore remains available if the early attempt fails
        // or a development runtime reapplies its own icon while becoming ready.
        let _ = set_dock_on_main(Some(&png));
    }
}

#[cfg(target_os = "macos")]
async fn apply_dock(handle: &tauri::AppHandle, png: Option<Vec<u8>>) -> Result<(), String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    handle
        .run_on_main_thread(move || {
            let _ = tx.send(set_dock_on_main(png.as_deref()));
        })
        .map_err(|e| e.to_string())?;
    rx.await.map_err(|e| e.to_string())?.map_err(str::to_owned)
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub fn restore_app_icon_theme(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        if let Err(error) = desktop::restore(app).await {
            log::warn!("Could not restore the app icon theme: {error}");
        }
    });
}

#[tauri::command]
pub async fn get_app_icon_theme(app: tauri::AppHandle) -> Result<IconPresentation, String> {
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    return desktop::get(app).await;
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = app;
        Ok(IconPresentation::default())
    }
}

#[tauri::command]
pub async fn set_app_icon_theme(
    app: tauri::AppHandle,
    theme: IconTheme,
    shortcut: bool,
) -> Result<IconPresentation, String> {
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    return tauri::async_runtime::spawn(desktop::set(app, theme, shortcut))
        .await
        .map_err(|e| e.to_string())?;
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = (app, theme, shortcut);
        Err("Custom app icons are unavailable on this platform".into())
    }
}

#[tauri::command]
pub async fn create_app_icon_shortcut(app: tauri::AppHandle) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    return tokio::task::spawn_blocking(move || windows_shortcut::create(app))
        .await
        .map_err(|e| e.to_string())?;
    #[cfg(not(target_os = "windows"))]
    {
        let _ = app;
        Err("Custom desktop shortcuts are available on Windows".into())
    }
}

#[cfg(target_os = "windows")]
mod windows_taskbar {
    use std::cell::RefCell;
    use tauri::{AppHandle, Manager, image::Image};
    use windows::Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        UI::WindowsAndMessaging::{
            CreateIconFromResourceEx, DestroyIcon, HICON, ICON_BIG, LR_DEFAULTCOLOR, SendMessageW,
            WM_SETICON,
        },
    };

    struct OwnedIcon(HICON);

    impl Drop for OwnedIcon {
        fn drop(&mut self) {
            // The window no longer uses this handle once a replacement is installed.
            let _ = unsafe { DestroyIcon(self.0) };
        }
    }

    thread_local! {
        // Only the main window uses this slot. Keep its icon alive on the UI thread.
        static MAIN_WINDOW_ICON: RefCell<Option<OwnedIcon>> = const { RefCell::new(None) };
    }

    fn make_icon(image: &Image<'_>) -> Result<OwnedIcon, String> {
        let width = image.width();
        let height = image.height();
        let row_bytes = width as usize * 4;
        let mask_words_per_row = (width as usize).div_ceil(32);
        // RT_ICON uses a DWORD-aligned BITMAPINFOHEADER, bottom-up BGRA pixels
        // and a 1-bit AND mask. The alpha channel carries transparency.
        let mut resource = vec![40, width, height * 2, 1 | (32 << 16), 0, 0, 0, 0, 0, 0];
        for row in image.rgba().chunks_exact(row_bytes).rev() {
            resource.extend(
                row.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|&[r, g, b, a]| u32::from_le_bytes([b, g, r, a])),
            );
        }
        resource.resize(resource.len() + mask_words_per_row * height as usize, 0);
        // The u32 backing allocation keeps the byte slice DWORD-aligned.
        let bytes = unsafe {
            std::slice::from_raw_parts(resource.as_ptr().cast::<u8>(), resource.len() * 4)
        };
        unsafe {
            CreateIconFromResourceEx(bytes, true, 0x0003_0000, 0, 0, LR_DEFAULTCOLOR)
                .map(OwnedIcon)
                .map_err(|e| e.to_string())
        }
    }

    pub(super) async fn apply(app: &AppHandle, icon: Option<Image<'static>>) -> Result<(), String> {
        let Some(window) = app.get_webview_window("main") else {
            return Ok(());
        };
        let Some(icon) = icon.or_else(|| app.default_window_icon().cloned().map(Image::to_owned))
        else {
            return Ok(());
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        let main_window = window.clone();
        window
            .run_on_main_thread(move || {
                let result = (|| {
                    let hwnd = main_window.hwnd().map_err(|e| e.to_string())?;
                    let taskbar = make_icon(&icon)?;
                    main_window.set_icon(icon).map_err(|e| e.to_string())?;
                    // Tauri's set_icon updates ICON_SMALL. Use the same artwork
                    // for ICON_BIG, which represents the running taskbar window.
                    unsafe {
                        SendMessageW(
                            HWND(hwnd.0),
                            WM_SETICON,
                            Some(WPARAM(ICON_BIG as usize)),
                            Some(LPARAM(taskbar.0.0 as isize)),
                        );
                    }
                    MAIN_WINDOW_ICON.with(|current| {
                        current.replace(Some(taskbar));
                    });
                    Ok::<(), String>(())
                })();
                let _ = tx.send(result);
            })
            .map_err(|e| e.to_string())?;
        rx.await.map_err(|e| e.to_string())?
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn creates_taskbar_icon_from_rgba() {
            let mut rgba = vec![0; 64 * 64 * 4];
            rgba[0..4].copy_from_slice(&[255, 90, 20, 255]);
            assert!(make_icon(&Image::new_owned(rgba, 64, 64)).is_ok());
        }
    }
}

#[cfg(target_os = "windows")]
mod windows_shortcut {
    use std::{
        io::Cursor,
        os::windows::ffi::{OsStrExt, OsStringExt},
        path::{Path, PathBuf},
    };
    use windows::{
        Win32::{
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READ,
            },
            UI::Shell::{
                FOLDERID_Desktop, IShellLinkW, KNOWN_FOLDER_FLAG, SHCNE_UPDATEITEM, SHCNF_PATHW,
                SHChangeNotify, SHGetKnownFolderPath, ShellLink,
            },
        },
        core::{Interface, PCWSTR},
    };

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain([0]).collect()
    }

    pub(super) fn create(app: tauri::AppHandle) -> Result<(), String> {
        let path = super::desktop::path(&app)?;
        let _slot = super::desktop::EDIT
            .try_acquire()
            .map_err(|_| "An app icon change is already in progress")?;
        let theme = super::desktop::load(&path)?;
        refresh(&path, &theme, true)
    }

    pub(super) fn refresh(
        path: &Path,
        theme: &super::IconTheme,
        create: bool,
    ) -> Result<(), String> {
        let png = theme
            .desktop
            .as_deref()
            .map(super::desktop::decode)
            .transpose()?
            .unwrap_or_else(|| include_bytes!("../icons/128x128@2x.png").to_vec());
        let icon = super::png::decode_png(&png)?.resize_exact(
            256,
            256,
            image::imageops::FilterType::Lanczos3,
        );
        let mut png = Cursor::new(Vec::new());
        icon.write_to(&mut png, image::ImageFormat::Png)
            .map_err(|e| e.to_string())?;
        let png = png.into_inner();

        // ICO supports an embedded 256x256 PNG with one directory entry.
        let mut ico = vec![0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0, 32, 0];
        ico.extend_from_slice(&(png.len() as u32).to_le_bytes());
        ico.extend_from_slice(&22_u32.to_le_bytes());
        ico.extend_from_slice(&png);
        let icon_path = path.with_file_name("mesh-talk-desktop-shortcut.ico");
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;

        let desktop = unsafe {
            let raw = SHGetKnownFolderPath(&FOLDERID_Desktop, KNOWN_FOLDER_FLAG(0), None)
                .map_err(|e| e.to_string())?;
            let desktop = PathBuf::from(std::ffi::OsString::from_wide(raw.as_wide()));
            CoTaskMemFree(Some(raw.0.cast()));
            desktop
        };
        if !create {
            match std::fs::symlink_metadata(desktop.join("Mesh Talk (Custom Icon).lnk")) {
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(error) => return Err(error.to_string()),
            }
        }
        save_shortcut(&desktop, &exe, &icon_path, &ico)
    }

    fn save_shortcut(
        desktop: &Path,
        exe: &Path,
        icon_path: &Path,
        ico: &[u8],
    ) -> Result<(), String> {
        // COM initialization and shell objects are confined to the blocking thread.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .map_err(|e| e.to_string())?;
        struct Apartment;
        impl Drop for Apartment {
            fn drop(&mut self) {
                // Balances the successful CoInitializeEx on this thread.
                unsafe { CoUninitialize() };
            }
        }
        let _apartment = Apartment;
        let target = desktop.join("Mesh Talk (Custom Icon).lnk");
        let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| e.to_string())?;
        let file: IPersistFile = link.cast().map_err(|e| e.to_string())?;
        match std::fs::symlink_metadata(&target) {
            Ok(info) => {
                if !info.is_file() || info.file_type().is_symlink() {
                    return Err("The desktop shortcut name is already in use".into());
                }
                let mut existing_icon = [0_u16; 32768];
                let mut index = 0;
                unsafe {
                    file.Load(PCWSTR(wide(&target).as_ptr()), STGM_READ)
                        .map_err(|e| e.to_string())?;
                    link.GetIconLocation(&mut existing_icon, &mut index)
                        .map_err(|e| e.to_string())?;
                }
                let end = existing_icon
                    .iter()
                    .position(|unit| *unit == 0)
                    .unwrap_or(existing_icon.len());
                if index != 0
                    || existing_icon[..end]
                        .iter()
                        .copied()
                        .ne(icon_path.as_os_str().encode_wide())
                {
                    return Err("The desktop shortcut name is already in use".into());
                }
                super::desktop::atomic_write(icon_path, ico)?;
                let target_wide = wide(&target);
                // Request a refresh of the desktop item that uses this icon.
                unsafe {
                    SHChangeNotify(
                        SHCNE_UPDATEITEM,
                        SHCNF_PATHW,
                        Some(target_wide.as_ptr().cast()),
                        None,
                    )
                };
                return Ok(());
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
        let staged = tempfile::Builder::new()
            .suffix(".lnk")
            .tempfile_in(desktop)
            .map_err(|e| e.to_string())?
            .into_temp_path();
        unsafe {
            link.SetPath(PCWSTR(wide(exe).as_ptr()))
                .map_err(|e| e.to_string())?;
            link.SetIconLocation(PCWSTR(wide(icon_path).as_ptr()), 0)
                .map_err(|e| e.to_string())?;
            file.Save(PCWSTR(wide(&staged).as_ptr()), true)
                .map_err(|e| e.to_string())?;
        }
        super::desktop::atomic_write(icon_path, ico)?;
        staged
            .persist_noclobber(&target)
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn creates_and_refreshes_the_owned_link_without_overwriting_other_files() {
            let dir = tempfile::tempdir().unwrap();
            let exe = std::env::current_exe().unwrap();
            let icon = dir.path().join("icon.ico");
            let link = dir.path().join("Mesh Talk (Custom Icon).lnk");
            std::fs::write(&link, b"unrelated").unwrap();
            assert!(save_shortcut(dir.path(), &exe, &icon, b"first").is_err());
            assert_eq!(std::fs::read(&link).unwrap(), b"unrelated");
            std::fs::remove_file(&link).unwrap();
            save_shortcut(dir.path(), &exe, &icon, b"first").unwrap();
            assert_eq!(std::fs::read(&icon).unwrap(), b"first");
            let created_link = std::fs::read(&link).unwrap();
            save_shortcut(dir.path(), &exe, &icon, b"second").unwrap();
            assert_eq!(std::fs::read(&icon).unwrap(), b"second");
            assert_eq!(std::fs::read(&link).unwrap(), created_link);
        }
    }
}

#[cfg(target_os = "macos")]
#[tauri::command]
pub(crate) async fn set_default_app_icon(
    app: tauri::AppHandle,
    preset: crate::app_icon_defaults::Preset,
) -> Result<IconPresentation, String> {
    tauri::async_runtime::spawn(desktop::set_default(app, preset))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(any(test, target_os = "macos", target_os = "windows"))]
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

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod desktop {
    use super::png::{MAX_INPUT, normalize};
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::{
        fs::{self, File},
        io::{Read, Write},
        path::{Path, PathBuf},
    };
    use tauri::{AppHandle, Manager};

    const MAX_STORED: usize = 2 * 1024 * 1024;
    pub(super) static EDIT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

    pub(super) fn path(app: &AppHandle) -> Result<PathBuf, String> {
        Ok(app
            .path()
            .app_data_dir()
            .map_err(|e| e.to_string())?
            .join("custom-app-icon.png"))
    }

    pub(super) fn read(path: &Path) -> Result<Option<Vec<u8>>, String> {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        let mut bytes = Vec::new();
        file.take(MAX_STORED as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() > MAX_STORED {
            return Err("Stored app icon exceeds its size limit".into());
        }
        Ok(Some(bytes))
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

    pub(super) fn render(bytes: Option<Vec<u8>>) -> Option<String> {
        bytes.map(|png| STANDARD.encode(png))
    }

    pub(super) async fn read_icon(app: AppHandle) -> Result<Option<String>, String> {
        let path = path(&app)?;
        tokio::task::spawn_blocking(move || read(&path).map(render))
            .await
            .map_err(|e| e.to_string())?
    }

    pub(super) async fn set(app: AppHandle, png: Option<String>) -> Result<Option<String>, String> {
        let slot = EDIT
            .try_acquire()
            .map_err(|_| "An app icon change is already in progress")?;
        let path = path(&app)?;
        let (bytes, slot) = tokio::task::spawn_blocking(move || {
            let png = png
                .map(|encoded| {
                    if encoded.len() > MAX_INPUT.div_ceil(3) * 4 {
                        return Err("App icon exceeds 4 MiB".to_owned());
                    }
                    let bytes = STANDARD.decode(encoded).map_err(|e| e.to_string())?;
                    normalize(&bytes)
                })
                .transpose()?;
            match &png {
                Some(bytes) => atomic_write(&path, bytes)?,
                None => match fs::remove_file(&path) {
                    Ok(()) => (),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
                    Err(error) => return Err(error.to_string()),
                },
            }
            Ok::<_, String>((png, slot))
        })
        .await
        .map_err(|e| e.to_string())??;
        #[cfg(target_os = "macos")]
        super::macos::apply(&app, bytes.clone(), slot).await?;
        #[cfg(target_os = "windows")]
        drop(slot);
        Ok(render(bytes))
    }

    #[cfg(target_os = "macos")]
    pub(super) async fn restore(app: AppHandle) -> Result<(), String> {
        let Ok(slot) = EDIT.try_acquire() else {
            return Ok(());
        };
        let path = path(&app)?;
        let (bytes, slot) =
            tokio::task::spawn_blocking(move || read(&path).map(|bytes| (bytes, slot)))
                .await
                .map_err(|e| e.to_string())??;
        if bytes.is_some() {
            super::macos::apply(&app, bytes, slot).await?;
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use objc2::{AllocAnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;
    use tauri::AppHandle;

    pub(super) async fn apply(
        handle: &AppHandle,
        png: Option<Vec<u8>>,
        slot: tokio::sync::SemaphorePermit<'static>,
    ) -> Result<(), String> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        handle
            .run_on_main_thread(move || {
                let _slot = slot;
                let result = (|| {
                    let main =
                        MainThreadMarker::new().ok_or("Dock icon requires the main thread")?;
                    let app = NSApplication::sharedApplication(main);
                    let icon = png
                        .map(|png| {
                            NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(&png))
                                .ok_or("Cannot load the Dock icon")
                        })
                        .transpose()?;
                    // AppKit copies the image as needed. This runs in the app's main thread.
                    unsafe { app.setApplicationIconImage(icon.as_deref()) };
                    Ok(())
                })();
                let _ = tx.send(result);
            })
            .map_err(|e| e.to_string())?;
        rx.await.map_err(|e| e.to_string())?.map_err(str::to_owned)
    }
}

#[cfg(target_os = "macos")]
pub fn restore_dock_icon(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        if let Err(error) = desktop::restore(app).await {
            log::warn!("Could not restore the custom Dock icon: {error}");
        }
    });
}

#[tauri::command]
pub async fn get_custom_app_icon(app: tauri::AppHandle) -> Result<Option<String>, String> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    return desktop::read_icon(app).await;
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = app;
        Ok(None)
    }
}

#[tauri::command]
pub async fn set_custom_app_icon(
    app: tauri::AppHandle,
    png: Option<String>,
) -> Result<Option<String>, String> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    return desktop::set(app, png).await;
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (app, png);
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
        let png_path = super::desktop::path(&app)?;
        let _slot = super::desktop::EDIT
            .try_acquire()
            .map_err(|_| "An app icon change is already in progress")?;
        let png = super::desktop::read(&png_path)?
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
        let icon_path = png_path.with_file_name("mesh-talk-desktop-shortcut.ico");
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;

        let desktop = unsafe {
            let raw = SHGetKnownFolderPath(&FOLDERID_Desktop, KNOWN_FOLDER_FLAG(0), None)
                .map_err(|e| e.to_string())?;
            let desktop = PathBuf::from(std::ffi::OsString::from_wide(raw.as_wide()));
            CoTaskMemFree(Some(raw.0.cast()));
            desktop
        };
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

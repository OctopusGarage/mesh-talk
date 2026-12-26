//! The signed plug-in redraws its own Dock tile when the desktop preference changes.
use objc2_foundation::{NSBundle, NSDistributedNotificationCenter, NSString};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Preset {
    Classic,
    Glacier,
    Aurora,
    Graphite,
    Sorbet,
    Pearl,
    Pine,
}

impl Preset {
    fn name(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::Glacier => "glacier",
            Self::Aurora => "aurora",
            Self::Graphite => "graphite",
            Self::Sorbet => "sorbet",
            Self::Pearl => "pearl",
            Self::Pine => "pine",
        }
    }
}

pub(crate) struct Kit {
    artwork: PathBuf,
    identifier: String,
}

impl Kit {
    pub(crate) fn current() -> Option<&'static Self> {
        static KIT: std::sync::OnceLock<Option<Kit>> = std::sync::OnceLock::new();
        KIT.get_or_init(|| {
            let bundle = NSBundle::mainBundle();
            let root = PathBuf::from(bundle.bundlePath().to_string());
            Self::from_bundle(&root, bundle.bundleIdentifier()?.to_string())
        })
        .as_ref()
    }

    pub(super) fn from_bundle(root: &Path, identifier: String) -> Option<Self> {
        let artwork = root.join("Contents/PlugIns/MeshTalkTile.docktileplugin/Contents/Resources");
        artwork.is_dir().then_some(Self {
            artwork,
            identifier,
        })
    }

    pub(crate) fn artwork(&self, preset: Preset) -> Result<Vec<u8>, String> {
        fs::read(self.artwork.join(format!("{}.png", preset.name()))).map_err(|e| e.to_string())
    }

    pub(crate) fn notify(&self) {
        let name = NSString::from_str(&format!("{}.default-icon-changed", self.identifier));
        // SAFETY: no user-info dictionary or arbitrary payload is supplied.
        unsafe {
            NSDistributedNotificationCenter::defaultCenter()
                .postNotificationName_object_userInfo_deliverImmediately(&name, None, None, true);
        }
    }
}

pub(crate) fn selected(path: &Path) -> Result<Preset, String> {
    match fs::read(path.with_file_name("default-app-icon.json")) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Preset::Classic),
        Err(e) => Err(e.to_string()),
    }
}

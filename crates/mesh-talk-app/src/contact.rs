//! Portable contact labels. A label changes only local presentation and can
//! be carried by the Contacts category to other authorized devices.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactPreference {
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub custom_alias: Option<String>,
    /// The desktop uses this for channels. It is independent of privacy policy.
    #[serde(default)]
    pub hidden: bool,
}

impl ContactPreference {
    pub fn valid_alias(value: &str) -> bool {
        value.len() <= 1024 && value.chars().count() <= 256
    }

    pub fn normalize_alias(value: Option<String>) -> Option<String> {
        value.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
    }

    pub fn is_empty(&self) -> bool {
        !self.pinned && !self.hidden && self.custom_alias.is_none()
    }

    /// Read the same object as the desktop linked contact importer. A missing
    /// value is an explicit clear, while malformed data has no projection.
    pub fn from_linked(value: Option<&str>) -> Option<Self> {
        let Some(value) = value else {
            return Some(Self::default());
        };
        let object: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(value).ok()?;
        let mut record: Self = serde_json::from_value(object.into()).ok()?;
        if record
            .custom_alias
            .as_deref()
            .is_some_and(|alias| !Self::valid_alias(alias))
        {
            return None;
        }
        record.custom_alias = Self::normalize_alias(record.custom_alias);
        Some(record)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn linked_contact_shape_matches_desktop_and_rejects_malformed_values() {
        let value = r#"{"pinned":true,"custom_alias":"  Alice  ","hidden":true}"#;
        let contact = ContactPreference::from_linked(Some(value)).unwrap();
        assert!(contact.hidden && contact.pinned);
        assert_eq!(contact.custom_alias.as_deref(), Some("Alice"));
        assert_eq!(
            serde_json::to_string(&contact).unwrap(),
            value.replace("  Alice  ", "Alice")
        );
        for empty in [None, Some("{}"), Some(r#"{"custom_alias":"  "}"#)] {
            assert!(ContactPreference::from_linked(empty).unwrap().is_empty());
        }
        for bad in [
            "null",
            r#"{"pinned":1}"#,
            r#"{"custom_alias":true}"#,
            "[true,null,false]",
        ] {
            assert!(ContactPreference::from_linked(Some(bad)).is_none());
        }
        assert!(ContactPreference::valid_alias(&"🌲".repeat(256)));
        assert!(!ContactPreference::valid_alias(&"🌲".repeat(257)));
    }
}

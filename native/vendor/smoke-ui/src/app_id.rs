use std::path::{Path, PathBuf};

/// A lower-case reverse DNS name, safe to join as one configuration directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppId(String);

impl AppId {
    pub fn parse(value: &str) -> Result<Self, String> {
        if value.len() > 253 || !value.contains('.') {
            return Err("Expected a reverse DNS application id".into());
        }
        for label in value.split('.') {
            let bytes = label.as_bytes();
            if !(1..=63).contains(&bytes.len())
                || !bytes[0].is_ascii_lowercase()
                || bytes[bytes.len() - 1] == b'-'
                || !bytes
                    .iter()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
                || matches!(label, "con" | "aux" | "prn" | "nul")
                || matches!(
                    bytes,
                    [b'c', b'o', b'm', b'1'..=b'9'] | [b'l', b'p', b't', b'1'..=b'9']
                )
            {
                return Err("Invalid or reserved application id component".into());
            }
        }
        Ok(Self(value.into()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn config_dir(&self, root: &Path) -> PathBuf {
        root.join(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_isolate_configuration_and_reject_paths_and_windows_devices() {
        for invalid in [
            "com1.test",
            "org.aux",
            "x..y",
            "foo.",
            "../escape",
            "a.b/c",
            "a.b-",
            "a.B",
            "a.b\\c",
            "a.1",
        ] {
            assert!(AppId::parse(invalid).is_err(), "{invalid}");
        }
        let root = Path::new("settings");
        let first = AppId::parse("org.example.editor").unwrap().config_dir(root);
        let second = AppId::parse("org.example.reader").unwrap().config_dir(root);
        assert_ne!(first, second);
        assert_eq!(first.parent(), Some(root));
    }
}

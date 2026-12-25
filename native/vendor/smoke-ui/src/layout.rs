//! Pure display preferences. Mandatory fields belong to the app outside these lists.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Density {
    #[default]
    Regular,
    Compact,
}

impl Density {
    pub fn spacing(self) -> f32 {
        match self {
            Self::Regular => 12.,
            Self::Compact => 6.,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    pub version: u32,
    pub density: Density,
    pub card: Vec<Vec<String>>,
    pub inspector: Vec<Vec<String>>,
}

impl Layout {
    pub const MAX_BYTES: usize = 16 * 1024;

    /// Each group is a row. Omit fields to hide them. IDs must be unique per surface.
    pub fn parse(json: &str, card: &[&str], inspector: &[&str]) -> Result<Self, String> {
        if json.len() > Self::MAX_BYTES {
            return Err("Layout exceeds 16 KiB".into());
        }
        let layout: Self = serde_json::from_str(json).map_err(|e| e.to_string())?;
        if layout.version != 1 {
            return Err(format!("Unsupported layout version: {}", layout.version));
        }
        for (name, groups, allowed) in [
            ("card", &layout.card, card),
            ("inspector", &layout.inspector, inspector),
        ] {
            if groups.len() > allowed.len() + 1 {
                return Err(format!("Too many {name} groups"));
            }
            let mut seen = std::collections::HashSet::new();
            for field in groups.iter().flatten() {
                if !allowed.contains(&field.as_str()) {
                    return Err(format!("Unknown {name} field: {field:?}"));
                }
                if !seen.insert(field) {
                    return Err(format!("Duplicate {name} field: {field:?}"));
                }
            }
        }
        Ok(layout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const VALID: &str =
        r#"{"version":1,"density":"compact","card":[[],["owner","date"]],"inspector":[["date"]]}"#;

    #[test]
    fn layouts_are_scoped_and_preserve_groups() {
        let parse = |value: &str| Layout::parse(value, &["date", "owner"], &["date"]);
        let layout = parse(VALID).unwrap();
        assert_eq!(layout.card[1], ["owner", "date"]);
        assert_eq!(layout.density, Density::Compact);
        for invalid in [
            VALID.replace("owner", "date"),
            VALID.replace("date", "owner"),
            VALID.replace('1', "2"),
            VALID.replace("compact", "script"),
            VALID.replace("owner", "unregistered"),
            VALID.replace("\"version\"", "\"run\":1,\"version\""),
            VALID[..VALID.len() - 3].to_string(),
        ] {
            assert!(parse(&invalid).is_err(), "{invalid}");
        }
    }
}

//! Parsing of Teams participant tile names (design D2, D9).
//!
//! UI Automation exposes each tile as a `MenuItem` whose name is a
//! comma-separated description, e.g.
//! `"Ivan Auchynnikau, Has control of production tools, muted, Context menu is available"`
//! or, for the local user, `"Myself video, Vasiliy Kotov, ..., Unmuted, Has context menu"`.

/// What one tile name says about its participant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TileInfo {
    /// Normalised display name (decorations removed).
    pub name: String,
    pub unmuted: bool,
    /// The local user's own tile.
    pub is_self: bool,
}

/// True when a UIA `MenuItem` name looks like a call participant tile.
pub fn is_tile_name(raw: &str) -> bool {
    raw.contains("ontext menu")
}

/// Badges Teams renders as their own text inside a tile.
const BADGES: [&str; 4] = ["External", "External unfamiliar", "(Guest)", "Guest"];

/// Parse a tile from its UIA name and the names of the `Text` elements
/// inside it. The display name comes from the longest such text that occurs in
/// the tile's name and is not a badge, because the tile's name is a
/// comma-separated description in which "Piskun, Gregory" would be cut at the
/// first comma. Falls back to that cut when no text qualifies.
pub fn parse_tile(raw: &str, texts: &[String]) -> Option<TileInfo> {
    let mut info = parse_tile_name(raw)?;
    let best = texts
        .iter()
        .map(|t| t.trim())
        .filter(|t| !t.is_empty() && !BADGES.contains(t) && raw.contains(*t))
        .max_by_key(|t| t.len());
    if let Some(text) = best {
        let name = normalize_name(text);
        if !name.is_empty() {
            info.name = name;
        }
    }
    Some(info)
}

/// Parse a tile's UIA name alone. None when no display name can be read.
pub fn parse_tile_name(raw: &str) -> Option<TileInfo> {
    let parts: Vec<&str> = raw.split(',').map(str::trim).collect();
    let (is_self, name) = match parts.as_slice() {
        ["Myself video", name, ..] => (true, *name),
        [name, ..] => (false, *name),
        [] => return None,
    };
    let name = normalize_name(name);
    if name.is_empty() {
        return None;
    }
    let muted = parts.iter().skip(1).any(|p| p.eq_ignore_ascii_case("muted"));
    Some(TileInfo { name, unmuted: !muted, is_self })
}

/// Remove Teams decorations that are not part of a person's name, collapse
/// whitespace, and turn a corporate "Lastname, Firstname" into "Firstname
/// Lastname", so the result reads like other names and matches the registry.
pub fn normalize_name(raw: &str) -> String {
    let mut name = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    for suffix in [" External unfamiliar", " External", " (Guest)", "(Guest)"] {
        if let Some(stripped) = name.strip_suffix(suffix) {
            name = stripped.trim_end().to_string();
        }
    }
    // shortcut: any single comma is read as "Lastname, Firstname"; a name with a
    // comma for another reason gets reordered too (rare, accepted in design D9).
    if let [last, first] = name.split(',').map(str::trim).collect::<Vec<_>>()[..] {
        if !last.is_empty() && !first.is_empty() {
            name = format!("{first} {last}");
        }
    }
    name
}

/// The "Lastname, Firstname" spelling of a normalised "Firstname Lastname"
/// (last word moved to the front), for finding a registry speaker stored the
/// way Teams writes it. None for a one-word name.
pub fn lastname_first(name: &str) -> Option<String> {
    let (first, last) = name.rsplit_once(' ')?;
    Some(format!("{last}, {first}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_tile_with_mute_state() {
        assert_eq!(
            parse_tile_name("Siarhei Hryb, Has control of production tools, muted, Context menu is available"),
            Some(TileInfo { name: "Siarhei Hryb".into(), unmuted: false, is_self: false })
        );
        assert_eq!(
            parse_tile_name("Alexander Shingel, video is on, Has control of production tools, Context menu is available"),
            Some(TileInfo { name: "Alexander Shingel".into(), unmuted: true, is_self: false })
        );
    }

    #[test]
    fn self_tile() {
        assert_eq!(
            parse_tile_name("Myself video, Vasiliy Kotov, Has control of production tools, Unmuted, Has context menu"),
            Some(TileInfo { name: "Vasiliy Kotov".into(), unmuted: true, is_self: true })
        );
    }

    #[test]
    fn decorations_and_whitespace_are_removed() {
        assert_eq!(normalize_name("Pavel Krylatov External unfamiliar"), "Pavel Krylatov");
        assert_eq!(normalize_name("Pavel Krylatov External"), "Pavel Krylatov");
        assert_eq!(normalize_name("Guest  Person (Guest)"), "Guest Person");
        assert_eq!(normalize_name("  Ivan   Auchynnikau "), "Ivan Auchynnikau");
        assert_eq!(
            parse_tile_name("Pavel Krylatov External unfamiliar, muted, Context menu is available").unwrap().name,
            "Pavel Krylatov"
        );
    }

    /// 2026-11-11 live check: the tile name cuts "Piskun, Gregory" at the
    /// comma; its Text child holds the full name, its badge a second Text.
    #[test]
    fn lastname_first_names_come_from_the_text_child_and_are_reordered() {
        let raw = "Piskun, Gregory External unfamiliar, video is on, Context menu is available";
        let texts = vec!["Piskun, Gregory".to_string(), "External unfamiliar".to_string()];
        assert_eq!(
            parse_tile(raw, &texts),
            Some(TileInfo { name: "Gregory Piskun".into(), unmuted: true, is_self: false })
        );
        assert_eq!(parse_tile(raw, &[]).unwrap().name, "Piskun", "without texts the old cut remains the fallback");
    }

    #[test]
    fn the_text_child_also_names_the_self_tile() {
        let raw = "Myself video, Vasiliy Kotov, Has control of production tools, Unmuted, Has context menu";
        let info = parse_tile(raw, &["Vasiliy Kotov".to_string()]).unwrap();
        assert_eq!((info.name.as_str(), info.is_self), ("Vasiliy Kotov", true));
    }

    #[test]
    fn texts_not_in_the_tile_name_are_ignored() {
        let raw = "Alexander Shingel, video is on, Context menu is available";
        let texts = vec!["Alexander Shingel".to_string(), "Some caption text that is long".to_string()];
        assert_eq!(parse_tile(raw, &texts).unwrap().name, "Alexander Shingel");
    }

    #[test]
    fn reordering_and_its_inverse() {
        assert_eq!(normalize_name("Piskun, Gregory"), "Gregory Piskun");
        assert_eq!(normalize_name("Piskun,Gregory"), "Gregory Piskun");
        assert_eq!(normalize_name("Ivan Auchynnikau"), "Ivan Auchynnikau");
        assert_eq!(normalize_name("a, b, c"), "a, b, c", "only a single comma reorders");
        assert_eq!(lastname_first("Gregory Piskun").as_deref(), Some("Piskun, Gregory"));
        assert_eq!(lastname_first("Echo"), None);
    }

    #[test]
    fn only_tiles_are_recognised() {
        assert!(is_tile_name("Dmitry Roy, muted, Context menu is available"));
        assert!(is_tile_name("Myself video, X, Unmuted, Has context menu"));
        assert!(!is_tile_name("More options"));
        assert_eq!(parse_tile_name(", muted, Context menu is available"), None);
    }
}

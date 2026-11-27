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

// Russian wording is from a probe of the new Teams in Russian (2026-11-16):
// "Доступно контекстное меню", "видео включено", "Управляет рабочими
// инструментами", "уведомления отключены" (= muted), "Внешний незнакомый".
// shortcut: the Russian self-tile marker is still a guess (the probe saw no
// own tile); fix it from a `Teams tile` log line when one shows up.

/// True when a UIA `MenuItem` name looks like a call participant tile:
/// English "Context menu is available" / "Has context menu", Russian
/// "...контекстное меню...".
pub fn is_tile_name(raw: &str) -> bool {
    let lower = raw.to_lowercase();
    lower.contains("context menu") || lower.contains("контекстн")
}

/// First part of the local user's own tile name.
const SELF_MARKERS: [&str; 3] = ["myself video", "моё видео", "мое видео"];
/// Parts that say a participant is muted. Russian Teams translates "muted"
/// as "уведомления отключены"; "Unmuted" is not muted.
const MUTED_MARKERS: [&str; 2] = ["muted", "уведомления отключены"];
/// Other description parts that follow the name in a tile name.
const DESCRIPTORS: [&str; 5] = ["unmuted", "video is on", "has control of production tools", "видео включено", "управляет рабочими инструментами"];

/// Badges Teams renders as their own text inside a tile.
const BADGES: [&str; 8] = ["External", "External unfamiliar", "(Guest)", "Guest", "Внешний", "Внешний незнакомый", "(Гость)", "Гость"];

/// A part of a tile name that describes the tile rather than naming a person.
fn is_descriptor(part: &str) -> bool {
    let lower = part.to_lowercase();
    MUTED_MARKERS.contains(&lower.as_str()) || DESCRIPTORS.contains(&lower.as_str()) || is_tile_name(part)
}

/// What all menu item names of one Teams window say about its tiles, so tiles
/// and names are read in any interface language (design D5): participant
/// tiles share their last part (the context-menu phrase), and description
/// parts repeat across tiles while names do not. The English/Russian
/// dictionary above still applies on top, e.g. for a lone participant.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TileContext {
    /// Lower-cased last parts shared by two or more names.
    tails: std::collections::BTreeSet<String>,
    /// Lower-cased non-leading parts shared by two or more tiles.
    shared: std::collections::BTreeSet<String>,
}

fn lower_parts(raw: &str) -> Vec<String> {
    raw.split(',').map(|p| p.trim().to_lowercase()).collect()
}

fn at_least_two(counts: std::collections::HashMap<String, usize>) -> std::collections::BTreeSet<String> {
    counts.into_iter().filter(|(_, n)| *n >= 2).map(|(p, _)| p).collect()
}

impl TileContext {
    pub fn from_names<S: AsRef<str>>(names: &[S]) -> Self {
        let mut tails = std::collections::HashMap::new();
        for parts in names.iter().map(|n| lower_parts(n.as_ref())).filter(|p| p.len() >= 2) {
            *tails.entry(parts[parts.len() - 1].clone()).or_insert(0usize) += 1;
        }
        let mut ctx = Self { tails: at_least_two(tails), shared: Default::default() };
        let mut shared = std::collections::HashMap::new();
        for name in names.iter().map(AsRef::as_ref).filter(|n| ctx.is_tile(n)) {
            let mut parts: Vec<String> = lower_parts(name).into_iter().skip(1).collect();
            parts.sort();
            parts.dedup();
            for part in parts {
                *shared.entry(part).or_insert(0usize) += 1;
            }
        }
        ctx.shared = at_least_two(shared);
        ctx
    }

    /// A participant tile: the dictionary phrase, or a tail shared in this window.
    pub fn is_tile(&self, raw: &str) -> bool {
        is_tile_name(raw) || (raw.contains(',') && lower_parts(raw).last().is_some_and(|tail| self.tails.contains(tail)))
    }

    fn is_descriptor(&self, part: &str) -> bool {
        is_descriptor(part) || self.shared.contains(&part.to_lowercase())
    }

    /// Parse a tile's UIA name alone. None when no display name can be read.
    /// The name is the leading part, or the leading two when the second is
    /// not a description ("Piskun, Gregory External unfamiliar, video is on,
    /// ..."), because Russian Teams exposes no Text children to take it from.
    pub fn parse(&self, raw: &str) -> Option<TileInfo> {
        let parts: Vec<&str> = raw.split(',').map(str::trim).collect();
        let is_self = parts.len() > 1 && SELF_MARKERS.contains(&parts[0].to_lowercase().as_str());
        let rest = &parts[usize::from(is_self)..];
        let name_parts = match rest {
            [first, second, _, ..] if !self.is_descriptor(second) => vec![*first, *second],
            [first, ..] => vec![*first],
            [] => return None,
        };
        let name = normalize_name(&name_parts.join(", "));
        if name.is_empty() {
            return None;
        }
        let muted = parts.iter().skip(1).any(|p| MUTED_MARKERS.contains(&p.to_lowercase().as_str()));
        Some(TileInfo { name, unmuted: !muted, is_self })
    }
}

/// [`parse_tile_in`] with the dictionary only.
pub fn parse_tile(raw: &str, texts: &[String]) -> Option<TileInfo> {
    parse_tile_in(&TileContext::default(), raw, texts)
}

/// Parse a tile from its UIA name and the names of the `Text` elements
/// inside it. The display name comes from the longest such text that occurs in
/// the tile's name and is not a badge, because the tile's name is a
/// comma-separated description in which "Piskun, Gregory" would be cut at the
/// first comma. Without such a text the name comes from the tile name.
pub fn parse_tile_in(ctx: &TileContext, raw: &str, texts: &[String]) -> Option<TileInfo> {
    let mut info = ctx.parse(raw)?;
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

/// Parse a tile's UIA name with the dictionary only.
pub fn parse_tile_name(raw: &str) -> Option<TileInfo> {
    TileContext::default().parse(raw)
}

/// Remove Teams decorations that are not part of a person's name, collapse
/// whitespace, and turn a corporate "Lastname, Firstname" into "Firstname
/// Lastname", so the result reads like other names and matches the registry.
pub fn normalize_name(raw: &str) -> String {
    let mut name = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    for suffix in [" External unfamiliar", " External", " (Guest)", "(Guest)", " Внешний незнакомый", " Внешний", " (Гость)", "(Гость)"] {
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

/// The person a 1:1 call window is named after: Teams titles it
/// "<their name> | <org> | <account> | Microsoft Teams" (probe, 2026-11-27).
/// For any other window this is its subject, which matches no tile.
pub fn one_on_one_name(window_title: &str) -> Option<String> {
    let (first, _) = window_title.split_once(" | ")?;
    let name = normalize_name(first);
    (!name.is_empty()).then_some(name)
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

    /// Read one window: (raw, tile info) for the items read as tiles.
    fn window(names: &[&str]) -> Vec<(String, TileInfo)> {
        let ctx = TileContext::from_names(names);
        names.iter().filter(|n| ctx.is_tile(n)).map(|n| (n.to_string(), ctx.parse(n).unwrap())).collect()
    }

    fn info(name: &str, unmuted: bool) -> TileInfo {
        TileInfo { name: name.into(), unmuted, is_self: false }
    }

    /// The Russian call from the probe log, read as one window.
    #[test]
    fn a_russian_window_is_read() {
        let got = window(&[
            "Общий контент от пользователя Olga Kliamentsyeva",
            "Olga Kliamentsyeva, видео включено, Управляет рабочими инструментами, Доступно контекстное меню",
            "Marina Lanevskaya, видео включено, Управляет рабочими инструментами, уведомления отключены, Доступно контекстное меню",
            "Pavel Krylatov Внешний незнакомый, видео включено, уведомления отключены, Доступно контекстное меню",
            "Siarhei Hryb, Управляет рабочими инструментами, уведомления отключены, Доступно контекстное меню",
            "Piskun, Gregory Внешний незнакомый, видео включено, Доступно контекстное меню",
            "System",
        ]);
        let infos: Vec<TileInfo> = got.into_iter().map(|(_, i)| i).collect();
        assert_eq!(
            infos,
            vec![
                info("Olga Kliamentsyeva", true),
                info("Marina Lanevskaya", false),
                info("Pavel Krylatov", false),
                info("Siarhei Hryb", false),
                info("Gregory Piskun", true),
            ]
        );
    }

    /// A German call no dictionary word covers: tiles and names still read,
    /// mute is unknown so everyone counts as unmuted.
    #[test]
    fn a_window_in_another_language_is_read_from_its_structure() {
        let got = window(&[
            "Anna Schmidt, Video ist an, Hat Kontrolle über Produktionstools, stummgeschaltet, Kontextmenü verfügbar",
            "Müller, Hans, Video ist an, Kontextmenü verfügbar",
            "Jörg Weber, Hat Kontrolle über Produktionstools, stummgeschaltet, Kontextmenü verfügbar",
            "Weitere Optionen",
            "Inhalt geteilt von Anna Schmidt",
        ]);
        let names: Vec<(&str, bool)> = got.iter().map(|(_, i)| (i.name.as_str(), i.unmuted)).collect();
        assert_eq!(names, vec![("Anna Schmidt", true), ("Hans Müller", true), ("Jörg Weber", true)]);
    }

    #[test]
    fn a_lone_tile_is_read_only_in_a_dictionary_language() {
        assert!(window(&["Anna Schmidt, Video ist an, Kontextmenü verfügbar", "Weitere Optionen"]).is_empty());
        assert_eq!(window(&["Ivan Ivanov, видео включено, Доступно контекстное меню"]).len(), 1);
        assert_eq!(window(&["Ivan Ivanov, video is on, Context menu is available"]).len(), 1);
    }

    #[test]
    fn an_english_window_reads_as_before() {
        let got = window(&[
            "Siarhei Hryb, Has control of production tools, muted, Context menu is available",
            "Alexander Shingel, video is on, Has control of production tools, Context menu is available",
            "Myself video, Vasiliy Kotov, Has control of production tools, Unmuted, Has context menu",
            "Piskun, Gregory External unfamiliar, video is on, Context menu is available",
        ]);
        let infos: Vec<TileInfo> = got.into_iter().map(|(_, i)| i).collect();
        assert_eq!(
            infos,
            vec![
                info("Siarhei Hryb", false),
                info("Alexander Shingel", true),
                TileInfo { name: "Vasiliy Kotov".into(), unmuted: true, is_self: true },
                info("Gregory Piskun", true),
            ]
        );
    }

    /// Real tile names from the new Teams in Russian (probe, 2026-11-16).
    #[test]
    fn russian_tile_names_are_read() {
        let tile = |raw: &str| parse_tile(raw, &[]).filter(|_| is_tile_name(raw));
        assert_eq!(
            tile("Marina Lanevskaya, видео включено, Управляет рабочими инструментами, уведомления отключены, Доступно контекстное меню"),
            Some(TileInfo { name: "Marina Lanevskaya".into(), unmuted: false, is_self: false })
        );
        assert_eq!(
            tile("Olga Kliamentsyeva, видео включено, Управляет рабочими инструментами, Доступно контекстное меню"),
            Some(TileInfo { name: "Olga Kliamentsyeva".into(), unmuted: true, is_self: false })
        );
        assert_eq!(tile("Piskun, Gregory Внешний незнакомый, видео включено, Доступно контекстное меню").unwrap().name, "Gregory Piskun");
        assert_eq!(tile("Pavel Krylatov Внешний незнакомый, видео включено, уведомления отключены, Доступно контекстное меню").unwrap().name, "Pavel Krylatov");
        assert_eq!(tile("Siarhei Hryb, Управляет рабочими инструментами, уведомления отключены, Доступно контекстное меню").unwrap().unmuted, false);
        assert!(!is_tile_name("Общий контент от пользователя Olga Kliamentsyeva"));
        assert!(!is_tile_name("System"));
    }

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
        assert_eq!(parse_tile(raw, &[]).unwrap().name, "Gregory Piskun", "without texts the two leading parts are the name");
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
    fn a_one_on_one_window_is_named_after_the_other_person() {
        assert_eq!(one_on_one_name("Alexander Shingel | VENTION INC | a@b.com | Microsoft Teams").as_deref(), Some("Alexander Shingel"));
        assert_eq!(one_on_one_name("Piskun, Gregory | VENTION INC | a@b.com | Microsoft Teams").as_deref(), Some("Gregory Piskun"));
        assert_eq!(one_on_one_name("Microsoft Teams"), None);
        assert_eq!(one_on_one_name(" | VENTION INC"), None);
    }

    #[test]
    fn only_tiles_are_recognised() {
        assert!(is_tile_name("Dmitry Roy, muted, Context menu is available"));
        assert!(is_tile_name("Myself video, X, Unmuted, Has context menu"));
        assert!(!is_tile_name("More options"));
        assert_eq!(parse_tile_name(", muted, Context menu is available"), None);
    }
}

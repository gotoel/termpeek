//! `fonts_list` and `open_external` (docs/ipc.md "Misc").

use std::collections::BTreeMap;
use std::sync::Arc;

use tauri::State;

use super::error::{AppError, AppResult};
use super::types::FontInfo;
use super::validate as v;
use crate::app::{blocking, AppCore};

/// Most families returned by `fonts_list`.
pub const MAX_FONTS: usize = 2000;

/// Families shipped with the frontend (docs/design.md, "Layouts and themes"). Always listed, marked
/// `bundled`, whether or not they are also installed.
pub const BUNDLED_FONTS: &[(&str, bool)] = &[
    ("Inter", false),
    ("JetBrains Mono", true),
    ("Cascadia Code", true),
    ("Atkinson Hyperlegible Mono", true),
];

/// Builds the `fonts_list` result from `(family, monospace)` pairs: names
/// that fail the CSS-safe check are dropped (so the picker never offers a
/// name `settings_set` would refuse), duplicates merged (monospace if any
/// face is), bundled families added and flagged, sorted case-insensitively
/// with bundled first, bounded to [`MAX_FONTS`].
pub fn build_font_list(faces: impl IntoIterator<Item = (String, bool)>) -> Vec<FontInfo> {
    let mut map: BTreeMap<String, (String, bool)> = BTreeMap::new();
    for (family, mono) in faces {
        let family = family.trim().to_string();
        if !termpeek_store::valid_font_family(&family) {
            continue;
        }
        if map.len() >= MAX_FONTS * 2 && !map.contains_key(&family.to_lowercase()) {
            continue; // bound memory on machines with absurd font counts
        }
        let e = map.entry(family.to_lowercase()).or_insert((family, false));
        e.1 |= mono;
    }
    let mut out: Vec<FontInfo> = BUNDLED_FONTS
        .iter()
        .map(|(f, mono)| FontInfo {
            family: (*f).to_string(),
            monospace: *mono || map.get(&f.to_lowercase()).is_some_and(|e| e.1),
            bundled: true,
        })
        .collect();
    for (key, (family, monospace)) in map {
        if BUNDLED_FONTS.iter().any(|(b, _)| b.to_lowercase() == key) {
            continue;
        }
        if out.len() >= MAX_FONTS {
            break;
        }
        out.push(FontInfo {
            family,
            monospace,
            bundled: false,
        });
    }
    out
}

/// Installed families via fontdb (system font dirs and fontconfig config;
/// only names and the monospace flag are read).
fn system_faces() -> Vec<(String, bool)> {
    let mut db = fontdb::Database::new();
    db.load_system_fonts();
    db.faces()
        .filter_map(|f| f.families.first().map(|(n, _)| (n.clone(), f.monospaced)))
        .collect()
}

pub async fn fonts_list_impl(core: &Arc<AppCore>) -> AppResult<Vec<FontInfo>> {
    if let Some(v) = core.fonts.get() {
        return Ok(v.clone());
    }
    let list = blocking(|| Ok(build_font_list(system_faces()))).await?;
    Ok(core.fonts.get_or_init(|| list).clone())
}

/// Validates the URL; returns the normalised string that would be opened.
pub fn open_external_target(url: &str) -> AppResult<String> {
    Ok(v::external_url(url)?.to_string())
}

#[tauri::command]
pub async fn fonts_list(core: State<'_, Arc<AppCore>>) -> AppResult<Vec<FontInfo>> {
    fonts_list_impl(&core).await
}

/// Opens an http(s) link in the system browser. Only the re-serialised,
/// validated URL is handed to the OS opener, as a single argument (no shell).
#[tauri::command]
pub async fn open_external(url: String) -> AppResult<()> {
    let target = open_external_target(&url)?;
    blocking(move || {
        open::that_detached(&target)
            .map_err(|_| AppError::internal("The link could not be opened in a browser."))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_list_is_filtered_merged_bounded() {
        let faces = vec![
            ("DejaVu Sans Mono".to_string(), true),
            ("DejaVu Sans Mono".to_string(), false),
            ("dejavu sans mono".to_string(), false),
            ("Noto Sans".to_string(), false),
            ("Evil'; } body {".to_string(), false),
            ("url(x)".to_string(), false),
            ("JetBrains Mono".to_string(), true),
            ("".to_string(), false),
            ("x".repeat(65), false),
        ];
        let l = build_font_list(faces);
        let names: Vec<&str> = l.iter().map(|f| f.family.as_str()).collect();
        assert_eq!(
            names,
            [
                "Inter",
                "JetBrains Mono",
                "Cascadia Code",
                "Atkinson Hyperlegible Mono",
                "DejaVu Sans Mono",
                "Noto Sans"
            ]
        );
        assert!(l[..4].iter().all(|f| f.bundled));
        assert!(!l[0].monospace && l[1].monospace);
        assert!(l[4].monospace && !l[4].bundled);
        let many = (0..10_000).map(|i| (format!("Font {i}"), false));
        let l = build_font_list(many);
        assert_eq!(l.len(), MAX_FONTS);
        assert!(l
            .iter()
            .all(|f| termpeek_store::valid_font_family(&f.family)));
    }

    #[test]
    fn system_fonts_list_is_bounded_and_safe() {
        let l = build_font_list(system_faces());
        assert!(l.len() <= MAX_FONTS);
        assert!(l.len() >= BUNDLED_FONTS.len());
        for f in &l {
            assert!(termpeek_store::valid_font_family(&f.family), "{}", f.family);
            assert!(f.family.chars().count() <= termpeek_store::MAX_FONT_FAMILY_LEN);
        }
    }

    #[test]
    fn open_external_rejects_non_web_urls() {
        for bad in [
            "file:///etc/passwd",
            "javascript:alert(document.cookie)",
            "data:text/html;base64,PHNjcmlwdD4=",
            "FILE:///C:/Windows/System32/calc.exe",
            "vbscript:msgbox",
            "ms-settings:",
            "-https://example.com",
        ] {
            assert!(open_external_target(bad).is_err(), "{bad}");
        }
        assert_eq!(
            open_external_target("https://example.com/docs?q=1").unwrap(),
            "https://example.com/docs?q=1"
        );
    }
}

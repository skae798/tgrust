//! A private Pango map keeps emoji preferences local to Pult windows.
use adw::prelude::*;
use gtk::{glib::translate::*, pango};
use std::{ffi::c_void, io::Write};

struct EmojiMap {
    map: pango::FontMap,
    _files: [tempfile::TempPath; 2],
}

thread_local! {
    static EMOJI: Option<EmojiMap> = load().inspect_err(|e| eprintln!("Pult emoji: {e}")).ok();
}

pub(crate) fn enable(window: &gtk::Window) {
    EMOJI.with(|fonts| {
        if let Some(fonts) = fonts {
            window.set_font_map(Some(&fonts.map));
        }
    });
}

#[link(name = "fontconfig")]
unsafe extern "C" {
    fn FcConfigCreate() -> *mut c_void;
    fn FcConfigDestroy(config: *mut c_void);
    fn FcConfigParseAndLoadFromMemory(config: *mut c_void, xml: *const u8, complain: i32) -> i32;
    fn FcConfigParseAndLoad(config: *mut c_void, path: *const u8, complain: i32) -> i32;
    fn FcConfigBuildFonts(config: *mut c_void) -> i32;
    fn FcConfigAppFontAddFile(config: *mut c_void, path: *const u8) -> i32;
}
#[link(name = "pangocairo-1.0")]
unsafe extern "C" {
    fn pango_cairo_font_map_new_for_font_type(kind: i32) -> *mut pango::ffi::PangoFontMap;
}
#[link(name = "pangoft2-1.0")]
unsafe extern "C" {
    fn pango_fc_font_map_set_config(map: *mut pango::ffi::PangoFontMap, config: *mut c_void);
}

fn font_file(bytes: &[u8]) -> anyhow::Result<tempfile::TempPath> {
    let mut file = tempfile::Builder::new()
        .prefix("tgrust-emoji-")
        .suffix(".ttf")
        .tempfile()?;
    file.write_all(bytes)?;
    // Close the writer before Fontconfig opens the file on Windows.
    Ok(file.into_temp_path())
}

fn load() -> anyhow::Result<EmojiMap> {
    let files = [
        font_file(include_bytes!("../data/noto-emoji/NotoEmoji.ttf"))?,
        font_file(include_bytes!("../data/pult-symbols/PultSymbols.ttf"))?,
    ];
    let paths = files
        .iter()
        .map(|file| {
            let path = file
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("Invalid font path"))?;
            Ok(std::ffi::CString::new(path)?)
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    // Pango requests the generic emoji family ahead of CSS families.
    // VS16 (e.g. ☺️) can also request a color font, overriding the family.
    // Prefer outlines only for this window's emoji runs, never strip selectors
    // from the original text or restrict fallback to available glyphs.
    let rule = cr#"<fontconfig><match>
        <test name="family" qual="first"><string>emoji</string></test>
        <edit name="family" mode="prepend" binding="strong">
            <string>Noto Emoji</string><string>Pult Symbols</string>
        </edit>
        <edit name="color" mode="assign"><bool>false</bool></edit>
    </match></fontconfig>"#;
    // SAFETY: the FT constructor returns an owned PangoFcFontMap or null.
    // All input strings are NUL terminated. The map retains its own config
    // reference, and the backing files live for the lifetime of the UI thread.
    unsafe {
        let raw = pango_cairo_font_map_new_for_font_type(gtk::cairo::FontType::FontTypeFt.into());
        anyhow::ensure!(!raw.is_null(), "FreeType unavailable");
        let map: pango::FontMap = from_glib_full(raw);
        let config = FcConfigCreate();
        anyhow::ensure!(!config.is_null(), "No Fontconfig configuration");
        let rule_ok = FcConfigParseAndLoadFromMemory(config, rule.as_ptr().cast(), 1) != 0;
        let config_ok = FcConfigParseAndLoad(config, std::ptr::null(), 1) != 0;
        let fonts_ok = FcConfigBuildFonts(config) != 0;
        let file_ok = paths
            .iter()
            .all(|path| FcConfigAppFontAddFile(config, path.as_ptr().cast()) != 0);
        let ok = rule_ok && config_ok && fonts_ok && file_ok;
        if ok {
            pango_fc_font_map_set_config(raw, config);
        }
        FcConfigDestroy(config);
        anyhow::ensure!(
            ok,
            "Could not load font ({rule_ok}, {config_ok}, {fonts_ok}, {file_ok})"
        );
        Ok(EmojiMap { map, _files: files })
    }
}

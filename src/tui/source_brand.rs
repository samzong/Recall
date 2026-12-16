use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use ratatui::style::Color;
use walkdir::WalkDir;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IconStyle {
    Glyph,
    Nerd,
    Plain,
}

impl IconStyle {
    fn from_setting(setting: Option<&str>) -> Self {
        match setting.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
            Some("nerd" | "nerd-font") => Self::Nerd,
            Some("plain" | "unicode" | "ascii" | "off" | "0") => Self::Plain,
            _ => Self::Glyph,
        }
    }

    fn resolve(setting: Option<&str>, font_installed: bool) -> Self {
        match setting.map(str::trim) {
            Some(explicit) if !explicit.is_empty() && !explicit.eq_ignore_ascii_case("auto") => {
                Self::from_setting(Some(explicit))
            }
            _ if font_installed => Self::Glyph,
            _ => Self::Plain,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SourceBrand {
    pub(crate) mark: &'static str,
    pub(crate) color: Color,
}

pub(crate) fn source_brand(source: &str) -> SourceBrand {
    static STYLE: OnceLock<IconStyle> = OnceLock::new();
    let style = *STYLE.get_or_init(|| {
        let setting = std::env::var("RECALL_ICON_STYLE").ok();
        let explicit = setting
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"));
        let font_ready = explicit || has_agent_icon_font_in_dirs(&system_font_dirs());
        IconStyle::resolve(setting.as_deref(), font_ready)
    });
    source_brand_with_style(source, style)
}

fn system_font_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(windows)]
    {
        let windir = std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        dirs.push(windir.join("Fonts"));
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            dirs.push(local_app_data.join("Microsoft").join("Windows").join("Fonts"));
        } else if let Some(home) = dirs::home_dir() {
            dirs.push(
                home.join("AppData").join("Local").join("Microsoft").join("Windows").join("Fonts"),
            );
        }
    }
    #[cfg(target_os = "macos")]
    {
        dirs.push(PathBuf::from("/Library/Fonts"));
        if let Some(home) = dirs::home_dir() {
            dirs.push(home.join("Library").join("Fonts"));
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(data_dir) = dirs::data_local_dir() {
            dirs.push(data_dir.join("fonts"));
        }
        if let Some(home) = dirs::home_dir() {
            dirs.push(home.join(".local").join("share").join("fonts"));
            dirs.push(home.join(".fonts"));
        }
        dirs.push(PathBuf::from("/usr/local/share/fonts"));
        dirs.push(PathBuf::from("/usr/share/fonts"));
    }
    dirs
}

fn has_agent_icon_font_in_dirs(dirs: &[PathBuf]) -> bool {
    dirs.iter().any(|dir| {
        if !dir.is_dir() {
            return false;
        }
        WalkDir::new(dir)
            .max_depth(3)
            .into_iter()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_file())
            .any(|entry| is_agent_icon_font_filename(entry.path()))
    })
}

fn is_agent_icon_font_filename(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    if !matches!(ext.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc") {
        return false;
    }
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    let lower = stem.to_ascii_lowercase();
    lower.contains("recallagenticons")
        || lower.contains("ominisymbols")
        || lower.contains("cascadiaomini")
        || lower.contains("herdragenticons")
        || lower.contains("jetbrainsmonoherdr")
}

fn source_brand_with_style(source: &str, style: IconStyle) -> SourceBrand {
    let make = |nerd, fallback, r, g, b| brand(style, nerd, fallback, r, g, b);
    let mut selected = match source {
        "claude-code" => make(None, "✳", 217, 119, 87),
        "codex" => make(None, "◎", 16, 163, 127),
        "opencode" => make(Some("\u{f121}"), "◇", 245, 166, 35),
        "pi" => make(None, "π", 190, 120, 255),
        "omp" => make(Some("\u{f489}"), "⌥", 255, 139, 61),
        "antigravity" | "antigravity-cli" => make(Some("\u{f135}"), "△", 139, 92, 246),
        "gemini-cli" => make(Some("\u{f1a0}"), "✦", 66, 133, 244),
        "grok" => make(None, "𝕏", 210, 210, 210),
        "kiro-cli" => make(None, "◆", 152, 101, 245),
        "copilot-cli" => make(Some("\u{ec1e}"), "∞", 137, 87, 229),
        "copilot-chat" => make(Some("\u{f4ad}"), "◉", 94, 129, 172),
        "cursor" => make(None, "▰", 190, 190, 190),
        "cline" => make(Some("\u{f120}"), "◈", 238, 105, 80),
        "roo" => make(None, "◒", 62, 180, 137),
        "deepseek-harness" => make(None, "◫", 77, 107, 254),
        "droid" => make(Some("\u{f06a9}"), "❋", 36, 200, 157),
        "kimi-code" => make(Some("\u{f186}"), "☾", 105, 102, 255),
        "qwen-code" => make(None, "Q", 99, 102, 241),
        "kilo-code" => make(None, "K", 0, 188, 212),
        "crush" => make(None, "C", 236, 72, 153),
        "amp" => make(None, "A", 180, 130, 240),
        "devin" => make(None, "D", 101, 169, 206),
        "qoder" => make(None, "Q", 124, 100, 238),
        "kimchi" => make(None, "K", 239, 68, 68),
        "muse-code" => make(None, "M", 136, 178, 229),
        "minimax-code" => make(None, "M", 244, 63, 94),
        "mimo-code" => make(None, "M", 251, 146, 60),
        "goose" => make(None, "G", 242, 184, 70),
        "openhands" => make(None, "O", 250, 204, 21),
        "codebuddy" => make(None, "B", 56, 189, 248),
        "trae-cli" => make(None, "T", 50, 240, 140),
        "junie" => make(None, "J", 74, 222, 128),
        "zed" => make(None, "Z", 59, 130, 246),
        "warp" => make(None, "W", 1, 164, 255),
        "zcode" => make(None, "Z", 72, 187, 120),
        "mistral-vibe" => make(None, "V", 255, 112, 0),
        "cherry-studio" => make(None, "C", 239, 83, 80),
        "codewhale" => make(None, "W", 56, 189, 248),
        "openclaude" => make(None, "✳", 217, 119, 87),
        "gjc" => make(None, "G", 96, 165, 250),
        "prime-agent" => make(None, "P", 168, 85, 247),
        "rx-agent" => make(None, "R", 45, 212, 191),
        "senpi" => make(None, "S", 244, 114, 182),
        _ => make(None, "•", 120, 200, 120),
    };

    if style == IconStyle::Glyph
        && let Some(mark) = agent_icon_glyph(source)
    {
        selected.mark = mark;
    }
    selected
}

fn brand(
    style: IconStyle,
    nerd_font_mark: Option<&'static str>,
    fallback_mark: &'static str,
    r: u8,
    g: u8,
    b: u8,
) -> SourceBrand {
    let mark = if style == IconStyle::Nerd {
        nerd_font_mark.unwrap_or(fallback_mark)
    } else {
        fallback_mark
    };
    SourceBrand { mark, color: Color::Rgb(r, g, b) }
}

fn agent_icon_glyph(source: &str) -> Option<&'static str> {
    Some(match source {
        "claude-code" => "\u{e1a0}",
        "codex" => "\u{e1a1}",
        "opencode" => "\u{e1a2}",
        "omp" => "\u{e1a3}",
        "cline" => "\u{e1a4}",
        "kimi-code" => "\u{e1a6}",
        "kilo-code" => "\u{e1a7}",
        "pi" => "\u{e1a9}",
        "cursor" => "\u{e1ab}",
        "copilot-cli" | "copilot-chat" => "\u{e1ac}",
        "deepseek-harness" => "\u{e1ad}",
        "gemini-cli" => "\u{e1ae}",
        "qwen-code" => "\u{e1b0}",
        "grok" => "\u{e1b1}",
        "antigravity" | "antigravity-cli" => "\u{e1b2}",
        "kiro-cli" => "\u{e1b3}",
        "amp" => "\u{e1b4}",
        "devin" => "\u{e1b5}",
        "qoder" => "\u{e1b6}",
        "kimchi" => "\u{e1b8}",
        "muse-code" => "\u{e1b9}",
        "crush" => "\u{e1ba}",
        "droid" => "\u{e1bb}",
        "minimax-code" => "\u{e1bc}",
        "mimo-code" => "\u{e1bd}",
        "goose" => "\u{e1be}",
        "openhands" => "\u{e1bf}",
        "codebuddy" => "\u{e1c6}",
        "trae-cli" => "\u{e1c7}",
        "junie" => "\u{e1c8}",
        "zed" => "\u{e1c9}",
        "warp" => "\u{e1ca}",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    const SUPPORTED_SOURCES: &[&str] = &[
        "amp",
        "antigravity",
        "antigravity-cli",
        "cherry-studio",
        "claude-code",
        "cline",
        "codebuddy",
        "codewhale",
        "codex",
        "copilot-chat",
        "copilot-cli",
        "crush",
        "cursor",
        "deepseek-harness",
        "devin",
        "droid",
        "gemini-cli",
        "gjc",
        "goose",
        "grok",
        "junie",
        "kilo-code",
        "kimchi",
        "kimi-code",
        "kiro-cli",
        "mimo-code",
        "minimax-code",
        "mistral-vibe",
        "muse-code",
        "omp",
        "openclaude",
        "opencode",
        "openhands",
        "pi",
        "prime-agent",
        "qoder",
        "qwen-code",
        "roo",
        "rx-agent",
        "senpi",
        "trae-cli",
        "warp",
        "zcode",
        "zed",
    ];

    #[test]
    fn known_sources_have_distinct_brand_visuals() {
        assert_ne!(source_brand("claude-code"), source_brand("codex"));
        assert_ne!(source_brand("gemini-cli"), source_brand("deepseek-harness"));
        assert_ne!(source_brand("omp"), source_brand("pi"));
    }

    #[test]
    fn antigravity_and_antigravity_cli_share_brand_icon_and_color() {
        for style in [IconStyle::Glyph, IconStyle::Nerd, IconStyle::Plain] {
            assert_eq!(
                source_brand_with_style("antigravity", style),
                source_brand_with_style("antigravity-cli", style)
            );
        }
    }

    #[test]
    fn every_supported_source_has_single_column_mark_in_all_styles() {
        for source in SUPPORTED_SOURCES {
            for style in [IconStyle::Glyph, IconStyle::Nerd, IconStyle::Plain] {
                let b = source_brand_with_style(source, style);
                assert!(!b.mark.is_empty(), "missing mark for {source}");
                assert_eq!(
                    unicode_width::UnicodeWidthStr::width(b.mark),
                    1,
                    "unexpected display width for {source} in {style:?}"
                );
            }
        }
    }

    #[test]
    fn icon_style_resolution_and_aliases() {
        assert_eq!(IconStyle::resolve(None, true), IconStyle::Glyph);
        assert_eq!(IconStyle::resolve(None, false), IconStyle::Plain);
        assert_eq!(IconStyle::resolve(Some("auto"), true), IconStyle::Glyph);
        assert_eq!(IconStyle::resolve(Some("auto"), false), IconStyle::Plain);
        assert_eq!(IconStyle::resolve(Some(""), false), IconStyle::Plain);

        for alias in ["glyph", "recall", "omini", "ominisymbols", "herdr", "herdr-agent-icons"] {
            assert_eq!(IconStyle::resolve(Some(alias), false), IconStyle::Glyph);
        }
        for alias in ["nerd", "nerd-font"] {
            assert_eq!(IconStyle::resolve(Some(alias), false), IconStyle::Nerd);
        }
        for alias in ["plain", "unicode", "ascii", "off", "0"] {
            assert_eq!(IconStyle::resolve(Some(alias), true), IconStyle::Plain);
        }
    }

    #[test]
    fn detects_compatible_agent_icon_fonts() {
        let tmp = tempfile::tempdir().unwrap();
        let empty = tmp.path().join("empty");
        fs::create_dir_all(&empty).unwrap();
        assert!(!has_agent_icon_font_in_dirs(std::slice::from_ref(&empty)));

        for filename in [
            "RecallAgentIcons-Regular.ttf",
            "OminiSymbols-Regular.ttf",
            "CascadiaOmini-Regular.ttf",
            "HerdrAgentIconsMax-Regular.ttf",
            "JetBrainsMonoHerdr-Regular.ttf",
        ] {
            let dir = tmp.path().join(filename);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join(filename), b"dummy").unwrap();
            assert!(has_agent_icon_font_in_dirs(&[dir]), "failed to detect {filename}");
        }
    }

    #[test]
    fn pua_codepoints_match_bundled_recall_agent_icons_font() {
        let logos = [
            ("claude-code", 0xe1a0),
            ("codex", 0xe1a1),
            ("opencode", 0xe1a2),
            ("omp", 0xe1a3),
            ("cline", 0xe1a4),
            ("kimi-code", 0xe1a6),
            ("kilo-code", 0xe1a7),
            ("pi", 0xe1a9),
            ("cursor", 0xe1ab),
            ("copilot-cli", 0xe1ac),
            ("copilot-chat", 0xe1ac),
            ("deepseek-harness", 0xe1ad),
            ("gemini-cli", 0xe1ae),
            ("qwen-code", 0xe1b0),
            ("grok", 0xe1b1),
            ("antigravity", 0xe1b2),
            ("antigravity-cli", 0xe1b2),
            ("kiro-cli", 0xe1b3),
            ("amp", 0xe1b4),
            ("devin", 0xe1b5),
            ("qoder", 0xe1b6),
            ("kimchi", 0xe1b8),
            ("muse-code", 0xe1b9),
            ("crush", 0xe1ba),
            ("droid", 0xe1bb),
            ("minimax-code", 0xe1bc),
            ("mimo-code", 0xe1bd),
            ("goose", 0xe1be),
            ("openhands", 0xe1bf),
            ("codebuddy", 0xe1c6),
            ("trae-cli", 0xe1c7),
            ("junie", 0xe1c8),
            ("zed", 0xe1c9),
            ("warp", 0xe1ca),
        ];
        for (source, codepoint) in logos {
            let glyph = source_brand_with_style(source, IconStyle::Glyph);
            assert_eq!(glyph.mark.chars().count(), 1);
            assert_eq!(glyph.mark.chars().next().unwrap() as u32, codepoint);
            assert_eq!(glyph.color, source_brand_with_style(source, IconStyle::Plain).color);
        }
    }

    #[test]
    fn unmapped_sources_fall_back_to_plain_unicode_in_glyph_mode() {
        for source in ["roo", "rx-agent", "zcode", "unknown"] {
            assert_eq!(
                source_brand_with_style(source, IconStyle::Glyph),
                source_brand_with_style(source, IconStyle::Plain)
            );
        }
    }
}

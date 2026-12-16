use ratatui::style::Color;

use crate::tui::agent_icon_data::{
    ICON_AGY, ICON_AMP, ICON_CLAUDE, ICON_CLINE, ICON_CODEBUDDY, ICON_CODEX, ICON_COPILOT,
    ICON_CRUSH, ICON_CURSOR, ICON_DEEPSEEK, ICON_DEVIN, ICON_DROID, ICON_GEMINI, ICON_GOOSE,
    ICON_GROK, ICON_JUNIE, ICON_KILO, ICON_KIMCHI, ICON_KIMI, ICON_KIRO, ICON_MINIMAX, ICON_MUSE,
    ICON_OMP, ICON_OPENCODE, ICON_OPENHANDS, ICON_PI, ICON_QODERCLI, ICON_QWEN, ICON_TRAE,
    ICON_WARP, ICON_XIAOMIMIMO, ICON_ZEDINDUSTRIES, IconBitmap,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IconStyle {
    Auto,
    Off,
}

impl IconStyle {
    pub(crate) fn from_env() -> Self {
        let setting = std::env::var("RECALL_ICON_STYLE").ok();
        Self::from_setting(setting.as_deref())
    }

    pub(crate) fn from_setting(setting: Option<&str>) -> Self {
        match setting.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
            Some("off" | "0" | "false") => Self::Off,
            _ => Self::Auto,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GraphicsProtocol {
    None,
    #[cfg(windows)]
    QuerySixel,
    Kitty,
    Sixel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IconMode {
    Off,
    Fallback,
    Graphics(GraphicsProtocol),
}

impl IconMode {
    pub(crate) fn resolve(style: IconStyle, protocol: GraphicsProtocol) -> Self {
        match style {
            IconStyle::Off => Self::Off,
            IconStyle::Auto => match protocol {
                GraphicsProtocol::None => Self::Fallback,
                #[cfg(windows)]
                GraphicsProtocol::QuerySixel => Self::Fallback,
                proto => Self::Graphics(proto),
            },
        }
    }

    pub(crate) fn bitmap(self, id: &str) -> Option<&'static IconBitmap> {
        match self {
            Self::Graphics(_) => source_icon_bitmap(id),
            Self::Fallback | Self::Off => None,
        }
    }
}

fn source_icon_bitmap(source: &str) -> Option<&'static IconBitmap> {
    Some(match source {
        "claude-code" | "openclaude" => &ICON_CLAUDE,
        "codex" => &ICON_CODEX,
        "opencode" => &ICON_OPENCODE,
        "omp" => &ICON_OMP,
        "cline" => &ICON_CLINE,
        "kimi-code" => &ICON_KIMI,
        "kilo-code" => &ICON_KILO,
        "pi" => &ICON_PI,
        "cursor" => &ICON_CURSOR,
        "copilot-cli" | "copilot-chat" => &ICON_COPILOT,
        "deepseek-harness" => &ICON_DEEPSEEK,
        "gemini-cli" => &ICON_GEMINI,
        "qwen-code" => &ICON_QWEN,
        "grok" => &ICON_GROK,
        "antigravity" | "antigravity-cli" => &ICON_AGY,
        "kiro-cli" => &ICON_KIRO,
        "amp" => &ICON_AMP,
        "devin" => &ICON_DEVIN,
        "qoder" => &ICON_QODERCLI,
        "kimchi" => &ICON_KIMCHI,
        "muse-code" => &ICON_MUSE,
        "crush" => &ICON_CRUSH,
        "droid" => &ICON_DROID,
        "minimax-code" => &ICON_MINIMAX,
        "mimo-code" => &ICON_XIAOMIMIMO,
        "goose" => &ICON_GOOSE,
        "openhands" => &ICON_OPENHANDS,
        "codebuddy" => &ICON_CODEBUDDY,
        "trae-cli" => &ICON_TRAE,
        "junie" => &ICON_JUNIE,
        "zed" => &ICON_ZEDINDUSTRIES,
        "warp" => &ICON_WARP,
        _ => return None,
    })
}

pub(crate) fn source_brand_color(source: &str) -> Color {
    if let Some(bitmap) = source_icon_bitmap(source) {
        if source == "copilot-chat" {
            return Color::Rgb(94, 129, 172);
        }
        let (r, g, b) = bitmap.rgb;
        return Color::Rgb(r, g, b);
    }
    let (r, g, b) = match source {
        "roo" => (62, 180, 137),
        "zcode" => (72, 187, 120),
        "mistral-vibe" => (255, 112, 0),
        "cherry-studio" => (239, 83, 80),
        "codewhale" => (56, 189, 248),
        "gjc" => (96, 165, 250),
        "prime-agent" => (168, 85, 247),
        "rx-agent" => (45, 212, 191),
        "senpi" => (244, 114, 182),
        _ => (120, 200, 120),
    };
    Color::Rgb(r, g, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_style_only_distinguishes_auto_and_off() {
        assert_eq!(IconStyle::from_setting(None), IconStyle::Auto);
        assert_eq!(IconStyle::from_setting(Some("")), IconStyle::Auto);
        assert_eq!(IconStyle::from_setting(Some("auto")), IconStyle::Auto);
        assert_eq!(IconStyle::from_setting(Some("AUTO")), IconStyle::Auto);
        assert_eq!(IconStyle::from_setting(Some("off")), IconStyle::Off);
        assert_eq!(IconStyle::from_setting(Some("OFF")), IconStyle::Off);
        assert_eq!(IconStyle::from_setting(Some("0")), IconStyle::Off);
    }

    #[test]
    fn icon_mode_resolves_graphics_fallback_and_off() {
        assert_eq!(IconMode::resolve(IconStyle::Off, GraphicsProtocol::Kitty), IconMode::Off);
        assert_eq!(IconMode::resolve(IconStyle::Off, GraphicsProtocol::Sixel), IconMode::Off);
        assert_eq!(IconMode::resolve(IconStyle::Auto, GraphicsProtocol::None), IconMode::Fallback);
        assert_eq!(
            IconMode::resolve(IconStyle::Auto, GraphicsProtocol::Kitty),
            IconMode::Graphics(GraphicsProtocol::Kitty)
        );
        assert_eq!(
            IconMode::resolve(IconStyle::Auto, GraphicsProtocol::Sixel),
            IconMode::Graphics(GraphicsProtocol::Sixel)
        );
    }

    #[test]
    fn shared_brand_sources_reuse_icons_cleanly() {
        assert_eq!(source_icon_bitmap("antigravity"), source_icon_bitmap("antigravity-cli"));
        assert_eq!(source_icon_bitmap("copilot-cli"), source_icon_bitmap("copilot-chat"));
        assert_eq!(source_icon_bitmap("claude-code"), source_icon_bitmap("openclaude"));
        assert!(source_icon_bitmap("roo").is_none());
        assert_ne!(source_brand_color("claude-code"), source_brand_color("codex"));
    }
}

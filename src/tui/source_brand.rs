use ratatui::style::Color;

use crate::tui::agent_icon_data::{
    ICON_AGY, ICON_AGYDESKTOP, ICON_AMP, ICON_CHERRYSTUDIO, ICON_CLAUDE, ICON_CLINE,
    ICON_CODEBUDDY, ICON_CODEWHALE, ICON_CODEX, ICON_COPILOT, ICON_COPILOTCHAT, ICON_CRUSH,
    ICON_CURSOR, ICON_DEEPSEEK, ICON_DEVIN, ICON_DROID, ICON_GEMINI, ICON_GJC, ICON_GOOSE,
    ICON_GROK, ICON_HERMES, ICON_JUNIE, ICON_KILO, ICON_KIMCHI, ICON_KIMI, ICON_KIRO, ICON_MINIMAX,
    ICON_MISTRALVIBE, ICON_MUSE, ICON_OMP, ICON_OPENCLAUDE, ICON_OPENCODE, ICON_OPENHANDS, ICON_PI,
    ICON_PRIMEAGENT, ICON_QODERCLI, ICON_QWEN, ICON_ROO, ICON_RXAGENT, ICON_SENPI, ICON_STEPCODE,
    ICON_TRAE, ICON_WARP, ICON_XIAOMIMIMO, ICON_ZCODE, ICON_ZEDINDUSTRIES, IconBitmap,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IconStyle {
    Auto,
    Off,
    Kitty,
    Sixel,
}

impl IconStyle {
    pub(crate) fn from_env() -> Self {
        let setting = std::env::var("RECALL_ICON_STYLE").ok();
        Self::from_setting(setting.as_deref())
    }

    pub(crate) fn from_setting(setting: Option<&str>) -> Self {
        match setting.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
            Some("off" | "0" | "false") => Self::Off,
            Some("kitty") => Self::Kitty,
            Some("sixel") => Self::Sixel,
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
            IconStyle::Auto | IconStyle::Kitty | IconStyle::Sixel => match protocol {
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
        "claude-code" => &ICON_CLAUDE,
        "openclaude" => &ICON_OPENCLAUDE,
        "codex" => &ICON_CODEX,
        "opencode" => &ICON_OPENCODE,
        "omp" => &ICON_OMP,
        "cline" => &ICON_CLINE,
        "kimi-code" => &ICON_KIMI,
        "kilo-code" => &ICON_KILO,
        "pi" => &ICON_PI,
        "cursor" => &ICON_CURSOR,
        "copilot-cli" => &ICON_COPILOT,
        "copilot-chat" => &ICON_COPILOTCHAT,
        "deepseek-harness" => &ICON_DEEPSEEK,
        "gemini-cli" => &ICON_GEMINI,
        "qwen-code" => &ICON_QWEN,
        "grok" => &ICON_GROK,
        "antigravity" => &ICON_AGYDESKTOP,
        "antigravity-cli" => &ICON_AGY,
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
        "hermes-agent" => &ICON_HERMES,
        "openhands" => &ICON_OPENHANDS,
        "codebuddy" => &ICON_CODEBUDDY,
        "trae-cli" => &ICON_TRAE,
        "junie" => &ICON_JUNIE,
        "zed" => &ICON_ZEDINDUSTRIES,
        "warp" => &ICON_WARP,
        "cherry-studio" => &ICON_CHERRYSTUDIO,
        "codewhale" => &ICON_CODEWHALE,
        "roo" => &ICON_ROO,
        "mistral-vibe" => &ICON_MISTRALVIBE,
        "zcode" => &ICON_ZCODE,
        "prime-agent" => &ICON_PRIMEAGENT,
        "gjc" => &ICON_GJC,
        "senpi" => &ICON_SENPI,
        "stepcode" => &ICON_STEPCODE,
        "rx-agent" => &ICON_RXAGENT,
        _ => return None,
    })
}

pub(crate) fn source_brand_color(source: &str) -> Color {
    if let Some(bitmap) = source_icon_bitmap(source) {
        let (r, g, b) = bitmap.rgb;
        return Color::Rgb(r, g, b);
    }
    Color::Rgb(120, 200, 120)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_style_parses_auto_off_and_explicit_protocols() {
        assert_eq!(IconStyle::from_setting(None), IconStyle::Auto);
        assert_eq!(IconStyle::from_setting(Some("")), IconStyle::Auto);
        assert_eq!(IconStyle::from_setting(Some("auto")), IconStyle::Auto);
        assert_eq!(IconStyle::from_setting(Some("AUTO")), IconStyle::Auto);
        assert_eq!(IconStyle::from_setting(Some("off")), IconStyle::Off);
        assert_eq!(IconStyle::from_setting(Some("OFF")), IconStyle::Off);
        assert_eq!(IconStyle::from_setting(Some("0")), IconStyle::Off);
        assert_eq!(IconStyle::from_setting(Some("kitty")), IconStyle::Kitty);
        assert_eq!(IconStyle::from_setting(Some("SIXEL")), IconStyle::Sixel);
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
    fn shared_brand_sources_have_distinct_tinted_icons() {
        let rgb = |id| source_icon_bitmap(id).unwrap().rgb;
        assert_ne!(rgb("antigravity"), rgb("antigravity-cli"));
        assert_ne!(rgb("copilot-cli"), rgb("copilot-chat"));
        assert_ne!(rgb("claude-code"), rgb("openclaude"));
        assert_ne!(rgb("pi"), rgb("senpi"));
        assert_ne!(rgb("copilot-cli"), rgb("qoder"));
        let alpha =
            |id| source_icon_bitmap(id).unwrap().rgba().unwrap().into_iter().skip(3).step_by(4);
        assert!(alpha("pi").eq(alpha("senpi")));
        assert!(alpha("claude-code").eq(alpha("openclaude")));
        assert!(alpha("copilot-cli").eq(alpha("copilot-chat")));
        assert!(alpha("antigravity-cli").eq(alpha("antigravity")));
        assert!(source_icon_bitmap("unknown-source").is_none());
        assert_ne!(source_brand_color("claude-code"), source_brand_color("codex"));
    }

    #[test]
    fn every_registered_adapter_has_an_icon_bitmap() {
        for adapter in crate::adapters::all_adapters() {
            assert!(
                source_icon_bitmap(adapter.id()).is_some(),
                "missing icon bitmap for registered adapter {}",
                adapter.id()
            );
        }
    }
}

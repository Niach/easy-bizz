//! The app's look: `theme.json` for the surfaces, the same colours for the
//! native controls underneath (text fields, scrollbars), light and dark.

use std::sync::Arc;

use eui_core::theme::{Mode, ResolvedTheme};
use eui_gpui::chrome::{self, Chrome};
use eui_gpui::paint::color::parse_hex;
use gpui::{App, Hsla, WindowAppearance};
use gpui_component::theme::{Theme, ThemeMode};

const THEME_JSON: &str = include_str!("../theme.json");

/// Inter (text) and JetBrains Mono (ids), registered before the first frame
/// so the theme's families resolve on every machine.
const FONTS: &[&[u8]] = &[
    include_bytes!("../assets/fonts/Inter-Regular.ttf"),
    include_bytes!("../assets/fonts/Inter-Medium.ttf"),
    include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
    include_bytes!("../assets/fonts/Inter-Bold.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Bold.ttf"),
];

/// Light, dark, or whatever the system shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    /// The mode to paint while the window reports `system`.
    pub fn mode(self, system: WindowAppearance) -> Mode {
        match self {
            Appearance::Light => Mode::Light,
            Appearance::Dark => Mode::Dark,
            Appearance::System => match system {
                WindowAppearance::Dark | WindowAppearance::VibrantDark => Mode::Dark,
                WindowAppearance::Light | WindowAppearance::VibrantLight => Mode::Light,
            },
        }
    }
}

/// `theme.json`, resolved. Its problems are bugs of this repository, found
/// by the tests.
pub fn load() -> Result<Arc<ResolvedTheme>, Vec<String>> {
    let json = serde_json::from_str(THEME_JSON).map_err(|e| vec![e.to_string()])?;
    let (theme, issues) = eui_core::themes::theme_or_default(&json);
    if issues.is_empty() {
        Ok(theme)
    } else {
        Err(issues.iter().map(|i| format!("{i:?}")).collect())
    }
}

/// A colour token of `theme`, transparent when the theme has no such token.
pub fn color(theme: &ResolvedTheme, mode: Mode, token: &str) -> Hsla {
    theme
        .modes
        .get(mode)
        .color
        .get(token)
        .and_then(|hex| parse_hex(hex))
        .unwrap_or_else(gpui::transparent_black)
}

pub fn register_fonts(cx: &App) {
    for font in FONTS {
        if let Err(e) = cx.text_system().add_fonts(vec![(*font).into()]) {
            eprintln!("font refused: {e}");
        }
    }
}

/// Paints the native controls in `mode` too.
pub fn apply(theme: &ResolvedTheme, mode: Mode, cx: &mut App) {
    chrome::install(cx, Chrome::from_theme(theme, mode));
    Theme::change(
        match mode {
            Mode::Light => ThemeMode::Light,
            Mode::Dark => ThemeMode::Dark,
        },
        None,
        cx,
    );
    let c = |token| color(theme, mode, token);
    Theme::update(cx, |t| {
        t.font_family = "Inter".into();
        t.colors.background = c("background");
        t.colors.foreground = c("foreground");
        t.colors.popover = c("popover");
        t.colors.popover_foreground = c("popoverForeground");
        t.colors.primary = c("primary");
        t.colors.primary_foreground = c("primaryForeground");
        t.colors.secondary = c("secondary");
        t.colors.secondary_foreground = c("secondaryForeground");
        t.colors.muted = c("muted");
        t.colors.muted_foreground = c("mutedForeground");
        t.colors.accent = c("accent");
        t.colors.accent_foreground = c("accentForeground");
        t.colors.danger = c("destructive");
        t.colors.danger_foreground = c("destructiveForeground");
        t.colors.border = c("border");
        t.colors.input = c("input");
        t.colors.ring = c("ring");
        t.colors.caret = c("primary");
        t.colors.selection = c("primary").opacity(0.25);
        t.colors.scrollbar = gpui::transparent_black();
        t.colors.scrollbar_thumb = c("mutedForeground").opacity(0.35);
        t.colors.scrollbar_thumb_hover = c("mutedForeground").opacity(0.6);
    });
}

#[cfg(test)]
mod tests {
    use gpui::Rgba;

    use super::*;

    fn luminance(c: Hsla) -> f32 {
        let c = Rgba::from(c);
        let linear = |v: f32| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
    }

    fn contrast(a: Hsla, b: Hsla) -> f32 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn every_text_colour_is_readable_in_both_modes() {
        let theme = load().expect("theme.json resolves without issues");
        for mode in [Mode::Light, Mode::Dark] {
            for (text, ground) in [
                ("foreground", "background"),
                ("cardForeground", "card"),
                ("popoverForeground", "popover"),
                ("primaryForeground", "primary"),
                ("secondaryForeground", "secondary"),
                ("accentForeground", "accent"),
                ("destructiveForeground", "destructive"),
                ("successForeground", "success"),
                ("warningForeground", "warning"),
                ("infoForeground", "info"),
                ("mutedForeground", "background"),
                ("mutedForeground", "card"),
                ("mutedForeground", "muted"),
                ("mutedForeground", "accent"),
                ("primary", "accent"),
                ("primary", "card"),
                ("destructive", "card"),
                ("success", "card"),
                ("warning", "card"),
                ("info", "card"),
            ] {
                let ratio = contrast(color(&theme, mode, text), color(&theme, mode, ground));
                assert!(ratio >= 4.5, "{mode:?}: {text} on {ground} is {ratio:.2}:1");
            }
        }
    }

    #[test]
    fn dark_is_its_own_palette() {
        let theme = load().expect("theme.json resolves");
        let ground = |mode| luminance(color(&theme, mode, "background"));
        assert!(ground(Mode::Light) > 0.8);
        assert!(ground(Mode::Dark) < 0.02);
    }

    #[test]
    fn the_system_decides_unless_a_mode_is_chosen() {
        let dark = WindowAppearance::Dark;
        assert_eq!(Appearance::System.mode(dark), Mode::Dark);
        assert_eq!(
            Appearance::System.mode(WindowAppearance::Light),
            Mode::Light
        );
        assert_eq!(Appearance::Light.mode(dark), Mode::Light);
    }
}

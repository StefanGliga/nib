//! Colour themes.
//!
//! The editor background is always the terminal's own default, so nib blends
//! into whatever theme VS Code (or any terminal) uses. Surfaces such as the
//! current-line highlight and the bars are tints mixed from the terminal's
//! real foreground and background when it reports them (OSC 10/11), and
//! accents come from a dark or light palette chosen to match.

use std::str::FromStr;

use ratatui::style::{Color, Modifier, Style};
use syntect::highlighting::{
    self as sh, FontStyle, ScopeSelectors, StyleModifier, ThemeItem, ThemeSettings,
};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    Dark,
    Light,
}

impl Mode {
    pub fn toggled(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Dark => "dusk (dark)",
            Self::Light => "dawn (light)",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    fn mix(self, other: Rgb, t: f32) -> Rgb {
        let m = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        Rgb(m(self.0, other.0), m(self.1, other.1), m(self.2, other.2))
    }

    /// Relative luminance per WCAG, 0 (black) to 1 (white).
    pub fn luminance(self) -> f32 {
        let lin = |c: u8| {
            let c = c as f32 / 255.0;
            if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * lin(self.0) + 0.7152 * lin(self.1) + 0.0722 * lin(self.2)
    }

    fn syntect(self) -> sh::Color {
        sh::Color { r: self.0, g: self.1, b: self.2, a: 0xff }
    }
}

/// The terminal's default colours, when it tells us.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct TerminalColors {
    pub fg: Rgb,
    pub bg: Rgb,
}

impl TerminalColors {
    pub fn mode(self) -> Mode {
        if self.bg.luminance() < self.fg.luminance() { Mode::Dark } else { Mode::Light }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ColorDepth {
    TrueColor,
    Ansi256,
}

/// Nearest entry of the xterm 256-colour palette (6×6×6 cube or grey ramp).
pub fn to_ansi256(c: Rgb) -> u8 {
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let nearest_level = |v: u8| (0..6).min_by_key(|&i| (LEVELS[i] as i32 - v as i32).abs()).unwrap_or(0);
    let (r, g, b) = (nearest_level(c.0), nearest_level(c.1), nearest_level(c.2));
    let cube = Rgb(LEVELS[r], LEVELS[g], LEVELS[b]);
    let avg = (c.0 as u32 + c.1 as u32 + c.2 as u32) / 3;
    let grey_step = ((avg.saturating_sub(8)) / 10).min(23) as u8;
    let grey_value = 8 + 10 * grey_step;
    let grey = Rgb(grey_value, grey_value, grey_value);
    let dist = |a: Rgb| {
        let d = |x: u8, y: u8| (x as i32 - y as i32).pow(2);
        d(a.0, c.0) + d(a.1, c.1) + d(a.2, c.2)
    };
    if dist(grey) < dist(cube) { 232 + grey_step } else { (16 + 36 * r + 6 * g + b) as u8 }
}

struct Palette {
    fg: Rgb,
    bg: Rgb,
    accent: Rgb,
    keyword: Rgb,
    storage: Rgb,
    function: Rgb,
    string: Rgb,
    number: Rgb,
    comment: Rgb,
    kind: Rgb,
    parameter: Rgb,
    tag: Rgb,
    attribute: Rgb,
    escape: Rgb,
    heading: Rgb,
    error: Rgb,
    warning: Rgb,
    success: Rgb,
}

const DUSK: Palette = Palette {
    fg: Rgb(0xd8, 0xdc, 0xe4),
    bg: Rgb(0x1e, 0x1f, 0x24),
    accent: Rgb(0x7a, 0xa2, 0xf7),
    keyword: Rgb(0xd5, 0x8c, 0xf0),
    storage: Rgb(0x5f, 0xc4, 0xe6),
    function: Rgb(0xf0, 0xc6, 0x74),
    string: Rgb(0xa5, 0xd6, 0xa7),
    number: Rgb(0xf7, 0xa0, 0x72),
    comment: Rgb(0x80, 0x8c, 0x99),
    kind: Rgb(0x6f, 0xd6, 0xc0),
    parameter: Rgb(0xe8, 0xb8, 0x8a),
    tag: Rgb(0xff, 0x8a, 0x80),
    attribute: Rgb(0xff, 0xcb, 0x6b),
    escape: Rgb(0xff, 0x9e, 0x64),
    heading: Rgb(0x82, 0xaa, 0xff),
    error: Rgb(0xff, 0x6b, 0x6b),
    warning: Rgb(0xff, 0xcb, 0x6b),
    success: Rgb(0x9e, 0xce, 0x6a),
};

const DAWN: Palette = Palette {
    fg: Rgb(0x24, 0x29, 0x2f),
    bg: Rgb(0xfb, 0xfb, 0xfa),
    accent: Rgb(0x25, 0x63, 0xeb),
    keyword: Rgb(0x9b, 0x30, 0xb8),
    storage: Rgb(0x0b, 0x6f, 0xa4),
    function: Rgb(0xa1, 0x52, 0x00),
    string: Rgb(0x2e, 0x7d, 0x32),
    number: Rgb(0xc2, 0x41, 0x0c),
    comment: Rgb(0x6b, 0x77, 0x85),
    kind: Rgb(0x00, 0x79, 0x6b),
    parameter: Rgb(0x8a, 0x5a, 0x00),
    tag: Rgb(0xc6, 0x28, 0x28),
    attribute: Rgb(0x9a, 0x67, 0x00),
    escape: Rgb(0xd8, 0x43, 0x15),
    heading: Rgb(0x1d, 0x4e, 0xd8),
    error: Rgb(0xc6, 0x28, 0x28),
    warning: Rgb(0xa1, 0x62, 0x07),
    success: Rgb(0x2e, 0x7d, 0x32),
};

/// Styles for every part of the interface.
#[derive(Clone, Debug)]
pub struct Ui {
    pub text: Style,
    pub current_line: Style,
    pub gutter: Style,
    pub gutter_current: Style,
    pub selection: Style,
    pub search_match: Style,
    pub search_current: Style,
    pub bracket: Style,
    pub whitespace: Style,
    pub control_char: Style,
    pub ruler: Style,
    pub scrollbar_track: Style,
    pub scrollbar_thumb: Style,
    pub tabs: Style,
    pub tab_active: Style,
    pub tab_modified: Style,
    pub status: Style,
    pub status_strong: Style,
    pub info: Style,
    pub warning: Style,
    pub error: Style,
    pub bar_key: Style,
    pub bar_label: Style,
    pub panel: Style,
    pub panel_label: Style,
    pub input: Style,
    pub input_error: Style,
    pub toggle_on: Style,
    pub toggle_off: Style,
    pub overlay: Style,
    pub overlay_border: Style,
    pub overlay_selected: Style,
    pub overlay_dim: Style,
    pub overlay_heading: Style,
}

pub struct Theme {
    pub mode: Mode,
    pub ui: Ui,
    pub syntax: sh::Theme,
    depth: ColorDepth,
    default_fg: sh::Color,
}

impl Theme {
    pub fn build(mode: Mode, terminal: Option<TerminalColors>, depth: ColorDepth) -> Self {
        let p = match mode {
            Mode::Dark => &DUSK,
            Mode::Light => &DAWN,
        };
        // Tints are mixed from the terminal's real colours when they match the
        // chosen mode; otherwise from the palette's notional ones.
        let (fg, bg) = match terminal {
            Some(t) if t.mode() == mode => (t.fg, t.bg),
            _ => (p.fg, p.bg),
        };
        let c = |rgb: Rgb| match depth {
            ColorDepth::TrueColor => Color::Rgb(rgb.0, rgb.1, rgb.2),
            ColorDepth::Ansi256 => Color::Indexed(to_ansi256(rgb)),
        };
        // With a foreign-mode palette the terminal background is wrong for our
        // colours, so paint our own.
        let own_bg = terminal.is_some_and(|t| t.mode() != mode) || terminal.is_none() && mode == Mode::Light;
        let base_bg = if own_bg { c(bg) } else { Color::Reset };
        let base_fg = if own_bg { c(fg) } else { Color::Reset };
        let surface1 = c(bg.mix(fg, 0.06));
        let surface2 = c(bg.mix(fg, 0.13));
        let surface3 = c(bg.mix(fg, 0.24));
        let dim = c(bg.mix(fg, 0.45));
        let s = Style::new();
        let text = s.fg(base_fg).bg(base_bg);
        let ui = Ui {
            text,
            current_line: s.bg(surface1),
            gutter: text.fg(dim),
            gutter_current: text.fg(c(fg)).add_modifier(Modifier::BOLD),
            selection: s.bg(c(bg.mix(p.accent, 0.38))),
            search_match: s.bg(c(bg.mix(p.warning, 0.30))),
            search_current: s.bg(c(bg.mix(p.warning, 0.75))).fg(c(bg)),
            bracket: s.bg(surface3).add_modifier(Modifier::BOLD),
            whitespace: s.fg(c(bg.mix(fg, 0.28))),
            control_char: s.fg(c(p.error)).add_modifier(Modifier::BOLD),
            ruler: s.bg(surface1),
            scrollbar_track: text,
            scrollbar_thumb: s.fg(surface3),
            tabs: s.bg(surface2).fg(dim),
            tab_active: text.fg(c(fg)).add_modifier(Modifier::BOLD),
            tab_modified: s.fg(c(p.warning)),
            status: s.bg(surface2).fg(c(fg)),
            status_strong: s.bg(surface2).fg(c(fg)).add_modifier(Modifier::BOLD),
            info: s.bg(surface2).fg(c(p.accent)).add_modifier(Modifier::BOLD),
            warning: s.bg(surface2).fg(c(p.warning)).add_modifier(Modifier::BOLD),
            error: s.bg(c(p.error)).fg(c(bg)).add_modifier(Modifier::BOLD),
            bar_key: s.bg(c(p.accent)).fg(c(bg)).add_modifier(Modifier::BOLD),
            bar_label: text.fg(c(fg)),
            panel: s.bg(surface1).fg(c(fg)),
            panel_label: s.bg(surface1).fg(c(p.accent)).add_modifier(Modifier::BOLD),
            input: s.bg(surface2).fg(c(fg)),
            input_error: s.bg(c(bg.mix(p.error, 0.35))).fg(c(fg)),
            toggle_on: s.bg(c(p.accent)).fg(c(bg)).add_modifier(Modifier::BOLD),
            toggle_off: s.bg(surface2).fg(dim),
            overlay: s.bg(surface1).fg(c(fg)),
            overlay_border: s.bg(surface1).fg(c(p.accent)),
            overlay_selected: s.bg(c(bg.mix(p.accent, 0.38))).fg(c(fg)).add_modifier(Modifier::BOLD),
            overlay_dim: s.bg(surface1).fg(dim),
            overlay_heading: s.bg(surface1).fg(c(p.accent)).add_modifier(Modifier::BOLD),
        };
        let default_fg = fg.syntect();
        Self { mode, ui, syntax: syntax_theme(p, fg, bg), depth, default_fg }
    }

    /// Converts a highlighter style. Text in the theme's default colour uses
    /// the interface's text colour, i.e. normally the terminal's own.
    pub fn syntax_style(&self, st: sh::Style) -> Style {
        let fg = if st.foreground == self.default_fg {
            self.ui.text.fg.unwrap_or(Color::Reset)
        } else {
            let rgb = Rgb(st.foreground.r, st.foreground.g, st.foreground.b);
            match self.depth {
                ColorDepth::TrueColor => Color::Rgb(rgb.0, rgb.1, rgb.2),
                ColorDepth::Ansi256 => Color::Indexed(to_ansi256(rgb)),
            }
        };
        let mut style = Style::new().fg(fg);
        if st.font_style.contains(FontStyle::BOLD) {
            style = style.add_modifier(Modifier::BOLD);
        }
        if st.font_style.contains(FontStyle::ITALIC) {
            style = style.add_modifier(Modifier::ITALIC);
        }
        if st.font_style.contains(FontStyle::UNDERLINE) {
            style = style.add_modifier(Modifier::UNDERLINED);
        }
        style
    }
}

fn syntax_rules(p: &Palette, fg: Rgb) -> Vec<(&'static str, Rgb, FontStyle)> {
    let plain = FontStyle::empty();
    vec![
        ("comment, punctuation.definition.comment", p.comment, FontStyle::ITALIC),
        ("string, punctuation.definition.string", p.string, plain),
        ("constant.character.escape, string.regexp", p.escape, plain),
        ("constant.numeric, constant.language, constant.other, support.constant", p.number, plain),
        ("keyword, keyword.control, keyword.other", p.keyword, plain),
        ("keyword.operator", fg.mix(p.keyword, 0.35), plain),
        ("storage, storage.type, storage.modifier", p.storage, plain),
        ("entity.name.function, support.function, meta.function-call variable.function, variable.function", p.function, plain),
        ("entity.name.type, entity.name.class, entity.name.struct, entity.name.enum, entity.name.trait, entity.name.interface, support.type, support.class, entity.other.inherited-class", p.kind, plain),
        ("variable.parameter, variable.language", p.parameter, plain),
        ("entity.name.tag, meta.tag.sgml", p.tag, plain),
        ("entity.other.attribute-name, support.type.property-name, meta.object-literal.key", p.attribute, plain),
        ("entity.name.section, markup.heading, markup.heading punctuation.definition.heading", p.heading, FontStyle::BOLD),
        ("markup.bold", fg, FontStyle::BOLD),
        ("markup.italic", fg, FontStyle::ITALIC),
        ("markup.raw, markup.inline.raw, markup.raw.block", p.string, plain),
        ("markup.underline.link, string.other.link", p.accent, FontStyle::UNDERLINE),
        ("markup.inserted, meta.diff.header.to-file", p.success, plain),
        ("markup.deleted, meta.diff.header.from-file", p.error, plain),
        ("markup.changed, meta.diff.range", p.warning, plain),
        ("invalid, invalid.illegal", p.error, FontStyle::UNDERLINE),
    ]
}

fn syntax_theme(p: &Palette, fg: Rgb, bg: Rgb) -> sh::Theme {
    let scopes = syntax_rules(p, fg)
        .into_iter()
        .filter_map(|(sel, color, font)| {
            Some(ThemeItem {
                scope: ScopeSelectors::from_str(sel).ok()?,
                style: StyleModifier { foreground: Some(color.syntect()), background: None, font_style: Some(font) },
            })
        })
        .collect();
    sh::Theme {
        name: None,
        author: None,
        settings: ThemeSettings {
            foreground: Some(fg.syntect()),
            background: Some(bg.syntect()),
            ..Default::default()
        },
        scopes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ansi256_maps_palette_colours_to_themselves() {
        assert_eq!(to_ansi256(Rgb(0, 0, 0)), 16);
        assert_eq!(to_ansi256(Rgb(255, 255, 255)), 231);
        assert_eq!(to_ansi256(Rgb(95, 135, 175)), 16 + 36 + 2 * 6 + 3);
        assert_eq!(to_ansi256(Rgb(128, 128, 128)), 244);
    }

    #[test]
    fn terminal_mode_follows_background_brightness() {
        let dark = TerminalColors { fg: Rgb(0xcc, 0xcc, 0xcc), bg: Rgb(0x1e, 0x1e, 0x1e) };
        let light = TerminalColors { fg: Rgb(0x33, 0x33, 0x33), bg: Rgb(0xff, 0xff, 0xff) };
        assert_eq!(dark.mode(), Mode::Dark);
        assert_eq!(light.mode(), Mode::Light);
    }

    #[test]
    fn no_syntax_rule_is_silently_dropped() {
        for (mode, palette) in [(Mode::Dark, &DUSK), (Mode::Light, &DAWN)] {
            let built = Theme::build(mode, None, ColorDepth::TrueColor);
            assert_eq!(built.syntax.scopes.len(), syntax_rules(palette, palette.fg).len());
        }
    }

    #[test]
    fn matching_terminals_keep_their_own_background() {
        let term = TerminalColors { fg: Rgb(0xcc, 0xcc, 0xcc), bg: Rgb(0x1e, 0x1e, 0x1e) };
        let native = Theme::build(Mode::Dark, Some(term), ColorDepth::TrueColor);
        assert_eq!(native.ui.text.bg, Some(Color::Reset));
        let forced = Theme::build(Mode::Light, Some(term), ColorDepth::TrueColor);
        assert_ne!(forced.ui.text.bg, Some(Color::Reset), "a light palette on a dark terminal paints its own background");
    }
}

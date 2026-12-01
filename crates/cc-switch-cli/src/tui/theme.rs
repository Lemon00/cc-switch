use cc_switch_core::AppType;
use ratatui::style::{Color, Modifier, Style};

pub(super) struct Theme {
    pub bg: Color,
    pub fg: Color,
    pub muted: Color,
    pub border: Color,
    pub surface: Color,
    pub accent: Color,
    pub warn: Color,
    pub error: Color,
    pub no_color: bool,
}

impl Theme {
    pub fn for_app(app: &AppType) -> Self {
        let no_color = std::env::var_os("NO_COLOR").is_some();
        let light = std::env::var("COLORFGBG")
            .ok()
            .and_then(|v| v.rsplit(';').next()?.parse::<u8>().ok())
            .is_some_and(|v| v == 7 || v == 15);
        let color = |r, g, b| {
            if no_color {
                Color::Reset
            } else {
                Color::Rgb(r, g, b)
            }
        };
        Self {
            bg: if light {
                color(248, 250, 252)
            } else {
                color(24, 29, 39)
            },
            fg: if light {
                color(24, 29, 39)
            } else {
                color(226, 232, 240)
            },
            muted: if light {
                color(100, 116, 139)
            } else {
                color(148, 163, 184)
            },
            border: if light {
                color(203, 213, 225)
            } else {
                color(60, 73, 94)
            },
            surface: if light {
                color(226, 232, 240)
            } else {
                color(35, 47, 64)
            },
            accent: match (app == &AppType::Codex, light) {
                (true, false) => color(94, 211, 170),
                (true, true) => color(4, 120, 87),
                (false, false) => color(180, 167, 250),
                (false, true) => color(109, 40, 217),
            },
            warn: if light {
                color(146, 124, 8)
            } else {
                color(241, 250, 140)
            },
            error: if light {
                color(190, 36, 36)
            } else {
                color(255, 85, 85)
            },
            no_color,
        }
    }

    pub fn base(&self) -> Style {
        Style::default().fg(self.fg).bg(self.bg)
    }
    pub fn selected(&self, focused: bool) -> Style {
        let style = if self.no_color {
            Style::default().add_modifier(Modifier::REVERSED)
        } else if focused {
            Style::default().fg(self.accent).bg(self.surface)
        } else {
            Style::default().fg(self.fg).bg(self.surface)
        };
        style.add_modifier(Modifier::BOLD)
    }
}

// shared window glass and title bar
use crate::geometry::*;
use crate::graphics::text::weight;
use crate::ui::animation::speed;
use crate::ui::widgets::{icon, GLYPH};
use crate::ui::{id, sub, theme, Ui};

pub const TITLE_HEIGHT: f32 = 44.0;
const CAPTION_BUTTON_WIDTH: f32 = 46.0;

pub struct Chrome {
    pub close: bool,
    pub minimize: bool,
    pub maximize: bool,
}

pub fn chrome(ui: &mut Ui, title: &str, glyph: char, maximized: bool, focused: bool) -> Chrome {
    const UNFOCUSED_ALPHA: f32 = 0.55;
    const BUTTON_COUNT: f32 = 3.0;
    const TITLE_GAP: f32 = 12.0;
    const PRESS_DARKEN: f32 = 0.15;
    const BUTTON_GLYPH: f32 = 10.0;
    let theme = ui.theme;
    let bounds = ui.painter.bounds();
    let radius = if maximized { 0.0 } else { theme::WINDOW_RADIUS };
    ui.painter.window_glass(bounds, radius, &theme.pane);
    let bar = rect(bounds.x0, bounds.y0, bounds.x1, bounds.y0 + TITLE_HEIGHT);
    ui.caption(bar);
    let dim = ui.spring(id("focus"), 0, if focused { 1.0 } else { UNFOCUSED_ALPHA }, speed::SMOOTH);
    ui.painter.icon(
        glyph,
        point(bounds.x0 + theme::EDGE + GLYPH * 0.5, bar.center().y),
        GLYPH,
        theme.accent.alpha(dim),
    );
    let text_x = bounds.x0 + theme::EDGE + theme::LABEL_X;
    ui.painter.text(
        title,
        rect(text_x, bar.y0, bounds.x1 - BUTTON_COUNT * CAPTION_BUTTON_WIDTH - TITLE_GAP, bar.y1),
        &theme::CAPTION.weight(weight::SEMIBOLD),
        theme.text.alpha(dim),
    );

    let close_rect = rect(bounds.x1 - CAPTION_BUTTON_WIDTH, bar.y0, bounds.x1, bar.y1);
    let maximize_rect = close_rect.offset(point(-CAPTION_BUTTON_WIDTH, 0.0));
    let minimize_rect = maximize_rect.offset(point(-CAPTION_BUTTON_WIDTH, 0.0));
    let mut out = Chrome { close: false, minimize: false, maximize: false };
    let maximize_glyph = if maximized { icon::RESTORE } else { icon::MAXIMIZE };
    for (button, glyph, which) in
        [(minimize_rect, icon::MINIMIZE, 0), (maximize_rect, maximize_glyph, 1), (close_rect, icon::CHROME_CLOSE, 2)]
    {
        let response = ui.interact(sub(id("caption"), which), button);
        let hover = ui.hover_amount(&response);
        let press = ui.press_amount(&response);
        if which == 2 {
            let fill = hex(0xC42B1C).alpha(hover * (1.0 - PRESS_DARKEN * press));
            ui.push_clip(button);
            ui.painter.shape(
                rect(button.x0 - radius, button.y0, button.x1, button.y1 + radius),
                radius,
                fill,
                None,
                None,
                1.0,
            );
            ui.pop_clip();
        } else {
            ui.painter.shape(button, 0.0, theme.fill_hover.alpha(hover).lerp(theme.fill_press, press), None, None, 1.0);
        }
        let color = if which == 2 && hover > 0.5 { Color::WHITE } else { theme.text.alpha(dim) };
        ui.painter.icon(glyph, button.center(), BUTTON_GLYPH, color);
        if response.clicked {
            match which {
                0 => out.minimize = true,
                1 => out.maximize = true,
                _ => out.close = true,
            }
        }
    }
    out
}

pub fn body(ui: &Ui) -> Rect {
    let bounds = ui.painter.bounds();
    rect(bounds.x0, bounds.y0 + TITLE_HEIGHT, bounds.x1, bounds.y1)
}

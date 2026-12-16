// the history window
use std::time::{Duration, Instant};

use windows::Win32::Foundation::RECT;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::app::{Command, Context, HistoryAction, Thumbnail};
use crate::frame;
use crate::geometry::*;
use crate::graphics::painter::{ImageOptions, Shadow};
use crate::system::{human_size, LocalTime};
use crate::ui::animation::{speed, VISIBLE};
use crate::ui::widgets::{self, icon, FieldOptions, Kind, MenuItem};
use crate::ui::{id, spring_slot, theme, Cursor, Id, Ui};
use crate::window::{Event, Style, Window, WindowOptions};

const CARD_WIDTH: f32 = 232.0;
const THUMBNAIL_HEIGHT: f32 = 136.0;
const GAP: f32 = 16.0;
const PADDING: f32 = theme::EDGE;
const CARD_PADDING: f32 = 8.0;
const DETAILS_HEIGHT: f32 = CARD_PADDING + theme::BODY_LINE + theme::CAPTION_LINE + CARD_PADDING;

pub struct Gallery {
    pub window: Window,
    query: String,
    selected: Vec<String>,
    menu_for: Option<(String, Point)>,
    confirm_clear: Option<Instant>,
}

impl Gallery {
    pub fn new(context: &Context, bounds: RECT) -> Option<Gallery> {
        const MIN_WIDTH: f32 = 520.0;
        const MIN_HEIGHT: f32 = 380.0;
        let options = WindowOptions {
            title: "RustSnip history".into(),
            style: Style::Frame,
            rect: bounds,
            topmost: false,
            min_dips: (MIN_WIDTH, MIN_HEIGHT),
            exclude_from_capture: true,
        };
        let mut window = Window::new(options).ok()?;
        window.frozen_backdrop = !context.settings.glass_live;
        Some(Gallery { window, query: String::new(), selected: Vec::new(), menu_for: None, confirm_clear: None })
    }

    pub fn handle(&mut self, event: &Event) {
        self.window.handle(event);
    }

    pub fn render(&mut self, context: &mut Context) {
        let theme = context.theme.clone();
        let every = context.settings.glass_refresh();
        if !self.window.moving {
            self.window.refresh_backdrop(false, every);
        }
        let maximized = self.window.maximized();
        let focused = self.window.input.focused;
        let mut chrome_out = None;
        let (query, selected, menu_for, confirm) =
            (&mut self.query, &mut self.selected, &mut self.menu_for, &mut self.confirm_clear);
        self.window.frame(&theme, |ui| {
            let chrome = frame::chrome(ui, "History", icon::HISTORY, maximized, focused);
            draw(ui, context, query, selected, menu_for, confirm);
            chrome_out = Some(chrome);
        });
        if let Some(chrome) = chrome_out {
            if chrome.close {
                context.commands.push(Command::CloseHistory);
            }
            if chrome.minimize {
                self.window.minimize();
            }
            if chrome.maximize {
                self.window.toggle_maximize();
            }
        }
    }
}

fn day_groups<'a>(
    entries: impl Iterator<Item = &'a crate::history::Entry>,
) -> Vec<(String, Vec<&'a crate::history::Entry>)> {
    let today = LocalTime::now();
    let mut groups: Vec<(String, Vec<&crate::history::Entry>)> = Vec::new();
    for entry in entries {
        let label = entry.local().day_label(&today);
        match groups.last_mut() {
            Some((group_label, list)) if *group_label == label => list.push(entry),
            _ => groups.push((label, vec![entry])),
        }
    }
    groups
}

fn draw(
    ui: &mut Ui,
    context: &mut Context,
    query: &mut String,
    selected: &mut Vec<String>,
    menu_for: &mut Option<(String, Point)>,
    confirm: &mut Option<Instant>,
) {
    const TOP_GAP: f32 = 4.0;
    const GRID_GAP: f32 = 12.0;
    const THUMBNAIL_MIN_SCALE: f32 = 0.9;
    const THUMBNAIL_MAX_SCALE: f32 = 1.3;
    const GRID_TOP: f32 = 20.0;
    const HEADING_GAP: f32 = 12.0;
    const GROUP_GAP: f32 = 28.0;
    const DRAW_MARGIN: f32 = 200.0;
    let theme = ui.theme;
    let body = frame::body(ui);
    let top = rect_at(body.x0 + PADDING, body.y0 + TOP_GAP, body.width() - 2.0 * PADDING, theme::CONTROL_HEIGHT);
    let total = context.history.entries.len();
    top_bar(ui, context, top, total, query, selected, confirm);

    let area = rect(body.x0, top.y1 + GRID_GAP, body.x1, body.y1);
    ui.painter.fill(area, theme.content_wash);
    let filtered: Vec<crate::history::Entry> =
        context.history.entries.iter().filter(|entry| entry.matches(query)).cloned().collect();
    if filtered.is_empty() {
        empty_state(ui, context, area, total);
        return;
    }
    let groups = day_groups(filtered.iter());
    selection_keys(ui, context, selected, &filtered);

    let inner_width = area.width() - 2.0 * PADDING;
    let columns = (((inner_width + GAP) / (CARD_WIDTH + GAP)).floor() as usize).max(1);
    let card_width = (inner_width - GAP * (columns as f32 - 1.0)) / columns as f32;
    let thumbnail_height =
        (THUMBNAIL_HEIGHT * (card_width / CARD_WIDTH).clamp(THUMBNAIL_MIN_SCALE, THUMBNAIL_MAX_SCALE)).round();
    let card_height = CARD_PADDING + thumbnail_height + DETAILS_HEIGHT;
    let mut picked: Option<(String, HistoryAction)> = None;
    let mut clicked: Option<(String, bool)> = None;
    let mut context_menu: Option<(String, Rect)> = None;
    let selected_now = selected.clone();

    widgets::scroll_area(ui, id("grid"), area, |ui, y0| {
        let mut y = y0 + GRID_TOP;
        let view = ui.clip();
        for (label, list) in &groups {
            let head = rect_at(area.x0 + PADDING, y, inner_width, theme::SUBTITLE_LINE);
            ui.painter.text(label, head, &theme::SUBTITLE, theme.text);
            let count = if list.len() == 1 { "1 snip".to_string() } else { format!("{} snips", list.len()) };
            ui.painter.text(&count, head, &theme::CAPTION.right(), theme.text3);
            y += theme::SUBTITLE_LINE + HEADING_GAP;
            for (i, entry) in list.iter().enumerate() {
                let column = i % columns;
                let row_y = y + (i / columns) as f32 * (card_height + GAP);
                let cell =
                    rect_at(area.x0 + PADDING + column as f32 * (card_width + GAP), row_y, card_width, card_height);
                if cell.y1 < view.y0 - DRAW_MARGIN || cell.y0 > view.y1 + DRAW_MARGIN {
                    continue;
                }
                let is_selected = selected_now.contains(&entry.id);
                if let Some(action) =
                    card(ui, context, entry, cell, thumbnail_height, is_selected, &mut clicked, &mut context_menu)
                {
                    picked = Some((entry.id.clone(), action));
                }
            }
            let rows = list.len().div_ceil(columns);
            y += rows as f32 * (card_height + GAP) - GAP + GROUP_GAP;
        }
        y - y0
    });

    if let Some((entry_id, ctrl)) = clicked {
        click_card(selected, entry_id, ctrl);
    }
    if let Some((entry_id, action)) = picked {
        act_on(context, selected, entry_id, action);
    }
    card_menu(ui, context, selected, menu_for, context_menu);
}

fn top_bar(
    ui: &mut Ui,
    context: &mut Context,
    top: Rect,
    total: usize,
    query: &mut String,
    selected: &mut Vec<String>,
    confirm: &mut Option<Instant>,
) {
    const SEARCH_SHARE: f32 = 0.45;
    const SEARCH_MIN_WIDTH: f32 = 200.0;
    const SEARCH_MAX_WIDTH: f32 = 360.0;
    const CONFIRM_SECONDS: u64 = 4;
    const LABEL_ROOM: f32 = 56.0;
    const BUTTON_GAP: f32 = 8.0;
    const STATS_GAP_LEFT: f32 = 16.0;
    const STATS_GAP_RIGHT: f32 = 12.0;
    let theme = ui.theme;
    let search =
        rect_at(top.x0, top.y0, (top.width() * SEARCH_SHARE).clamp(SEARCH_MIN_WIDTH, SEARCH_MAX_WIDTH), top.height());
    let options = FieldOptions {
        placeholder: "Search by app, title, text or date",
        glyph: Some(icon::SEARCH),
        clear_button: true,
        ..Default::default()
    };
    widgets::text_field(ui, id("search"), search, query, &options);
    if ui.input.ctrl_key(b'F') {
        ui.take_focus(id("search"));
    }

    let clear_id = id("clear");
    let armed = confirm.is_some_and(|asked| asked.elapsed() < Duration::from_secs(CONFIRM_SECONDS));
    let clear_label = if armed { "Click again to clear" } else { "Clear all" };
    let clear_width = ui.text_size(clear_label, &theme::BODY).x + LABEL_ROOM;
    let clear_area = rect(top.x1 - clear_width, top.y0, top.x1, top.y1);
    if total > 0
        && widgets::button(
            ui,
            clear_id,
            clear_area,
            clear_label,
            Some(icon::DELETE),
            if armed { Kind::Danger } else { Kind::Standard },
        )
        .clicked
    {
        if armed {
            context.commands.push(Command::ClearHistory);
            *confirm = None;
            selected.clear();
        } else {
            *confirm = Some(Instant::now());
            ui.wake_in(Duration::from_secs(CONFIRM_SECONDS));
        }
    }
    let folder_area = rect(clear_area.x0 - BUTTON_GAP - top.height(), top.y0, clear_area.x0 - BUTTON_GAP, top.y1);
    if widgets::icon_button(ui, id("folder"), folder_area, icon::FOLDER, "Open the history folder").clicked {
        context.commands.push(Command::OpenFile(context.history.folder.clone()));
    }
    let stats = format!("{} snips{}{}", total, theme::DOT, human_size(context.history.total_bytes()));
    ui.painter.text(
        &stats,
        rect(search.x1 + STATS_GAP_LEFT, top.y0, folder_area.x0 - STATS_GAP_RIGHT, top.y1),
        &theme::CAPTION.right(),
        theme.text2,
    );
}

fn empty_state(ui: &mut Ui, context: &Context, area: Rect, total: usize) {
    const ICON_RISE: f32 = 40.0;
    const ICON_SIZE: f32 = 48.0;
    const LINE_GAP: f32 = 4.0;
    let theme = ui.theme;
    let center = area.center();
    ui.painter.icon(
        if total == 0 { icon::CLIPPING } else { icon::SEARCH },
        point(center.x, center.y - ICON_RISE),
        ICON_SIZE,
        theme.text3,
    );
    let (title, sub_text) = if total == 0 {
        ("No snips yet", format!("Press {} to take one", context.settings.key_snip.label()))
    } else {
        ("Nothing matches", "Try another word, an app name or a day".to_string())
    };
    ui.painter.text(
        title,
        rect_at(area.x0, center.y, area.width(), theme::SUBTITLE_LINE),
        &theme::SUBTITLE.center(),
        theme.text,
    );
    ui.painter.text(
        &sub_text,
        rect_at(area.x0, center.y + theme::SUBTITLE_LINE + LINE_GAP, area.width(), theme::BODY_LINE),
        &theme::BODY.center(),
        theme.text2,
    );
}

fn selection_keys(ui: &Ui, context: &mut Context, selected: &mut Vec<String>, shown: &[crate::history::Entry]) {
    let mut key_action: Option<HistoryAction> = None;
    if !ui.has_focus(id("search")) {
        for key in &ui.input.keys {
            match VIRTUAL_KEY(key.virtual_key) {
                VK_DELETE => key_action = Some(HistoryAction::Delete),
                VK_RETURN => key_action = Some(HistoryAction::Edit),
                VK_ESCAPE => selected.clear(),
                _ if key.modifiers.ctrl && key.virtual_key == b'C' as u16 => key_action = Some(HistoryAction::Copy),
                _ if key.modifiers.ctrl && key.virtual_key == b'A' as u16 => {
                    *selected = shown.iter().map(|entry| entry.id.clone()).collect()
                }
                _ => {}
            }
        }
    }
    if let Some(action) = key_action {
        if !selected.is_empty() {
            if action == HistoryAction::Delete {
                context.commands.push(Command::Delete(selected.clone()));
                selected.clear();
            } else if let Some(first) = selected.first() {
                context.commands.push(Command::History { id: first.clone(), action });
            }
        }
    }
}

fn click_card(selected: &mut Vec<String>, entry_id: String, ctrl: bool) {
    if ctrl {
        if let Some(index) = selected.iter().position(|selected_id| *selected_id == entry_id) {
            selected.remove(index);
        } else {
            selected.push(entry_id);
        }
    } else {
        *selected = vec![entry_id];
    }
}

fn act_on(context: &mut Context, selected: &mut Vec<String>, entry_id: String, action: HistoryAction) {
    if action == HistoryAction::Delete {
        selected.retain(|selected_id| *selected_id != entry_id);
        context.commands.push(Command::Delete(vec![entry_id]));
    } else {
        context.commands.push(Command::History { id: entry_id, action });
    }
}

fn card_menu(
    ui: &mut Ui,
    context: &mut Context,
    selected: &mut Vec<String>,
    menu_for: &mut Option<(String, Point)>,
    context_menu: Option<(String, Rect)>,
) {
    const MENU_WIDTH: f32 = 220.0;
    let menu_id = id("card-menu");
    if let Some((entry_id, _)) = context_menu {
        *menu_for = Some((entry_id, ui.mouse()));
        widgets::open_menu(ui, menu_id);
    }
    if let Some(picked) = ui.take_pick(menu_id) {
        if let Some((entry_id, _)) = menu_for.take() {
            let actions = [
                HistoryAction::Copy,
                HistoryAction::Edit,
                HistoryAction::Pin,
                HistoryAction::Text,
                HistoryAction::SaveAs,
                HistoryAction::ShowFile,
                HistoryAction::Delete,
            ];
            act_on(context, selected, entry_id, actions[picked.min(actions.len() - 1)]);
        }
    }
    if let Some((_, at)) = menu_for {
        let items = vec![
            MenuItem::new("Copy").glyph(icon::COPY).hint("Ctrl+C"),
            MenuItem::new("Edit").glyph(icon::EDIT).hint("Enter"),
            MenuItem::new("Pin to screen").glyph(icon::PIN),
            MenuItem::new("Copy text").glyph(icon::TEXT),
            MenuItem::new("Save as").glyph(icon::SAVE_AS),
            MenuItem::new("Show in folder").glyph(icon::FOLDER),
            MenuItem::new("Delete").glyph(icon::DELETE).hint("Del").danger().separator(),
        ];
        widgets::menu(ui, menu_id, Rect::centered(*at, 0.0, 0.0), MENU_WIDTH, items);
    }
}

#[allow(clippy::too_many_arguments)]
fn card(
    ui: &mut Ui,
    context: &mut Context,
    entry: &crate::history::Entry,
    bounds: Rect,
    thumbnail_height: f32,
    is_selected: bool,
    clicked: &mut Option<(String, bool)>,
    context_menu: &mut Option<(String, Rect)>,
) -> Option<HistoryAction> {
    const RADIUS: f32 = 8.0;
    const SHADOW_OPACITY: f32 = 0.25;
    const SHADOW_OFFSET: f32 = 6.0;
    const SHADOW_SOFTNESS: f32 = 18.0;
    const TOOLS_INSET: f32 = 6.0;
    let theme = ui.theme;
    let card_id = id(("card", &entry.id));
    let response = ui.interact(card_id, bounds);
    let hover = ui.hover_amount(&response);
    let selection_shown = ui.spring(card_id, spring_slot::SELECTED, if is_selected { 1.0 } else { 0.0 }, speed::QUICK);
    let lift = -2.0 * hover;
    let card = bounds.offset(point(0.0, lift));
    ui.painter.shape(
        card,
        RADIUS,
        theme.fill.lerp(theme.fill_hover, hover),
        Some((1.0, theme.divider)),
        Some(Shadow::new(SHADOW_OPACITY * hover, SHADOW_OFFSET, SHADOW_SOFTNESS)),
        1.0,
    );
    let thumbnail_area =
        rect_at(card.x0 + CARD_PADDING, card.y0 + CARD_PADDING, card.width() - 2.0 * CARD_PADDING, thumbnail_height);
    card_thumbnail(ui, context, entry, card_id, thumbnail_area);
    card_details(ui, entry, thumbnail_area);
    if selection_shown > VISIBLE {
        ui.painter.shape(
            card.grow(1.0),
            RADIUS + 1.0,
            Color::TRANSPARENT,
            Some((2.0, theme.accent.alpha(selection_shown))),
            None,
            1.0,
        );
    }

    let mut action = None;
    let tools_shown = ui.spring(
        card_id,
        spring_slot::TOOLS,
        if response.hovered || ui.mouse_in(card) { 1.0 } else { 0.0 },
        speed::QUICK,
    );
    if tools_shown > VISIBLE {
        let acts = [HistoryAction::Copy, HistoryAction::Edit, HistoryAction::Pin, HistoryAction::Delete];
        let buttons = [
            (icon::COPY, "Copy", None),
            (icon::EDIT, "Edit", None),
            (icon::PIN, "Pin", None),
            (icon::DELETE, "Delete", Some(theme.danger)),
        ];
        let corner = point(thumbnail_area.x1 - TOOLS_INSET, thumbnail_area.y0 + TOOLS_INSET);
        if let Some(button) = widgets::button_pill(ui, card_id, corner, &buttons, tools_shown) {
            action = Some(acts[button]);
        }
    }
    if response.hovered {
        ui.set_cursor(Cursor::Hand);
    }
    if response.double_clicked {
        action = Some(HistoryAction::Edit);
    } else if response.clicked && action.is_none() {
        *clicked = Some((entry.id.clone(), ui.input.modifiers.ctrl));
    }
    if response.right_clicked {
        *context_menu = Some((entry.id.clone(), card));
        *clicked = Some((entry.id.clone(), false));
    }
    action
}

fn card_thumbnail(
    ui: &mut Ui,
    context: &mut Context,
    entry: &crate::history::Entry,
    card_id: Id,
    thumbnail_area: Rect,
) {
    const THUMBNAIL_RADIUS: f32 = 4.0;
    const BACKING_ALPHA_DARK: f32 = 0.25;
    const BACKING_ALPHA_LIGHT: f32 = 0.05;
    const SHIMMERS_PER_SECOND: f32 = 1.6;
    const SHIMMER_WIDTH: f32 = 80.0;
    const SHIMMER_OPACITY: f32 = 0.6;
    const MISSING_ICON_SIZE: f32 = 28.0;
    let theme = ui.theme;
    ui.painter.shape(
        thumbnail_area,
        THUMBNAIL_RADIUS,
        if theme.dark { rgba(0.0, 0.0, 0.0, BACKING_ALPHA_DARK) } else { rgba(0.0, 0.0, 0.0, BACKING_ALPHA_LIGHT) },
        None,
        None,
        1.0,
    );
    match context.thumbnail(&entry.id) {
        Thumbnail::Ready(texture) => {
            let aspect = texture.width as f32 / texture.height.max(1) as f32;
            let (mut fit_width, mut fit_height) = (thumbnail_area.width(), thumbnail_area.width() / aspect);
            if fit_height > thumbnail_area.height() {
                fit_height = thumbnail_area.height();
                fit_width = fit_height * aspect;
            }
            let picture = Rect::centered(thumbnail_area.center(), fit_width, fit_height);
            let appear = ui.spring_from(card_id, spring_slot::APPEAR, 0.0, 1.0, speed::SMOOTH);
            ui.painter.image(
                &texture,
                picture,
                rect(0.0, 0.0, texture.width as f32, texture.height as f32),
                &ImageOptions { radius: THUMBNAIL_RADIUS, opacity: appear, ..Default::default() },
            );
        }
        Thumbnail::Loading => {
            let phase = (crate::app::uptime() * SHIMMERS_PER_SECOND).fract();
            let x = lerp(thumbnail_area.x0 - SHIMMER_WIDTH, thumbnail_area.x1, phase);
            ui.push_clip(thumbnail_area);
            ui.painter.shape(
                rect_at(x, thumbnail_area.y0, SHIMMER_WIDTH, thumbnail_area.height()),
                0.0,
                theme.fill_hover,
                None,
                None,
                SHIMMER_OPACITY,
            );
            ui.pop_clip();
            ui.animate();
        }
        Thumbnail::Missing => {
            ui.painter.icon(icon::PICTURE, thumbnail_area.center(), MISSING_ICON_SIZE, theme.text3);
        }
    }
}

fn card_details(ui: &mut Ui, entry: &crate::history::Entry, thumbnail_area: Rect) {
    let theme = ui.theme;
    let time = entry.local();
    let meta_y = thumbnail_area.y1 + CARD_PADDING;
    let app = entry.app.trim_end_matches(".exe");
    let line1 = if app.is_empty() { time.clock() } else { format!("{}{}{}", time.clock(), theme::DOT, app) };
    ui.painter.text(
        &line1,
        rect_at(thumbnail_area.x0, meta_y, thumbnail_area.width(), theme::BODY_LINE),
        &theme::BODY,
        theme.text,
    );
    let size = format!("{} \u{00D7} {}", entry.width, entry.height);
    let title = if entry.title.is_empty() { size.clone() } else { entry.title.clone() };
    ui.painter.text(
        &title,
        rect_at(thumbnail_area.x0, meta_y + theme::BODY_LINE, thumbnail_area.width(), theme::CAPTION_LINE),
        &theme::CAPTION,
        theme.text2,
    );
}

#![windows_subsystem = "windows"]

mod lrc;

use eframe::egui::{
    self, Align, Color32, FontData, FontDefinitions, FontFamily, Layout, RichText, Sense, Vec2,
    ViewportCommand,
};
use lrc::{line_index_at, line_progress, parse_lrc, LyricLine};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tiny_http::{Header, Response, Server, StatusCode};
use url::Url;

const SCOPES: &str = "user-read-currently-playing user-read-playback-state";
const PORT: u16 = 8787;
const REDIRECT_URI: &str = "http://127.0.0.1:8787/redirect";
const SETTINGS_MIN_WIDTH: f32 = 420.0;
const SETTINGS_MIN_HEIGHT: f32 = 280.0;
const LYRIC_OUTLINE_PX: f32 = 1.25;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Tokens {
    access_token: String,
    refresh_token: String,
    expires_at: u64,
    #[serde(default)]
    scope: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Config {
    opacity: f32,
    #[serde(alias = "line_count")]
    line_count: u8,
    #[serde(default = "default_text_color")]
    text_color: [u8; 3],
    #[serde(default)]
    text_bold: bool,
    width: f32,
    height: f32,
    x: Option<f32>,
    y: Option<f32>,
}

fn default_text_color() -> [u8; 3] {
    [29, 29, 31]
}

impl Default for Config {
    fn default() -> Self {
        Self {
            opacity: 0.78,
            line_count: 5,
            text_color: default_text_color(),
            text_bold: false,
            width: 820.0,
            height: 460.0,
            x: None,
            y: None,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Track {
    id: String,
    title: String,
    artist: String,
    album: String,
    duration_ms: u64,
}

#[derive(Clone, Debug)]
struct Playback {
    authenticated: bool,
    session_saved: bool,
    playing: bool,
    progress_ms: u64,
    fetched_at: Instant,
    track: Option<Track>,
    error: Option<String>,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            authenticated: false,
            session_saved: false,
            playing: false,
            progress_ms: 0,
            fetched_at: Instant::now(),
            track: None,
            error: None,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Lyrics {
    lines: Vec<LyricLine>,
    plain: String,
    instrumental: bool,
    error: Option<String>,
}

#[derive(Clone, Debug)]
struct LyricOption {
    id: i64,
    duration: u64,
    label: String,
    lyrics: Lyrics,
}

struct Shared {
    tokens: Option<Tokens>,
    pending: HashMap<String, (String, Instant)>,
    playback: Playback,
    lyrics: Lyrics,
    lyrics_track: Option<String>,
    lyric_options: Vec<LyricOption>,
    lyric_choice: usize,
    banner: Option<String>,
    login_url: Option<String>,
}

#[derive(Clone, Copy, Debug)]
struct WindowBounds {
    width: f32,
    height: f32,
    x: Option<f32>,
    y: Option<f32>,
}

struct OverlayApp {
    shared: Arc<Mutex<Shared>>,
    config: Config,
    settings_open: bool,
    settings_saved_bounds: Option<WindowBounds>,
    settings_enlarged: bool,
    restoring_settings_bounds: bool,
    data_dir: PathBuf,
    last_poll: Instant,
    started_at: Instant,
    lyric_track: Option<String>,
    lyric_index: usize,
    lyric_from: usize,
    lyric_transition: Instant,
    mouse_passthrough: bool,
}

fn main() {
    let data_dir = data_dir();
    let _ = fs::create_dir_all(&data_dir);
    seed_env(&data_dir);

    let shared = Arc::new(Mutex::new(Shared {
        tokens: read_tokens(&data_dir),
        pending: HashMap::new(),
        playback: Playback::default(),
        lyrics: Lyrics::default(),
        lyrics_track: None,
        lyric_options: Vec::new(),
        lyric_choice: 0,
        banner: None,
        login_url: None,
    }));

    start_oauth_server(shared.clone(), data_dir.clone());

    let config = read_config(&data_dir);
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Spotify Overlay")
        .with_inner_size([config.width, config.height])
        .with_min_inner_size([360.0, 180.0])
        .with_decorations(false)
        .with_transparent(true)
        .with_always_on_top()
        .with_resizable(true);
    if let (Some(x), Some(y)) = (config.x, config.y) {
        viewport = viewport.with_position([x, y]);
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    let app_shared = shared.clone();
    let app_dir = data_dir.clone();
    let _ = eframe::run_native(
        "Spotify Overlay",
        options,
        Box::new(move |cc| {
            install_fonts(&cc.egui_ctx);
            apply_crystal_style(&cc.egui_ctx);
            Ok(Box::new(OverlayApp {
                shared: app_shared,
                config,
                settings_open: false,
                settings_saved_bounds: None,
                settings_enlarged: false,
                restoring_settings_bounds: false,
                data_dir: app_dir,
                last_poll: Instant::now() - Duration::from_secs(2),
                started_at: Instant::now(),
                lyric_track: None,
                lyric_index: 0,
                lyric_from: 0,
                lyric_transition: Instant::now(),
                mouse_passthrough: false,
            }))
        }),
    );
}

impl eframe::App for OverlayApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let playing = self
            .shared
            .lock()
            .ok()
            .map(|state| state.playback.playing)
            .unwrap_or(false);
        if playing || self.lyric_transition.elapsed() < Duration::from_millis(360) {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        self.poll_if_needed();
        self.finish_settings_restore(ctx);
        self.persist_bounds(ctx);
        self.update_mouse_passthrough(ctx);
        keep_above_taskbar();

        if let Some(url) = self.shared.lock().ok().and_then(|mut s| s.login_url.take()) {
            let _ = open_browser(&url);
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                self.draw(ui, ctx);
            });
    }
}

impl OverlayApp {
    fn poll_if_needed(&mut self) {
        if self.last_poll.elapsed() < Duration::from_millis(1500) {
            return;
        }
        self.last_poll = Instant::now();
        let shared = self.shared.clone();
        let data_dir = self.data_dir.clone();
        thread::spawn(move || poll_once(&shared, &data_dir));
    }

    fn persist_bounds(&mut self, ctx: &egui::Context) {
        if self.started_at.elapsed() < Duration::from_millis(800) {
            return;
        }
        if self.settings_open || self.settings_enlarged || self.restoring_settings_bounds {
            return;
        }
        if let Some(rect) = ctx.input(|i| i.viewport().inner_rect.or(i.viewport().outer_rect)) {
            let width = rect.width();
            let height = rect.height();
            let moved = self.config.x.map(|x| (x - rect.min.x).abs() > 1.0).unwrap_or(true)
                || self.config.y.map(|y| (y - rect.min.y).abs() > 1.0).unwrap_or(true);
            if (width - self.config.width).abs() > 1.0 || (height - self.config.height).abs() > 1.0 || moved {
                self.config.width = width;
                self.config.height = height;
                self.config.x = Some(rect.min.x);
                self.config.y = Some(rect.min.y);
                write_config(&self.data_dir, &self.config);
            }
        }
    }

    fn update_mouse_passthrough(&mut self, ctx: &egui::Context) {
        let over_window = cursor_over_window(ctx);
        let over_controls = over_window && self.cursor_over_controls(ctx);
        let holding = left_mouse_down() && !self.mouse_passthrough;
        let passthrough = over_window && !over_controls && !holding;
        if passthrough != self.mouse_passthrough {
            ctx.send_viewport_cmd(ViewportCommand::MousePassthrough(passthrough));
            self.mouse_passthrough = passthrough;
        }
    }

    fn cursor_over_controls(&self, ctx: &egui::Context) -> bool {
        if self.settings_open {
            return true;
        }
        let lyrics_ready = self.shared.lock().ok().map(|state| {
            state.playback.authenticated
                || state.tokens.as_ref().map(|tokens| !tokens.refresh_token.is_empty()).unwrap_or(false)
        }).unwrap_or(false);
        if !lyrics_ready {
            return true;
        }
        if egui::Popup::is_any_open(ctx) {
            return true;
        }
        let Some(local) = cursor_local_pos(ctx) else {
            return false;
        };
        let size = ctx
            .input(|i| i.viewport().inner_rect.or(i.viewport().outer_rect))
            .map(|rect| rect.size())
            .unwrap_or(Vec2::ZERO);
        let chrome_bottom = 60.0;
        let edge = 8.0;
        local.y <= chrome_bottom
            || local.x <= edge
            || local.y <= edge
            || local.x >= size.x - edge
            || local.y >= size.y - edge
            || (local.x >= size.x - 22.0 && local.y >= size.y - 22.0)
    }

    fn draw(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let opacity = if self.settings_open {
            1.0
        } else {
            self.config.opacity.clamp(0.0, 1.0)
        };
        let pointer_over = cursor_over_window(ctx);
        let fill = Color32::from_rgba_unmultiplied(248, 248, 250, (255.0 * opacity) as u8);
        let stroke = Color32::from_rgba_unmultiplied(255, 255, 255, (220.0 * opacity.max(0.15)) as u8);
        let frame = egui::Frame::NONE
            .fill(fill)
            .stroke(egui::Stroke::new(1.0_f32, stroke))
            .corner_radius(22.0)
            .inner_margin(16.0);

        frame.show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            self.draw_chrome(ui, ctx, pointer_over || self.settings_open);
            let snapshot = self.shared.lock().ok().map(|s| {
                (
                    s.playback.clone(),
                    s.lyrics.clone(),
                    s.banner.clone(),
                    s.tokens.as_ref().map(|t| !t.refresh_token.is_empty()).unwrap_or(false),
                )
            });
            let Some((playback, lyrics, banner, session_saved)) = snapshot else {
                return;
            };
            if let Some(message) = banner {
                ui.colored_label(Color32::from_rgb(143, 29, 22), message);
            }
            if self.settings_open {
                self.draw_settings(ui, ctx);
            } else if playback.authenticated || session_saved {
                self.draw_lyrics(ui, &playback, &lyrics);
            } else {
                self.draw_gate(ui);
            }
        });

        if pointer_over {
            self.draw_hover_border(ui);
        }
        self.draw_resize_edges(ui, ctx);
    }

    fn draw_hover_border(&self, ui: &egui::Ui) {
        let rect = ui.max_rect();
        let opposite = opposite_color(self.text_color());
        ui.painter().rect_stroke(
            rect.shrink(1.2),
            22.0,
            egui::Stroke::new(2.6_f32, Color32::from_rgba_unmultiplied(opposite.r(), opposite.g(), opposite.b(), 240)),
            egui::StrokeKind::Inside,
        );
    }

    fn draw_chrome(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, visible: bool) {
        let bar_height = 34.0;
        let bar = egui::Rect::from_min_size(ui.cursor().min, Vec2::new(ui.available_width(), bar_height));
        ui.allocate_rect(bar, Sense::hover());
        if !visible {
            ui.add_space(10.0);
            return;
        }
        ui.painter().rect(
            bar,
            16.0,
            Color32::from_rgba_unmultiplied(255, 255, 255, 72),
            egui::Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 150)),
            egui::StrokeKind::Inside,
        );
        let button_width = 128.0;
        let picker_width = (bar.width() - button_width - 86.0).clamp(120.0, 240.0);
        let drag_rect = egui::Rect::from_min_max(bar.left_top(), egui::pos2(bar.left() + 72.0, bar.bottom()));
        let drag = ui.interact(drag_rect, ui.id().with("titlebar"), Sense::click_and_drag());
        if drag.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        if drag.dragged() {
            if let Some(rect) = ctx.input(|i| i.viewport().outer_rect) {
                ctx.send_viewport_cmd(ViewportCommand::OuterPosition(rect.min + drag.drag_delta()));
            }
        }
        ui.painter().text(
            drag_rect.left_center() + Vec2::new(12.0, 0.0),
            egui::Align2::LEFT_CENTER,
            "LYRICS",
            egui::FontId::proportional(12.0),
            Color32::from_rgb(72, 72, 78),
        );

        let picker_rect = egui::Rect::from_min_max(
            egui::pos2(bar.left() + 76.0, bar.top() + 4.0),
            egui::pos2(bar.left() + 76.0 + picker_width, bar.bottom() - 4.0),
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(picker_rect), |ui| {
            self.draw_lyric_picker(ui);
        });

        let rest_drag = egui::Rect::from_min_max(
            egui::pos2(picker_rect.right() + 4.0, bar.top()),
            egui::pos2(bar.right() - button_width, bar.bottom()),
        );
        if rest_drag.width() > 8.0 {
            let rest = ui.interact(rest_drag, ui.id().with("titlebar-rest"), Sense::click_and_drag());
            if rest.drag_started() {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
            if rest.dragged() {
                if let Some(rect) = ctx.input(|i| i.viewport().outer_rect) {
                    ctx.send_viewport_cmd(ViewportCommand::OuterPosition(rect.min + rest.drag_delta()));
                }
            }
        }

        ui.scope_builder(egui::UiBuilder::new().max_rect(egui::Rect::from_min_max(
            egui::pos2(bar.right() - button_width, bar.top() + 4.0),
            egui::pos2(bar.right() - 6.0, bar.bottom() - 4.0),
        )), |ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if glass_close_button(ui).clicked() {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                if glass_button(ui, "Settings").clicked() {
                    if self.settings_open {
                        self.close_settings(ctx);
                    } else {
                        self.open_settings(ctx);
                    }
                }
            });
        });
        ui.add_space(10.0);
    }

    fn draw_lyric_picker(&mut self, ui: &mut egui::Ui) {
        let snapshot = self.shared.lock().ok().map(|state| {
            (
                state.lyric_options.clone(),
                state.lyric_choice,
            )
        });
        let Some((options, choice)) = snapshot else {
            return;
        };
        if options.is_empty() {
            ui.label(RichText::new("No versions").size(12.0).color(Color32::from_rgb(72, 72, 78)));
            return;
        }
        let selected = choice.min(options.len() - 1);
        let mut next = selected;
        egui::ComboBox::from_id_salt("lyric-source")
            .width(ui.available_width())
            .selected_text(options[selected].label.clone())
            .show_ui(ui, |ui| {
                for (index, option) in options.iter().enumerate() {
                    ui.selectable_value(&mut next, index, &option.label);
                }
            });
        if next != selected {
            if let Ok(mut state) = self.shared.lock() {
                if let Some(lyrics) = state.lyric_options.get(next).map(|option| option.lyrics.clone()) {
                    state.lyric_choice = next;
                    state.lyrics = lyrics;
                    state.banner = state.playback.error.clone().or(state.lyrics.error.clone());
                }
            }
            self.lyric_track = None;
        }
    }

    fn draw_gate(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Connect Spotify once. The session stays saved on this PC.").size(16.0).color(self.text_color()));
        ui.add_space(12.0);
        if glass_button(ui, "Connect Spotify").clicked() {
            if let Ok(mut shared) = self.shared.lock() {
                shared.login_url = Some(format!("http://127.0.0.1:{PORT}/login"));
            }
        }
    }

    fn current_window_bounds(&self, ctx: &egui::Context) -> WindowBounds {
        if let Some(rect) = ctx.input(|i| i.viewport().inner_rect.or(i.viewport().outer_rect)) {
            WindowBounds {
                width: rect.width(),
                height: rect.height(),
                x: Some(rect.min.x),
                y: Some(rect.min.y),
            }
        } else {
            WindowBounds {
                width: self.config.width,
                height: self.config.height,
                x: self.config.x,
                y: self.config.y,
            }
        }
    }

    fn open_settings(&mut self, ctx: &egui::Context) {
        if self.settings_open {
            return;
        }
        let bounds = self.current_window_bounds(ctx);
        self.settings_saved_bounds = Some(bounds);
        self.config.width = bounds.width;
        self.config.height = bounds.height;
        self.config.x = bounds.x;
        self.config.y = bounds.y;
        self.settings_open = true;
        let target_width = bounds.width.max(SETTINGS_MIN_WIDTH);
        let target_height = bounds.height.max(SETTINGS_MIN_HEIGHT);
        if target_width > bounds.width + 1.0 || target_height > bounds.height + 1.0 {
            self.settings_enlarged = true;
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(target_width, target_height)));
            if let (Some(x), Some(y)) = (bounds.x, bounds.y) {
                ctx.send_viewport_cmd(ViewportCommand::OuterPosition(egui::pos2(x, y)));
            }
        }
    }

    fn close_settings(&mut self, ctx: &egui::Context) {
        self.settings_open = false;
        if self.settings_enlarged {
            if let Some(bounds) = self.settings_saved_bounds {
                self.config.width = bounds.width;
                self.config.height = bounds.height;
                self.config.x = bounds.x;
                self.config.y = bounds.y;
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(bounds.width, bounds.height)));
                if let (Some(x), Some(y)) = (bounds.x, bounds.y) {
                    ctx.send_viewport_cmd(ViewportCommand::OuterPosition(egui::pos2(x, y)));
                }
                self.restoring_settings_bounds = true;
            }
            self.settings_enlarged = false;
        } else {
            self.settings_saved_bounds = None;
        }
    }

    fn finish_settings_restore(&mut self, ctx: &egui::Context) {
        if !self.restoring_settings_bounds {
            return;
        }
        let Some(bounds) = self.settings_saved_bounds else {
            self.restoring_settings_bounds = false;
            return;
        };
        if let Some(rect) = ctx.input(|i| i.viewport().inner_rect.or(i.viewport().outer_rect)) {
            let size_ok = (rect.width() - bounds.width).abs() <= 2.0 && (rect.height() - bounds.height).abs() <= 2.0;
            let pos_ok = bounds.x.map(|x| (rect.min.x - x).abs() <= 2.0).unwrap_or(true)
                && bounds.y.map(|y| (rect.min.y - y).abs() <= 2.0).unwrap_or(true);
            if size_ok && pos_ok {
                self.restoring_settings_bounds = false;
                self.settings_saved_bounds = None;
                return;
            }
        }
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(bounds.width, bounds.height)));
        if let (Some(x), Some(y)) = (bounds.x, bounds.y) {
            ctx.send_viewport_cmd(ViewportCommand::OuterPosition(egui::pos2(x, y)));
        }
    }

    fn draw_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.label(RichText::new("SETTINGS").size(12.0).color(Color32::from_rgb(72, 72, 78)));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label("Background opacity");
            let mut opacity = (self.config.opacity * 100.0).round();
            if ui.add(egui::Slider::new(&mut opacity, 0.0..=100.0).suffix("%")).changed() {
                self.config.opacity = (opacity / 100.0).clamp(0.0, 1.0);
                write_config(&self.data_dir, &self.config);
            }
        });
        ui.horizontal(|ui| {
            ui.label("Lines");
            let mut lines = self.config.line_count as i32;
            if ui.add(egui::DragValue::new(&mut lines).range(1..=12).speed(1.0)).changed() {
                self.config.line_count = lines.clamp(1, 12) as u8;
                write_config(&self.data_dir, &self.config);
            }
        });
        ui.horizontal(|ui| {
            ui.label("Text color");
            let mut color = Color32::from_rgb(self.config.text_color[0], self.config.text_color[1], self.config.text_color[2]);
            if ui.color_edit_button_srgba(&mut color).changed() {
                self.config.text_color = [color.r(), color.g(), color.b()];
                write_config(&self.data_dir, &self.config);
            }
        });
        if ui.checkbox(&mut self.config.text_bold, "Bold text").changed() {
            write_config(&self.data_dir, &self.config);
        }
        ui.add_space(8.0);
        ui.label("Drag the top bar to move the window. Drag the corner lines to resize.");
        if glass_button(ui, "Done").clicked() {
            self.close_settings(ctx);
        }
    }

    fn draw_lyrics(&mut self, ui: &mut egui::Ui, playback: &Playback, lyrics: &Lyrics) {
        if let Some(error) = playback.error.as_ref().or(lyrics.error.as_ref()) {
            ui.colored_label(Color32::from_rgb(143, 29, 22), error);
        }
        let Some(track) = playback.track.as_ref() else {
            let size = fit_lyric_font(ui, &["Lyrics will appear here."], 1, self.config.text_bold);
            paint_lyric_label(ui, "Lyrics will appear here.", size, self.text_color(), self.config.text_bold, true);
            return;
        };
        let _ = track;
        if lyrics.instrumental {
            let size = fit_lyric_font(ui, &["This track is instrumental."], 1, self.config.text_bold);
            paint_lyric_label(ui, "This track is instrumental.", size, self.text_color(), self.config.text_bold, true);
            return;
        }

        let line_count = self.config.line_count.max(1) as usize;
        if !lyrics.lines.is_empty() {
            let progress = current_progress(playback);
            let raw_index = line_index_at(&lyrics.lines, progress);
            let index = raw_index.max(0) as usize;
            let track_id = playback.track.as_ref().map(|track| track.id.as_str()).unwrap_or("");
            self.sync_lyric_motion(track_id, index);
            let before = (line_count.saturating_sub(1)) / 2;
            let mut start = index.saturating_sub(before);
            let end = (start + line_count).min(lyrics.lines.len());
            start = end.saturating_sub(line_count);
            let all_lines: Vec<&str> = lyrics
                .lines
                .iter()
                .map(|line| if line.text.is_empty() { "♪" } else { line.text.as_str() })
                .collect();
            let size = fit_lyric_font(ui, &all_lines, line_count, self.config.text_bold);
            let fill = if raw_index < 0 {
                0.0
            } else {
                line_progress(
                    &lyrics.lines,
                    index,
                    progress,
                    playback.track.as_ref().map(|track| track.duration_ms).unwrap_or(0),
                )
            };
            self.paint_synced_lyrics(ui, lyrics, start, end, index, size, fill);
            return;
        }

        if !lyrics.plain.is_empty() {
            let all_lines: Vec<&str> = lyrics.plain.lines().filter(|line| !line.is_empty()).collect();
            let visible: Vec<&str> = all_lines.iter().copied().take(line_count).collect();
            let size = fit_lyric_font(ui, &all_lines, line_count, self.config.text_bold);
            ui.spacing_mut().item_spacing.y = (size * 0.28).max(4.0);
            for line in visible {
                paint_lyric_label(ui, line, size, self.text_color(), self.config.text_bold, true);
            }
            return;
        }

        let size = fit_lyric_font(ui, &["No lyrics found for this track."], 1, self.config.text_bold);
        paint_lyric_label(ui, "No lyrics found for this track.", size, self.text_color(), self.config.text_bold, true);
    }

    fn text_color(&self) -> Color32 {
        Color32::from_rgb(self.config.text_color[0], self.config.text_color[1], self.config.text_color[2])
    }

    fn sync_lyric_motion(&mut self, track_id: &str, index: usize) {
        if self.lyric_track.as_deref() != Some(track_id) {
            self.lyric_track = Some(track_id.to_string());
            self.lyric_index = index;
            self.lyric_from = index;
            self.lyric_transition = Instant::now() - Duration::from_millis(400);
            return;
        }
        if index != self.lyric_index {
            self.lyric_from = self.lyric_index;
            self.lyric_index = index;
            self.lyric_transition = Instant::now();
        }
    }

    fn paint_synced_lyrics(
        &self,
        ui: &mut egui::Ui,
        lyrics: &Lyrics,
        start: usize,
        end: usize,
        index: usize,
        size: f32,
        fill: f32,
    ) {
        let elapsed = self.lyric_transition.elapsed().as_secs_f32();
        let linear = (elapsed / 0.34).clamp(0.0, 1.0);
        let motion = 1.0 - (1.0 - linear).powi(3);
        let jump = self.lyric_index.abs_diff(self.lyric_from);
        let sliding = jump == 1 && motion < 1.0;
        let slide = if sliding {
            (self.lyric_index as f32 - self.lyric_from as f32) * (1.0 - motion)
        } else {
            0.0
        };
        let fade = if jump > 1 && motion < 1.0 { motion } else { 1.0 };
        let line_height = size * 1.28;
        let visible = end.saturating_sub(start).max(1);
        let area = egui::Rect::from_min_size(ui.cursor().min, ui.available_size());
        let origin = area.min;
        let paint_start = if sliding { start.saturating_sub(1) } else { start };
        let paint_end = if sliding { (end + 1).min(lyrics.lines.len()) } else { end };
        let base = self.text_color();
        let clip = area.intersect(ui.clip_rect());

        for absolute in paint_start..paint_end {
            let text = if lyrics.lines[absolute].text.is_empty() {
                "♪"
            } else {
                lyrics.lines[absolute].text.as_str()
            };
            let slot = absolute as f32 - start as f32 + slide;
            let y = origin.y + slot * line_height;
            if y + line_height < area.top() || y > area.bottom() {
                continue;
            }
            let active = absolute == index;
            let near = absolute.abs_diff(index) == 1;
            let mut alpha = if active { 255 } else if near { 190 } else { 120 };
            if sliding {
                let edge = if slot < 0.0 {
                    (1.0 + slot).clamp(0.0, 1.0)
                } else if slot > visible as f32 - 1.0 {
                    (visible as f32 - slot).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                alpha = ((alpha as f32) * edge) as u8;
                if alpha == 0 {
                    continue;
                }
            }
            let color = Color32::from_rgba_unmultiplied(
                base.r(),
                base.g(),
                base.b(),
                ((alpha as f32) * fade) as u8,
            );
            let line_size = if active { size } else { (size * 0.86).max(12.0) };
            let galley = ui.painter().layout_no_wrap(
                text.to_owned(),
                lyric_font(line_size, self.config.text_bold),
                color,
            );
            let pos = egui::pos2(area.center().x - galley.size().x * 0.5, y);
            let outline_pad = LYRIC_OUTLINE_PX + 1.0;
            let line_clip = clip.intersect(egui::Rect::from_min_max(
                egui::pos2(clip.left(), y - outline_pad),
                egui::pos2(clip.right(), y + line_height + outline_pad),
            ));
            if active {
                paint_progress_line(ui, pos, text, line_size, color, fill, line_clip, self.config.text_bold);
            } else {
                paint_outlined_galley(ui, pos, galley, color, line_clip);
            }
        }

        ui.allocate_space(Vec2::new(ui.available_width(), ui.available_height()));
    }

    fn draw_resize_edges(&self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let rect = ui.max_rect();
        let grip = 8.0;
        let edges = [
            (egui::Rect::from_min_max(rect.left_top(), egui::pos2(rect.right(), rect.top() + grip)), egui::ResizeDirection::North, "n"),
            (egui::Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - grip), rect.right_bottom()), egui::ResizeDirection::South, "s"),
            (egui::Rect::from_min_max(rect.left_top(), egui::pos2(rect.left() + grip, rect.bottom())), egui::ResizeDirection::West, "w"),
            (egui::Rect::from_min_max(egui::pos2(rect.right() - grip, rect.top()), rect.right_bottom()), egui::ResizeDirection::East, "e"),
        ];
        for (edge, direction, id) in edges {
            let response = ui.interact(edge, ui.id().with(id), Sense::drag());
            if response.drag_started() {
                ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
            }
        }

        let grip_rect = egui::Rect::from_min_size(
            egui::pos2(rect.right() - 22.0, rect.bottom() - 22.0),
            Vec2::splat(18.0),
        );
        let grip = ui.interact(grip_rect, ui.id().with("resize-grip"), Sense::drag());
        if grip.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(egui::ResizeDirection::SouthEast));
        }
        let color = Color32::from_rgba_unmultiplied(60, 60, 64, 180);
        for offset in [6.0, 11.0, 16.0] {
            ui.painter().line_segment(
                [
                    egui::pos2(grip_rect.right() - offset, grip_rect.bottom() - 3.0),
                    egui::pos2(grip_rect.right() - 3.0, grip_rect.bottom() - offset),
                ],
                egui::Stroke::new(1.4_f32, color),
            );
        }
    }
}

fn poll_once(shared: &Arc<Mutex<Shared>>, data_dir: &PathBuf) {
    let playback = fetch_playback(shared, data_dir);
    let track_id = playback.track.as_ref().map(|track| track.id.clone());
    let mut fetched = None;
    if let Some(track) = playback.track.as_ref() {
        let needs_lyrics = shared
            .lock()
            .ok()
            .map(|state| state.lyrics_track.as_deref() != Some(track.id.as_str()))
            .unwrap_or(true);
        if needs_lyrics {
            fetched = Some(fetch_lyric_options(track));
        }
    }
    if let Ok(mut state) = shared.lock() {
        state.playback = playback;
        if track_id.is_none() {
            state.lyrics = Lyrics::default();
            state.lyrics_track = None;
            state.lyric_options.clear();
            state.lyric_choice = 0;
        } else if let Some((options, lyrics)) = fetched {
            state.lyric_options = options;
            state.lyric_choice = 0;
            state.lyrics = lyrics;
            state.lyrics_track = track_id;
        }
        state.banner = state.playback.error.clone().or(state.lyrics.error.clone());
    }
}

fn fetch_playback(shared: &Arc<Mutex<Shared>>, data_dir: &PathBuf) -> Playback {
    let session_saved = shared
        .lock()
        .ok()
        .and_then(|state| state.tokens.as_ref().map(|tokens| !tokens.refresh_token.is_empty()))
        .unwrap_or(false);
    let Some(token) = access_token(shared, data_dir, false) else {
        return Playback {
            authenticated: false,
            session_saved,
            error: if session_saved {
                Some("Spotify session is saved, but it could not be refreshed yet.".into())
            } else {
                None
            },
            ..Playback::default()
        };
    };

    match spotify_get(&token, "https://api.spotify.com/v1/me/player/currently-playing?additional_types=track,episode") {
        Ok(response) if response.status() == 204 => Playback {
            authenticated: true,
            session_saved: true,
            fetched_at: Instant::now(),
            ..Playback::default()
        },
        Ok(response) if response.status() == 401 => {
            if let Some(token) = access_token(shared, data_dir, true) {
                return fetch_playback_with_token(shared, &token);
            }
            Playback {
                authenticated: false,
                session_saved: shared.lock().ok().and_then(|s| s.tokens.as_ref().map(|t| !t.refresh_token.is_empty())).unwrap_or(false),
                error: Some("The saved Spotify session expired. Connect again.".into()),
                ..Playback::default()
            }
        }
        Ok(response) if response.status() == 403 => Playback {
            authenticated: true,
            session_saved: true,
            error: Some("Spotify refused this request. Check Premium and the app allowlist.".into()),
            ..Playback::default()
        },
        Ok(response) if response.status() == 429 => Playback {
            authenticated: true,
            session_saved: true,
            error: Some("Spotify rate limit reached. Retrying shortly.".into()),
            ..Playback::default()
        },
        Ok(response) => parse_playback(response),
        Err(_) => Playback {
            authenticated: true,
            session_saved: true,
            error: Some("Spotify could not be reached.".into()),
            fetched_at: Instant::now(),
            ..Playback::default()
        },
    }
}

fn fetch_playback_with_token(shared: &Arc<Mutex<Shared>>, token: &str) -> Playback {
    match spotify_get(token, "https://api.spotify.com/v1/me/player/currently-playing?additional_types=track,episode") {
        Ok(response) => parse_playback(response),
        Err(_) => Playback {
            authenticated: true,
            session_saved: true,
            error: Some("Spotify could not be reached.".into()),
            ..Playback::default()
        },
    }
    .tap_session(shared)
}

trait TapSession {
    fn tap_session(self, shared: &Arc<Mutex<Shared>>) -> Self;
}

impl TapSession for Playback {
    fn tap_session(mut self, shared: &Arc<Mutex<Shared>>) -> Self {
        self.session_saved = shared
            .lock()
            .ok()
            .and_then(|s| s.tokens.as_ref().map(|t| !t.refresh_token.is_empty()))
            .unwrap_or(false);
        self
    }
}

fn parse_playback(response: ureq::Response) -> Playback {
    let data: serde_json::Value = response.into_json().unwrap_or(serde_json::Value::Null);
    let item = data.get("item");
    let track = item.and_then(|item| {
        let id = item.get("id")?.as_str()?.to_string();
        let title = item.get("name")?.as_str()?.to_string();
        let artists = item
            .get("artists")
            .and_then(|value| value.as_array())
            .map(|artists| {
                artists
                    .iter()
                    .filter_map(|artist| artist.get("name").and_then(|name| name.as_str()))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        let album = item
            .pointer("/album/name")
            .or_else(|| item.pointer("/show/name"))
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .to_string();
        Some(Track {
            id,
            title,
            artist: artists,
            album,
            duration_ms: item.get("duration_ms").and_then(|value| value.as_u64()).unwrap_or(0),
        })
    });
    Playback {
        authenticated: true,
        session_saved: true,
        playing: data.get("is_playing").and_then(|value| value.as_bool()).unwrap_or(false),
        progress_ms: data.get("progress_ms").and_then(|value| value.as_u64()).unwrap_or(0),
        fetched_at: Instant::now(),
        track,
        error: None,
    }
}

fn fetch_lyric_options(track: &Track) -> (Vec<LyricOption>, Lyrics) {
    let mut options = Vec::new();
    let mut fetch_error = None;
    match get_lyrics_record(track) {
        Ok(Some(record)) => push_lyric_option(&mut options, &record),
        Ok(None) => {}
        Err(message) => fetch_error = Some(message),
    }
    for record in search_lyric_records(track) {
        push_lyric_option(&mut options, &record);
    }
    rank_lyric_options(&mut options, track);
    if options.is_empty() {
        let lyrics = Lyrics {
            error: fetch_error,
            ..Lyrics::default()
        };
        return (options, lyrics);
    }
    let lyrics = options[0].lyrics.clone();
    (options, lyrics)
}

fn get_lyrics_record(track: &Track) -> Result<Option<serde_json::Value>, String> {
    let mut url = format!(
        "https://lrclib.net/api/get?track_name={}&artist_name={}",
        urlencoding(&track.title),
        urlencoding(&track.artist)
    );
    if !track.album.is_empty() {
        url.push_str(&format!("&album_name={}", urlencoding(&track.album)));
    }
    if track.duration_ms > 0 {
        url.push_str(&format!("&duration={}", track.duration_ms / 1000));
    }
    match ureq::get(&url)
        .set("User-Agent", "spotify-overlay/1.0 (personal Windows lyrics display)")
        .timeout(Duration::from_secs(8))
        .call()
    {
        Ok(response) => Ok(Some(response.into_json().unwrap_or(serde_json::Value::Null))),
        Err(ureq::Error::Status(404, _)) => Ok(None),
        Err(_) => Err("Lyrics service could not be reached.".into()),
    }
}

fn search_lyric_records(track: &Track) -> Vec<serde_json::Value> {
    let url = format!(
        "https://lrclib.net/api/search?track_name={}&artist_name={}",
        urlencoding(&track.title),
        urlencoding(&track.artist)
    );
    let Ok(response) = ureq::get(&url)
        .set("User-Agent", "spotify-overlay/1.0 (personal Windows lyrics display)")
        .timeout(Duration::from_secs(8))
        .call()
    else {
        return Vec::new();
    };
    response.into_json().unwrap_or_default()
}

fn push_lyric_option(options: &mut Vec<LyricOption>, record: &serde_json::Value) {
    let lyrics = lyrics_from_value(record);
    let has_lyrics = !lyrics.lines.is_empty() || !lyrics.plain.is_empty() || lyrics.instrumental;
    if !has_lyrics {
        return;
    }
    let id = record.get("id").and_then(|value| value.as_i64()).unwrap_or(-(options.len() as i64) - 1);
    if options.iter().any(|option| option.id == id) {
        return;
    }
    options.push(LyricOption {
        id,
        duration: record.get("duration").and_then(|value| value.as_f64()).unwrap_or(0.0).round() as u64,
        label: lyric_option_label(record, &lyrics, options.len() + 1),
        lyrics,
    });
}

fn rank_lyric_options(options: &mut [LyricOption], track: &Track) {
    let duration = track.duration_ms / 1000;
    options.sort_by_key(|option| {
        let duration_rank = if duration == 0 || option.duration.abs_diff(duration) <= 2 {
            0
        } else {
            1
        };
        let synced = if option.lyrics.lines.is_empty() { 1 } else { 0 };
        (duration_rank, synced, option.id)
    });
    relabel_lyric_options(options);
}

fn relabel_lyric_options(options: &mut [LyricOption]) {
    for (index, option) in options.iter_mut().enumerate() {
        if let Some((_, rest)) = option.label.split_once(". ") {
            option.label = format!("{}. {}", index + 1, rest);
        }
    }
}

fn lyric_option_label(record: &serde_json::Value, lyrics: &Lyrics, index: usize) -> String {
    let preview = lyrics
        .lines
        .iter()
        .map(|line| line.text.as_str())
        .find(|text| !text.is_empty())
        .or_else(|| lyrics.plain.lines().find(|line| !line.is_empty()))
        .unwrap_or(if lyrics.instrumental { "Instrumental" } else { "Lyrics" });
    let preview: String = preview.chars().take(28).collect();
    let language = lyrics_language(record).unwrap_or_else(|| "lyrics".into());
    let duration = record.get("duration").and_then(|value| value.as_f64()).unwrap_or(0.0).round() as u64;
    if duration > 0 {
        format!("{index}. {language} · {duration}s · {preview}")
    } else {
        format!("{index}. {language} · {preview}")
    }
}

fn lyrics_language(record: &serde_json::Value) -> Option<String> {
    let lyricsfile = record.get("lyricsfile").and_then(|value| value.as_str())?;
    for line in lyricsfile.lines() {
        let line = line.trim();
        let Some(value) = line.strip_prefix("language:") else {
            continue;
        };
        let language = value.trim().trim_matches('\'').trim_matches('"');
        if !language.is_empty() {
            return Some(language.to_string());
        }
    }
    None
}

fn lyrics_from_value(value: &serde_json::Value) -> Lyrics {
    let synced = value.get("syncedLyrics").and_then(|v| v.as_str()).unwrap_or("");
    Lyrics {
        lines: parse_lrc(synced),
        plain: value.get("plainLyrics").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        instrumental: value.get("instrumental").and_then(|v| v.as_bool()).unwrap_or(false),
        error: None,
    }
}

fn access_token(shared: &Arc<Mutex<Shared>>, data_dir: &PathBuf, force: bool) -> Option<String> {
    let current = shared.lock().ok()?.tokens.clone()?;
    if !force && !current.access_token.is_empty() && now_ms() + 30_000 < current.expires_at {
        return Some(current.access_token);
    }
    refresh_token(shared, data_dir)
}

fn refresh_token(shared: &Arc<Mutex<Shared>>, data_dir: &PathBuf) -> Option<String> {
    let refresh = shared.lock().ok()?.tokens.as_ref()?.refresh_token.clone();
    let client_id = client_id();
    let client_secret = client_secret();
    let body = format!(
        "grant_type=refresh_token&refresh_token={}&client_id={}",
        urlencoding(&refresh),
        urlencoding(&client_id)
    );
    let auth = basic_auth(&client_id, &client_secret);
    match ureq::post("https://accounts.spotify.com/api/token")
        .set("Authorization", &auth)
        .set("Content-Type", "application/x-www-form-urlencoded")
        .timeout(Duration::from_secs(8))
        .send_string(&body)
    {
        Ok(response) => {
            let payload: serde_json::Value = response.into_json().ok()?;
            save_token_payload(shared, data_dir, &payload);
            shared.lock().ok()?.tokens.as_ref().map(|tokens| tokens.access_token.clone())
        }
        Err(ureq::Error::Status(_, response)) => {
            let payload: serde_json::Value = response.into_json().unwrap_or(serde_json::Value::Null);
            if payload.get("error").and_then(|v| v.as_str()) == Some("invalid_grant") {
                if let Ok(mut state) = shared.lock() {
                    state.tokens = None;
                }
                let _ = fs::remove_file(data_dir.join(".tokens.json"));
                None
            } else {
                shared.lock().ok()?.tokens.as_ref().map(|tokens| tokens.access_token.clone())
            }
        }
        Err(_) => shared.lock().ok()?.tokens.as_ref().map(|tokens| tokens.access_token.clone()),
    }
}

fn start_oauth_server(shared: Arc<Mutex<Shared>>, data_dir: PathBuf) {
    thread::spawn(move || {
        let Ok(server) = Server::http(("127.0.0.1", PORT)) else {
            return;
        };
        for request in server.incoming_requests() {
            handle_oauth(request, &shared, &data_dir);
        }
    });
}

fn handle_oauth(request: tiny_http::Request, shared: &Arc<Mutex<Shared>>, data_dir: &PathBuf) {
    let url = format!("http://127.0.0.1{}", request.url());
    let Ok(parsed) = Url::parse(&url) else {
        let _ = request.respond(Response::from_string("Bad request").with_status_code(400));
        return;
    };
    match parsed.path() {
        "/login" => {
            let state = random_token(16);
            let verifier = random_token(32);
            if let Ok(mut guard) = shared.lock() {
                guard.pending.insert(state.clone(), (verifier.clone(), Instant::now()));
            }
            let challenge = base64_url(&Sha256::digest(verifier.as_bytes()));
            let location = format!(
                "https://accounts.spotify.com/authorize?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&code_challenge_method=S256&code_challenge={}&show_dialog=false",
                urlencoding(&client_id()),
                urlencoding(REDIRECT_URI),
                urlencoding(SCOPES),
                urlencoding(&state),
                urlencoding(&challenge)
            );
            let _ = request.respond(redirect(&location));
        }
        "/redirect" => {
            let error = parsed.query_pairs().find(|(k, _)| k == "error").map(|(_, v)| v.to_string());
            if let Some(error) = error {
                let _ = request.respond(redirect(&format!("/?auth_error={error}")));
                return;
            }
            let code = parsed.query_pairs().find(|(k, _)| k == "code").map(|(_, v)| v.to_string());
            let state = parsed.query_pairs().find(|(k, _)| k == "state").map(|(_, v)| v.to_string());
            let pending = state.and_then(|state| shared.lock().ok()?.pending.remove(&state));
            let Some(code) = code else {
                let _ = request.respond(redirect("/?auth_error=invalid_state"));
                return;
            };
            let Some((verifier, _)) = pending else {
                let _ = request.respond(redirect("/?auth_error=invalid_state"));
                return;
            };
            let body = format!(
                "grant_type=authorization_code&code={}&redirect_uri={}&client_id={}&code_verifier={}",
                urlencoding(&code),
                urlencoding(REDIRECT_URI),
                urlencoding(&client_id()),
                urlencoding(&verifier)
            );
            match ureq::post("https://accounts.spotify.com/api/token")
                .set("Authorization", &basic_auth(&client_id(), &client_secret()))
                .set("Content-Type", "application/x-www-form-urlencoded")
                .timeout(Duration::from_secs(8))
                .send_string(&body)
            {
                Ok(response) => {
                    let payload: serde_json::Value = response.into_json().unwrap_or(serde_json::Value::Null);
                    if payload.get("refresh_token").and_then(|v| v.as_str()).is_some() {
                        save_token_payload(shared, data_dir, &payload);
                        let _ = request.respond(html("Spotify connected. You can close this tab."));
                    } else {
                        let _ = request.respond(html("Spotify did not return a usable session."));
                    }
                }
                Err(_) => {
                    let _ = request.respond(html("Spotify login failed. You can close this tab and try again."));
                }
            }
        }
        _ => {
            let _ = request.respond(html("Spotify Overlay is running."));
        }
    }
}

fn save_token_payload(shared: &Arc<Mutex<Shared>>, data_dir: &PathBuf, payload: &serde_json::Value) {
    let mut tokens = shared.lock().ok().and_then(|state| state.tokens.clone()).unwrap_or_default();
    if let Some(access) = payload.get("access_token").and_then(|v| v.as_str()) {
        tokens.access_token = access.to_string();
    }
    if let Some(refresh) = payload.get("refresh_token").and_then(|v| v.as_str()) {
        tokens.refresh_token = refresh.to_string();
    }
    let expires_in = payload.get("expires_in").and_then(|v| v.as_u64()).unwrap_or(3600);
    tokens.expires_at = now_ms() + expires_in * 1000;
    if tokens.refresh_token.is_empty() {
        return;
    }
    let _ = fs::write(data_dir.join(".tokens.json"), serde_json::to_vec_pretty(&tokens).unwrap_or_default());
    if let Ok(mut state) = shared.lock() {
        state.tokens = Some(tokens);
    }
}

fn read_tokens(data_dir: &PathBuf) -> Option<Tokens> {
    let raw = fs::read_to_string(data_dir.join(".tokens.json")).ok()?;
    let tokens: Tokens = serde_json::from_str(&raw).ok()?;
    if tokens.refresh_token.is_empty() {
        None
    } else {
        Some(tokens)
    }
}

fn read_config(data_dir: &PathBuf) -> Config {
    fs::read_to_string(data_dir.join("config.json"))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn write_config(data_dir: &PathBuf, config: &Config) {
    let _ = fs::write(data_dir.join("config.json"), serde_json::to_vec_pretty(config).unwrap_or_default());
}

fn seed_env(data_dir: &PathBuf) {
    let dest = data_dir.join(".env");
    if dest.exists() {
        return;
    }
    let contents = format!(
        "SPOTIFY_CLIENT_ID={}\nSPOTIFY_CLIENT_SECRET={}\nSPOTIFY_REDIRECT_URI={REDIRECT_URI}\nPORT={PORT}\nHOST=127.0.0.1\n",
        client_id(),
        client_secret()
    );
    let _ = fs::write(dest, contents);
}

fn data_dir() -> PathBuf {
    let base = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join("spotify-overlay")
}

fn client_id() -> String {
    std::env::var("SPOTIFY_CLIENT_ID")
        .ok()
        .filter(|value| !value.is_empty())
        .or_else(|| option_env!("SPOTIFY_CLIENT_ID").map(str::to_string))
        .unwrap_or_default()
}

fn client_secret() -> String {
    std::env::var("SPOTIFY_CLIENT_SECRET")
        .ok()
        .filter(|value| !value.is_empty())
        .or_else(|| option_env!("SPOTIFY_CLIENT_SECRET").map(str::to_string))
        .unwrap_or_default()
}

fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    if let Ok(bytes) = fs::read(r"C:\Windows\Fonts\msyh.ttc") {
        let mut data = FontData::from_owned(bytes);
        data.index = 0;
        fonts.font_data.insert("yahei".into(), data.into());
        if let Some(family) = fonts.families.get_mut(&FontFamily::Proportional) {
            family.insert(0, "yahei".into());
        }
        if let Some(family) = fonts.families.get_mut(&FontFamily::Monospace) {
            family.insert(0, "yahei".into());
        }
    }
    if let Ok(bytes) = fs::read(r"C:\Windows\Fonts\msyhbd.ttc") {
        let mut data = FontData::from_owned(bytes);
        data.index = 0;
        fonts.font_data.insert("yahei-bold".into(), data.into());
        fonts.families.insert(
            FontFamily::Name("yahei-bold".into()),
            vec!["yahei-bold".into(), "yahei".into()],
        );
    }
    ctx.set_fonts(fonts);
}

fn apply_crystal_style(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    let glass = Color32::from_rgba_unmultiplied(255, 255, 255, 96);
    let glass_hover = Color32::from_rgba_unmultiplied(255, 255, 255, 150);
    let glass_active = Color32::from_rgba_unmultiplied(255, 255, 255, 190);
    let stroke = egui::Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 190));
    let text = Color32::from_rgb(40, 40, 44);
    style.visuals.override_text_color = Some(text);
    style.visuals.window_fill = Color32::TRANSPARENT;
    style.visuals.panel_fill = Color32::TRANSPARENT;
    style.visuals.extreme_bg_color = Color32::from_rgba_unmultiplied(255, 255, 255, 70);
    style.visuals.widgets.noninteractive.bg_fill = glass;
    style.visuals.widgets.noninteractive.weak_bg_fill = glass;
    style.visuals.widgets.noninteractive.bg_stroke = stroke;
    style.visuals.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0_f32, text);
    style.visuals.widgets.noninteractive.corner_radius = egui::CornerRadius::same(12);
    style.visuals.widgets.inactive.bg_fill = glass;
    style.visuals.widgets.inactive.weak_bg_fill = glass;
    style.visuals.widgets.inactive.bg_stroke = stroke;
    style.visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.0_f32, text);
    style.visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(12);
    style.visuals.widgets.hovered.bg_fill = glass_hover;
    style.visuals.widgets.hovered.weak_bg_fill = glass_hover;
    style.visuals.widgets.hovered.bg_stroke = stroke;
    style.visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.0_f32, text);
    style.visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(12);
    style.visuals.widgets.active.bg_fill = glass_active;
    style.visuals.widgets.active.weak_bg_fill = glass_active;
    style.visuals.widgets.active.bg_stroke = stroke;
    style.visuals.widgets.active.fg_stroke = egui::Stroke::new(1.0_f32, text);
    style.visuals.widgets.active.corner_radius = egui::CornerRadius::same(12);
    style.visuals.widgets.open.bg_fill = glass_hover;
    style.visuals.widgets.open.weak_bg_fill = glass_hover;
    style.visuals.widgets.open.bg_stroke = stroke;
    style.visuals.widgets.open.fg_stroke = egui::Stroke::new(1.0_f32, text);
    style.visuals.widgets.open.corner_radius = egui::CornerRadius::same(12);
    style.visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(255, 255, 255, 120);
    style.interaction.selectable_labels = false;
    ctx.set_style(style);
}

fn glass_close_button(ui: &mut egui::Ui) -> egui::Response {
    let size = Vec2::splat(24.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let hovered = response.hovered();
    let pressed = response.is_pointer_button_down_on();
    let fill_alpha = if pressed { 210 } else if hovered { 170 } else { 118 };
    ui.painter().rect(
        rect,
        12.0,
        Color32::from_rgba_unmultiplied(255, 255, 255, fill_alpha),
        egui::Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, if hovered { 230 } else { 180 })),
        egui::StrokeKind::Inside,
    );
    ui.painter().line_segment(
        [
            rect.left_top() + Vec2::new(8.0, 1.4),
            rect.right_top() + Vec2::new(-8.0, 1.4),
        ],
        egui::Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 210)),
    );
    let inset = 7.5;
    let stroke = egui::Stroke::new(1.6_f32, Color32::from_rgb(40, 40, 44));
    ui.painter().line_segment(
        [rect.left_top() + Vec2::splat(inset), rect.right_bottom() - Vec2::splat(inset)],
        stroke,
    );
    ui.painter().line_segment(
        [
            egui::pos2(rect.right() - inset, rect.top() + inset),
            egui::pos2(rect.left() + inset, rect.bottom() - inset),
        ],
        stroke,
    );
    response
}

fn glass_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let font = egui::FontId::proportional(12.0);
    let text_width = ui.fonts(|fonts| {
        fonts
            .layout_no_wrap(label.to_owned(), font.clone(), Color32::WHITE)
            .size()
            .x
    });
    let size = Vec2::new(text_width + 22.0, 24.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let hovered = response.hovered();
    let pressed = response.is_pointer_button_down_on();
    let fill_alpha = if pressed { 210 } else if hovered { 170 } else { 118 };
    ui.painter().rect(
        rect,
        12.0,
        Color32::from_rgba_unmultiplied(255, 255, 255, fill_alpha),
        egui::Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, if hovered { 230 } else { 180 })),
        egui::StrokeKind::Inside,
    );
    ui.painter().line_segment(
        [
            rect.left_top() + Vec2::new(8.0, 1.4),
            rect.right_top() + Vec2::new(-8.0, 1.4),
        ],
        egui::Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 210)),
    );
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        font,
        Color32::from_rgb(40, 40, 44),
    );
    response
}

fn lyric_font(size: f32, bold: bool) -> egui::FontId {
    if bold {
        egui::FontId::new(size, FontFamily::Name("yahei-bold".into()))
    } else {
        egui::FontId::proportional(size)
    }
}

fn opposite_color(color: Color32) -> Color32 {
    Color32::from_rgb(255 - color.r(), 255 - color.g(), 255 - color.b())
}

fn lyric_outline_color(color: Color32) -> Color32 {
    let opposite = opposite_color(Color32::from_rgb(color.r(), color.g(), color.b()));
    Color32::from_rgba_unmultiplied(opposite.r(), opposite.g(), opposite.b(), color.a().max(180))
}

fn paint_outlined_galley(
    ui: &egui::Ui,
    pos: egui::Pos2,
    galley: std::sync::Arc<egui::Galley>,
    color: Color32,
    clip: egui::Rect,
) {
    let outline = lyric_outline_color(color);
    let painter = ui.painter().with_clip_rect(clip);
    let offsets = [
        Vec2::new(-LYRIC_OUTLINE_PX, 0.0),
        Vec2::new(LYRIC_OUTLINE_PX, 0.0),
        Vec2::new(0.0, -LYRIC_OUTLINE_PX),
        Vec2::new(0.0, LYRIC_OUTLINE_PX),
        Vec2::new(-LYRIC_OUTLINE_PX, -LYRIC_OUTLINE_PX),
        Vec2::new(LYRIC_OUTLINE_PX, -LYRIC_OUTLINE_PX),
        Vec2::new(-LYRIC_OUTLINE_PX, LYRIC_OUTLINE_PX),
        Vec2::new(LYRIC_OUTLINE_PX, LYRIC_OUTLINE_PX),
    ];
    for offset in offsets {
        painter.galley_with_override_text_color(pos + offset, galley.clone(), outline);
    }
    painter.galley_with_override_text_color(pos, galley, color);
}

fn paint_lyric_label(ui: &mut egui::Ui, text: &str, size: f32, color: Color32, bold: bool, centered: bool) {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), lyric_font(size, bold), color);
    let pad = LYRIC_OUTLINE_PX + 1.0;
    let desired = galley.size() + Vec2::splat(pad * 2.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), desired.y), Sense::hover());
    let pos = if centered {
        egui::pos2(rect.center().x - galley.size().x * 0.5, rect.top() + pad)
    } else {
        egui::pos2(rect.left() + pad, rect.top() + pad)
    };
    paint_outlined_galley(ui, pos, galley, color, rect.expand(pad));
}

fn paint_progress_line(
    ui: &egui::Ui,
    pos: egui::Pos2,
    text: &str,
    size: f32,
    color: Color32,
    fill: f32,
    clip: egui::Rect,
    bold: bool,
) {
    let font = lyric_font(size, bold);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
    let outline_pad = LYRIC_OUTLINE_PX + 1.0;
    let glyph_rect = egui::Rect::from_min_size(pos, galley.size()).expand(outline_pad);
    let line_clip = clip.intersect(glyph_rect);
    paint_outlined_galley(
        ui,
        pos,
        galley.clone(),
        Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), ((color.a() as f32) * 0.38) as u8),
        line_clip,
    );
    let width = galley.size().x * fill.clamp(0.0, 1.0);
    if width > 0.5 {
        let filled = egui::Rect::from_min_size(
            pos - Vec2::new(outline_pad, outline_pad),
            Vec2::new(width + outline_pad, galley.size().y.max(1.0) + outline_pad * 2.0),
        )
        .intersect(line_clip);
        let painter = ui.painter().with_clip_rect(filled);
        painter.galley_with_override_text_color(pos, galley, color);
    }
}

fn fit_lyric_font(ui: &egui::Ui, lines: &[&str], line_count: usize, bold: bool) -> f32 {
    let avail = ui.available_size();
    let rows = line_count.max(1) as f32;
    let mut size = (avail.y / (rows * 1.42)).clamp(14.0, 96.0);
    let max_width = (avail.x - 4.0).max(48.0);
    for _ in 0..8 {
        let font = lyric_font(size, bold);
        let widest = lines
            .iter()
            .copied()
            .map(|text| {
                ui.fonts(|fonts| {
                    fonts
                        .layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE)
                        .size()
                        .x
                })
            })
            .fold(0.0_f32, f32::max);
        if widest <= max_width || widest <= 1.0 {
            break;
        }
        size = (size * (max_width / widest) * 0.98).clamp(14.0, 96.0);
    }
    size
}

fn current_progress(playback: &Playback) -> u64 {
    if playback.playing {
        playback.progress_ms + playback.fetched_at.elapsed().as_millis() as u64
    } else {
        playback.progress_ms
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

fn random_token(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut buf);
    base64_url(&buf)
}

fn base64_url(bytes: &[u8]) -> String {
    base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, bytes)
}

fn basic_auth(id: &str, secret: &str) -> String {
    format!(
        "Basic {}",
        base64::Engine::encode(&base64::engine::general_purpose::STANDARD, format!("{id}:{secret}"))
    )
}

fn urlencoding(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

fn redirect(location: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_string("")
        .with_status_code(StatusCode(302))
        .with_header(Header::from_bytes("Location", location).unwrap())
}

fn html(body: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_string(format!("<html><body style='font-family:Segoe UI;padding:24px'>{body}</body></html>"))
        .with_header(Header::from_bytes("Content-Type", "text/html; charset=utf-8").unwrap())
}

#[repr(C)]
struct WinPoint {
    x: i32,
    y: i32,
}

#[link(name = "user32")]
extern "system" {
    fn FindWindowW(class_name: *const u16, window_name: *const u16) -> isize;
    fn GetCursorPos(point: *mut WinPoint) -> i32;
    fn ScreenToClient(hwnd: isize, point: *mut WinPoint) -> i32;
    fn GetAsyncKeyState(vkey: i32) -> i16;
    fn SetWindowPos(
        hwnd: isize,
        insert_after: isize,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        flags: u32,
    ) -> i32;
}

const HWND_TOPMOST: isize = -1;
const SWP_NOSIZE: u32 = 0x0001;
const SWP_NOMOVE: u32 = 0x0002;
const SWP_NOACTIVATE: u32 = 0x0010;

fn overlay_hwnd() -> Option<isize> {
    let title: Vec<u16> = "Spotify Overlay".encode_utf16().chain(std::iter::once(0)).collect();
    let hwnd = unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) };
    if hwnd == 0 {
        None
    } else {
        Some(hwnd)
    }
}

fn cursor_local_pos(ctx: &egui::Context) -> Option<egui::Pos2> {
    let hwnd = overlay_hwnd()?;
    let mut point = WinPoint { x: 0, y: 0 };
    unsafe {
        if GetCursorPos(&mut point) == 0 {
            return None;
        }
        ScreenToClient(hwnd, &mut point);
    }
    let ppp = ctx.pixels_per_point().max(0.1);
    Some(egui::pos2(point.x as f32 / ppp, point.y as f32 / ppp))
}

fn cursor_over_window(ctx: &egui::Context) -> bool {
    let Some(local) = cursor_local_pos(ctx) else {
        return false;
    };
    let Some(rect) = ctx.input(|i| i.viewport().inner_rect.or(i.viewport().outer_rect)) else {
        return false;
    };
    local.x >= 0.0 && local.y >= 0.0 && local.x <= rect.width() && local.y <= rect.height()
}

fn left_mouse_down() -> bool {
    unsafe { GetAsyncKeyState(0x01) as u16 & 0x8000 != 0 }
}

fn keep_above_taskbar() {
    let Some(hwnd) = overlay_hwnd() else {
        return;
    };
    unsafe {
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

fn open_browser(url: &str) -> std::io::Result<()> {
    std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn()
        .map(|_| ())
}

fn spotify_get(token: &str, url: &str) -> Result<ureq::Response, ureq::Error> {
    ureq::get(url)
        .set("Authorization", &format!("Bearer {token}"))
        .timeout(Duration::from_secs(8))
        .call()
}

#[allow(dead_code)]
fn read_to_string(mut reader: impl Read) -> String {
    let mut buf = String::new();
    let _ = reader.read_to_string(&mut buf);
    buf
}

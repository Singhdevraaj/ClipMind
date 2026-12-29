use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Color32, ColorImage, CornerRadius, FontId, Frame, Layout, Margin, Pos2, Rect,
    RichText, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2, ViewportCommand,
};
use global_hotkey::{GlobalHotKeyEvent, HotKeyState};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::ai::{self, AiAction, AiRequestConfig};
use crate::classifier::{self, AutoTag};
use crate::clipboard::SystemClipboard;
use crate::history::{BundleCopyOutcome, HistoryManager, PollResult};
use crate::macos;
use crate::models::{
    format_bytes_u64, AiProvider, AppSettings, ClipItem, ClipKind, HistoryFilter, ParsedShortcut,
    StorageStats, ThemeMode, UiTab, DEFAULT_SHORTCUT, MAX_ITEM_BYTES, MAX_MAX_ITEMS,
    MIN_MAX_ITEMS,
};
use crate::ocr;
use crate::screenshot_source::{self, CapturedFileScreenshot, SourceContext};
use crate::shortcuts::{egui_event_to_shortcut, ShortcutController};

/// High-contrast semantic palette supporting both Dark and Light macOS appearances.
#[derive(Clone, Copy)]
struct Palette {
    is_dark: bool,
    bg_app: Color32,
    bg_chrome: Color32,
    bg_card: Color32,
    bg_card_selected: Color32,
    bg_card_hover: Color32,
    bg_input: Color32,
    bg_keycap: Color32,
    bg_button_subtle: Color32,
    border: Color32,
    text_primary: Color32,
    text_secondary: Color32,
    text_muted: Color32,
    accent_blue: Color32,
    accent_blue_text: Color32,
    accent_green: Color32,
    accent_amber: Color32,
    accent_red: Color32,
    on_accent: Color32,
    crop_scrim: Color32,
}

impl Palette {
    fn dark() -> Self {
        Self {
            is_dark: true,
            bg_app: Color32::from_rgb(19, 21, 26),
            bg_chrome: Color32::from_rgb(25, 28, 36),
            bg_card: Color32::from_rgb(30, 34, 43),
            bg_card_selected: Color32::from_rgb(30, 40, 60),
            bg_card_hover: Color32::from_rgb(40, 45, 57),
            bg_input: Color32::from_rgb(14, 16, 21),
            bg_keycap: Color32::from_rgb(46, 51, 64),
            bg_button_subtle: Color32::from_rgb(42, 47, 59),
            border: Color32::from_rgb(56, 62, 78),
            text_primary: Color32::from_rgb(245, 247, 252),
            text_secondary: Color32::from_rgb(198, 206, 222),
            text_muted: Color32::from_rgb(152, 162, 182),
            accent_blue: Color32::from_rgb(82, 146, 255),
            accent_blue_text: Color32::from_rgb(122, 174, 255),
            accent_green: Color32::from_rgb(52, 211, 153),
            accent_amber: Color32::from_rgb(251, 191, 36),
            accent_red: Color32::from_rgb(248, 113, 113),
            on_accent: Color32::from_rgb(15, 18, 26),
            crop_scrim: Color32::from_rgba_unmultiplied(0, 0, 0, 145),
        }
    }

    fn light() -> Self {
        Self {
            is_dark: false,
            bg_app: Color32::from_rgb(243, 245, 249),
            bg_chrome: Color32::from_rgb(255, 255, 255),
            bg_card: Color32::from_rgb(255, 255, 255),
            bg_card_selected: Color32::from_rgb(235, 243, 255),
            bg_card_hover: Color32::from_rgb(244, 247, 252),
            bg_input: Color32::from_rgb(237, 240, 246),
            bg_keycap: Color32::from_rgb(232, 236, 244),
            bg_button_subtle: Color32::from_rgb(236, 240, 247),
            border: Color32::from_rgb(206, 213, 225),
            text_primary: Color32::from_rgb(20, 24, 33),
            text_secondary: Color32::from_rgb(58, 66, 82),
            text_muted: Color32::from_rgb(92, 102, 120),
            accent_blue: Color32::from_rgb(37, 99, 235),
            accent_blue_text: Color32::from_rgb(29, 78, 216),
            accent_green: Color32::from_rgb(5, 150, 105),
            accent_amber: Color32::from_rgb(180, 83, 9),
            accent_red: Color32::from_rgb(220, 38, 38),
            on_accent: Color32::from_rgb(255, 255, 255),
            crop_scrim: Color32::from_rgba_unmultiplied(15, 23, 42, 125),
        }
    }

    fn resolve(mode: ThemeMode, ctx: &egui::Context) -> Self {
        match mode {
            ThemeMode::Dark => Self::dark(),
            ThemeMode::Light => Self::light(),
            ThemeMode::System => {
                let dark = match ctx.system_theme() {
                    Some(egui::Theme::Light) => false,
                    _ => true,
                };
                if dark {
                    Self::dark()
                } else {
                    Self::light()
                }
            }
        }
    }
}

const SHORTCUT_PRESETS: &[(&str, &str)] = &[
    ("Cmd+Shift+V", "⌘ ⇧ V"),
    ("Ctrl+Option+V", "⌃ ⌥ V"),
    ("Cmd+Shift+Space", "⌘ ⇧ Space"),
    ("Option+Space", "⌥ Space"),
];

struct TrayMenuIds {
    show: MenuId,
    toggle_pause: MenuId,
    settings: MenuId,
    clear: MenuId,
    quit: MenuId,
}

enum CardAction {
    Copy(usize),
    Preview(usize),
    Delete(i64),
    TogglePin(i64, bool),
    ToggleSelect(i64),
}

struct PreviewState {
    item: ClipItem,
    /// Full-resolution image texture loaded only while Preview is open.
    full_texture: Option<TextureHandle>,
    load_error: Option<String>,
    /// 1.0 = fit cleanly inside preview area; up to 4.0x zoom in / 0.25x out.
    zoom: f32,
    crop_mode: bool,
    /// Normalized crop rectangle in image coordinates (`0.0..=1.0`).
    crop_rect: [f32; 4],
    crop_drag_start: Option<[f32; 2]>,
    crop_error: Option<String>,
    /// Mutable editor buffer for Text Preview (initialized from `item.text_content`).
    edit_text: String,
    edit_error: Option<String>,
    /// Optional AI toolbar state (never modifies text automatically).
    ai_busy: bool,
    ai_action_label: String,
    ai_output: Option<String>,
    ai_error: Option<String>,
}

impl PreviewState {
    fn reset_crop(&mut self) {
        self.crop_rect = [0.0, 0.0, 1.0, 1.0];
        self.crop_drag_start = None;
        self.crop_error = None;
    }

    fn is_cropped(&self) -> bool {
        let [x0, y0, x1, y1] = self.crop_rect;
        x0 > 0.005 || y0 > 0.005 || x1 < 0.995 || y1 < 0.995
    }

    fn normalized_crop(&self) -> (f32, f32, f32, f32) {
        let [x0, y0, x1, y1] = self.crop_rect;
        (x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1))
    }

    fn set_aspect_crop(&mut self, img_w: f32, img_h: f32, target_aspect: f32) {
        if img_w <= 0.0 || img_h <= 0.0 {
            return;
        }
        let current_aspect = img_w / img_h;
        let (nw, nh) = if current_aspect > target_aspect {
            (target_aspect / current_aspect, 1.0)
        } else {
            (1.0, current_aspect / target_aspect)
        };
        let x0 = (1.0 - nw) * 0.5;
        let y0 = (1.0 - nh) * 0.5;
        self.crop_rect = [x0, y0, x0 + nw, y0 + nh];
        self.crop_error = None;
    }
}

pub struct ClipMindApp {
    history: HistoryManager,
    clipboard: SystemClipboard,
    shortcuts: Option<ShortcutController>,
    settings: AppSettings,
    items: Vec<ClipItem>,
    cached_stats: StorageStats,
    filter: HistoryFilter,
    tab: UiTab,
    search: String,
    thumb_cache: HashMap<String, TextureHandle>,
    preview: Option<PreviewState>,
    selected_order: Vec<i64>,
    step_paste_cursor: usize,
    window_visible: bool,
    was_app_active: bool,
    pending_initial_show: bool,
    /// Re-applies fullscreen overlay level/behavior for a few frames after showing
    /// because `winit` may reset NSWindow flags when processing `ViewportCommand::Visible(true)`.
    enforce_overlay_frames: u8,
    /// Previous frontmost app PID saved before opening the popup so focus returns cleanly on dismiss.
    prev_frontmost_pid: Option<i32>,
    popup_opened_at: Option<Instant>,
    became_active_since_show: bool,
    allow_quit: bool,
    confirm_clear: bool,
    recording_shortcut: bool,
    shortcut_error: Option<String>,
    toast: Option<(String, Instant)>,
    last_poll: Instant,
    focus_search_next_frame: bool,
    launch_at_login: bool,
    applied_is_dark: Option<bool>,

    _tray_icon: Option<TrayIcon>,
    tray_menu_ids: Option<TrayMenuIds>,
    tray_pause_item: Option<MenuItem>,
    tray_show_item: Option<MenuItem>,

    hotkey_events: Arc<Mutex<Vec<GlobalHotKeyEvent>>>,
    tray_events: Arc<Mutex<Vec<TrayIconEvent>>>,
    menu_events: Arc<Mutex<Vec<MenuEvent>>>,
    /// Background on-device OCR results: `(item_id, extracted_text)`.
    ocr_results: Arc<Mutex<Vec<(i64, String)>>>,
    /// Background AI results: `(item_id, Result<output_text, error>)`.
    ai_results: Arc<Mutex<Vec<(i64, Result<String, String>)>>>,
    ai_test_results: Arc<Mutex<Vec<Result<String, String>>>>,
    ai_api_key: String,
    ai_testing: bool,
    ai_test_status: Option<(bool, String)>,
    /// File-saved macOS screenshots detected by the FSEvents watcher.
    file_screenshots: Arc<Mutex<Vec<CapturedFileScreenshot>>>,
    /// Active source metadata captured asynchronously for clipboard items.
    source_results: Arc<Mutex<Vec<(i64, SourceContext)>>>,
    watched_screenshot_dir: Option<std::path::PathBuf>,
    automation_warning: Option<String>,
}

impl ClipMindApp {
    pub fn new(cc: &eframe::CreationContext<'_>, start_hidden: bool) -> Self {
        let history = HistoryManager::open_default().unwrap_or_else(|err| {
            eprintln!("ClipMind startup error: {err}");
            std::process::exit(1);
        });
        let clipboard = SystemClipboard::new().unwrap_or_else(|err| {
            eprintln!("ClipMind clipboard error: {err}");
            std::process::exit(1);
        });

        let settings = history.load_settings();
        let palette = Palette::resolve(settings.theme, &cc.egui_ctx);
        apply_visuals(&cc.egui_ctx, &palette);

        let mut shortcuts = ShortcutController::new().ok();
        let mut shortcut_error = None;
        if let Some(ctrl) = shortcuts.as_mut() {
            if let Err(err) = ctrl.apply(settings.shortcut.as_deref()) {
                shortcut_error = Some(err);
            }
        } else {
            shortcut_error =
                Some("Global shortcut manager unavailable on this system.".to_string());
        }

        // Hook global OS event handlers: store each event in our queue AND wake up `App::logic`.
        let hotkey_events: Arc<Mutex<Vec<GlobalHotKeyEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let tray_events: Arc<Mutex<Vec<TrayIconEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let menu_events: Arc<Mutex<Vec<MenuEvent>>> = Arc::new(Mutex::new(Vec::new()));

        let hotkey_q = Arc::clone(&hotkey_events);
        let ctx_hotkey = cc.egui_ctx.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |event| {
            if let Ok(mut q) = hotkey_q.lock() {
                q.push(event);
            }
            ctx_hotkey.request_repaint();
        }));

        let tray_q = Arc::clone(&tray_events);
        let ctx_tray = cc.egui_ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |event| {
            if let Ok(mut q) = tray_q.lock() {
                q.push(event);
            }
            ctx_tray.request_repaint();
        }));

        let menu_q = Arc::clone(&menu_events);
        let ctx_menu = cc.egui_ctx.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event| {
            if let Ok(mut q) = menu_q.lock() {
                q.push(event);
            }
            ctx_menu.request_repaint();
        })));

        let (tray_icon, tray_menu_ids, tray_pause_item, tray_show_item) = build_tray(&settings);
        let items = history.list(HistoryFilter::All, "");
        let cached_stats = history.stats();
        let launch_at_login = macos::is_launch_at_login_enabled();
        let ocr_results: Arc<Mutex<Vec<(i64, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let ai_results: Arc<Mutex<Vec<(i64, Result<String, String>)>>> =
            Arc::new(Mutex::new(Vec::new()));
        let ai_test_results: Arc<Mutex<Vec<Result<String, String>>>> =
            Arc::new(Mutex::new(Vec::new()));
        let ai_api_key = ai::load_api_key(settings.ai_provider);
        let file_screenshots: Arc<Mutex<Vec<CapturedFileScreenshot>>> =
            Arc::new(Mutex::new(Vec::new()));
        let source_results: Arc<Mutex<Vec<(i64, SourceContext)>>> =
            Arc::new(Mutex::new(Vec::new()));

        // Start FSEvents watcher on the user's configured macOS screenshot directory.
        let fs_queue = Arc::clone(&file_screenshots);
        let ctx_fs = cc.egui_ctx.clone();
        let watched_screenshot_dir = screenshot_source::spawn_screenshot_watcher(move |shot| {
            if let Ok(mut q) = fs_queue.lock() {
                q.push(shot);
            }
            ctx_fs.request_repaint();
        });

        // Gently backfill on-device OCR in background for any existing screenshots missing it.
        let pending_ocr = history.images_missing_ocr(100);
        if !pending_ocr.is_empty() {
            let queue = Arc::clone(&ocr_results);
            let ctx_ocr = cc.egui_ctx.clone();
            std::thread::spawn(move || {
                for (id, path) in pending_ocr {
                    let text = ocr::extract_text_from_image(&path).unwrap_or_default();
                    if let Ok(mut q) = queue.lock() {
                        q.push((id, text));
                    }
                    ctx_ocr.request_repaint();
                }
            });
        }

        if start_hidden {
            macos::configure_fullscreen_overlay();
            cc.egui_ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        } else {
            cc.egui_ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            cc.egui_ctx.send_viewport_cmd(ViewportCommand::Focus);
            macos::bring_to_front_over_fullscreen();
        }

        Self {
            history,
            clipboard,
            shortcuts,
            settings,
            items,
            cached_stats,
            filter: HistoryFilter::All,
            tab: UiTab::History,
            search: String::new(),
            thumb_cache: HashMap::new(),
            preview: None,
            selected_order: Vec::new(),
            step_paste_cursor: 0,
            window_visible: !start_hidden,
            was_app_active: !start_hidden,
            pending_initial_show: !start_hidden,
            enforce_overlay_frames: if start_hidden { 0 } else { 4 },
            prev_frontmost_pid: None,
            popup_opened_at: (!start_hidden).then(Instant::now),
            became_active_since_show: !start_hidden,
            allow_quit: false,
            confirm_clear: false,
            recording_shortcut: false,
            shortcut_error,
            toast: None,
            last_poll: Instant::now() - Duration::from_secs(1),
            focus_search_next_frame: !start_hidden,
            launch_at_login,
            applied_is_dark: Some(palette.is_dark),
            _tray_icon: tray_icon,
            tray_menu_ids,
            tray_pause_item,
            tray_show_item,
            hotkey_events,
            tray_events,
            menu_events,
            ocr_results,
            ai_results,
            ai_test_results,
            ai_api_key,
            ai_testing: false,
            ai_test_status: None,
            file_screenshots,
            source_results,
            watched_screenshot_dir,
            automation_warning: None,
        }
    }

    fn spawn_source_capture(&self, ctx: &egui::Context, id: i64) {
        let queue = Arc::clone(&self.source_results);
        let ctx_src = ctx.clone();
        std::thread::spawn(move || {
            let source = screenshot_source::capture_active_source();
            if let Ok(mut q) = queue.lock() {
                q.push((id, source));
            }
            ctx_src.request_repaint();
        });
    }

    fn ai_config(&self) -> AiRequestConfig {
        AiRequestConfig {
            provider: self.settings.ai_provider,
            model: self.settings.ai_model.clone(),
            base_url: self.settings.ai_base_url.clone(),
            api_key: self.ai_api_key.clone(),
        }
    }

    fn spawn_ai_action(
        &mut self,
        ctx: &egui::Context,
        item_id: i64,
        action: AiAction,
        input_text: String,
    ) {
        if self.settings.ai_provider == AiProvider::Off {
            self.tab = UiTab::Settings;
            self.close_preview();
            self.set_toast("Enable Ollama or an API key in Settings → AI first");
            return;
        }
        if let Some(pr) = self.preview.as_mut() {
            pr.ai_busy = true;
            pr.ai_action_label = action.label().to_string();
            pr.ai_output = None;
            pr.ai_error = None;
        }
        let cfg = self.ai_config();
        let queue = Arc::clone(&self.ai_results);
        let ctx_ai = ctx.clone();
        std::thread::spawn(move || {
            let res = ai::run_ai_action(&cfg, action, &input_text);
            if let Ok(mut q) = queue.lock() {
                q.push((item_id, res));
            }
            ctx_ai.request_repaint();
        });
    }

    fn spawn_ai_test(&mut self, ctx: &egui::Context) {
        self.ai_testing = true;
        self.ai_test_status = None;
        let cfg = self.ai_config();
        let queue = Arc::clone(&self.ai_test_results);
        let ctx_ai = ctx.clone();
        std::thread::spawn(move || {
            let res = ai::test_connection(&cfg);
            if let Ok(mut q) = queue.lock() {
                q.push(res);
            }
            ctx_ai.request_repaint();
        });
    }

    fn spawn_ocr_for_image(&self, ctx: &egui::Context, id: i64, path: std::path::PathBuf) {
        let queue = Arc::clone(&self.ocr_results);
        let ctx_ocr = ctx.clone();
        std::thread::spawn(move || {
            let text = ocr::extract_text_from_image(&path).unwrap_or_default();
            if let Ok(mut q) = queue.lock() {
                q.push((id, text));
            }
            ctx_ocr.request_repaint();
        });
    }

    fn reload_items(&mut self) {
        self.items = self.history.list(self.filter, &self.search);
        self.cached_stats = self.history.stats();

        if self.filter == HistoryFilter::All && self.search.trim().is_empty() {
            let live_hashes: HashSet<&str> = self
                .items
                .iter()
                .filter(|item| item.kind == ClipKind::Image)
                .map(|item| item.content_hash.as_str())
                .collect();
            self.thumb_cache
                .retain(|hash, _| live_hashes.contains(hash.as_str()));
            let live_ids: HashSet<i64> = self.items.iter().map(|i| i.id).collect();
            self.selected_order.retain(|id| live_ids.contains(id));
            if self.step_paste_cursor >= self.selected_order.len() {
                self.step_paste_cursor = 0;
            }
        }
    }

    fn set_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now() + Duration::from_secs(2)));
    }

    fn set_theme(&mut self, mode: ThemeMode, ctx: &egui::Context) {
        self.settings.theme = mode;
        self.history.save_settings(&self.settings);
        let p = Palette::resolve(mode, ctx);
        apply_visuals(ctx, &p);
        self.applied_is_dark = Some(p.is_dark);
        self.set_toast(format!("Theme: {}", mode.label()));
    }

    fn cycle_theme(&mut self, ctx: &egui::Context) {
        let next = match self.settings.theme {
            ThemeMode::System => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
            ThemeMode::Dark => ThemeMode::System,
        };
        self.set_theme(next, ctx);
    }

    fn show_window(&mut self, ctx: &egui::Context) {
        self.open_popup(ctx, false);
    }

    fn open_popup(&mut self, ctx: &egui::Context, near_cursor: bool) {
        if let Some(pid) = macos::capture_previous_frontmost_pid() {
            self.prev_frontmost_pid = Some(pid);
        }
        self.window_visible = true;
        self.was_app_active = true;
        self.became_active_since_show = false;
        self.popup_opened_at = Some(Instant::now());
        self.enforce_overlay_frames = 4;
        self.focus_search_next_frame = self.tab == UiTab::History && self.preview.is_none();
        self.reload_items();
        if near_cursor {
            macos::position_window_near_cursor();
        }
        macos::unhide_app();
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        macos::bring_to_front_over_fullscreen();
        ctx.request_repaint();
    }

    fn hide_window(&mut self, ctx: &egui::Context) {
        self.dismiss_popup(ctx, true);
    }

    fn dismiss_popup(&mut self, ctx: &egui::Context, restore_focus: bool) {
        let prev_pid = self.prev_frontmost_pid.take();
        self.window_visible = false;
        self.recording_shortcut = false;
        self.confirm_clear = false;
        self.popup_opened_at = None;
        self.became_active_since_show = false;
        self.preview = None;
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        macos::hide_app();
        if restore_focus {
            if let Some(pid) = prev_pid {
                macos::restore_previous_app(pid);
            }
        }
        self.was_app_active = macos::is_app_active();
    }

    fn open_preview(&mut self, ctx: &egui::Context, item: ClipItem) {
        let mut full_texture = None;
        let mut load_error = None;
        if item.kind == ClipKind::Image {
            match self.history.load_full_rgba(&item.content_hash) {
                Ok((w, h, rgba)) => {
                    let image = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
                    full_texture = Some(ctx.load_texture(
                        format!("preview-{}", item.content_hash),
                        image,
                        TextureOptions::LINEAR,
                    ));
                }
                Err(err) => load_error = Some(err),
            }
        }
        let edit_text = if item.kind == ClipKind::Text {
            item.text_content.clone().unwrap_or_default()
        } else {
            String::new()
        };
        self.preview = Some(PreviewState {
            item,
            full_texture,
            load_error,
            zoom: 1.0,
            crop_mode: false,
            crop_rect: [0.0, 0.0, 1.0, 1.0],
            crop_drag_start: None,
            crop_error: None,
            edit_text,
            edit_error: None,
            ai_busy: false,
            ai_action_label: String::new(),
            ai_output: None,
            ai_error: None,
        });
    }

    fn close_preview(&mut self) {
        self.preview = None;
    }

    fn toggle_window(&mut self, ctx: &egui::Context) {
        if self.window_visible {
            self.dismiss_popup(ctx, true);
        } else {
            self.open_popup(ctx, true);
        }
    }

    fn toggle_pause(&mut self) {
        self.settings.monitoring_paused = !self.settings.monitoring_paused;
        if !self.settings.monitoring_paused {
            self.history.sync_change_count();
            self.set_toast("Monitoring resumed");
        } else {
            self.set_toast("Monitoring paused");
        }
        self.history.save_settings(&self.settings);
        self.sync_tray_labels();
    }

    fn sync_tray_labels(&self) {
        if let Some(pause_item) = &self.tray_pause_item {
            pause_item.set_text(if self.settings.monitoring_paused {
                "Resume Monitoring"
            } else {
                "Pause Monitoring"
            });
        }
        if let Some(show_item) = &self.tray_show_item {
            show_item.set_text(show_menu_label(&self.settings));
        }
    }

    fn apply_shortcut_setting(&mut self, candidate: Option<String>) {
        if let Some(ctrl) = self.shortcuts.as_mut() {
            match ctrl.apply(candidate.as_deref()) {
                Ok(()) => {
                    self.settings.shortcut = ctrl.active_shortcut().map(|s| s.display_string());
                    self.history.save_settings(&self.settings);
                    self.shortcut_error = None;
                    self.recording_shortcut = false;
                    self.sync_tray_labels();
                    let msg = match &self.settings.shortcut {
                        Some(s) => format!("Shortcut set to {s}"),
                        None => "Global shortcut disabled".to_string(),
                    };
                    self.set_toast(msg);
                }
                Err(err) => {
                    self.shortcut_error = Some(err);
                    self.recording_shortcut = false;
                }
            }
        }
    }

    fn process_background_events(&mut self, ctx: &egui::Context) {
        if self.pending_initial_show {
            self.pending_initial_show = false;
            self.show_window(ctx);
        }

        if self.enforce_overlay_frames > 0 {
            self.enforce_overlay_frames -= 1;
            macos::configure_fullscreen_overlay();
        }

        let app_active_now = macos::is_app_active();
        if self.window_visible && app_active_now {
            self.became_active_since_show = true;
        } else if self.window_visible
            && !app_active_now
            && self.became_active_since_show
            && !self.recording_shortcut
            && self
                .popup_opened_at
                .is_some_and(|t| t.elapsed() >= Duration::from_millis(350))
        {
            // Clicked outside the popup -> dismiss quietly without pulling focus back.
            self.dismiss_popup(ctx, false);
        } else if !self.window_visible && app_active_now && !self.was_app_active {
            self.open_popup(ctx, false);
        }
        self.was_app_active = app_active_now;

        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_quit {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.hide_window(ctx);
        }

        let pending_hotkeys: Vec<GlobalHotKeyEvent> = self
            .hotkey_events
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        for event in pending_hotkeys {
            if event.state == HotKeyState::Pressed {
                let matches = self
                    .shortcuts
                    .as_ref()
                    .and_then(ShortcutController::active_id)
                    .is_some_and(|id| id == event.id);
                if matches {
                    self.toggle_window(ctx);
                }
            }
        }

        let pending_tray: Vec<TrayIconEvent> = self
            .tray_events
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        for event in pending_tray {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                self.toggle_window(ctx);
            }
        }

        let pending_menu_actions: Vec<MenuId> = self
            .menu_events
            .lock()
            .map(|mut q| q.drain(..).map(|ev| ev.id).collect())
            .unwrap_or_default();
        for id in pending_menu_actions {
            if let Some(ids) = &self.tray_menu_ids {
                if id == ids.show {
                    self.show_window(ctx);
                } else if id == ids.toggle_pause {
                    self.toggle_pause();
                } else if id == ids.settings {
                    self.tab = UiTab::Settings;
                    self.close_preview();
                    self.show_window(ctx);
                } else if id == ids.clear {
                    self.history.clear_unpinned();
                    self.selected_order.clear();
                    self.step_paste_cursor = 0;
                    self.reload_items();
                    if self.cached_stats.pinned_items > 0 {
                        self.set_toast("Cleared unpinned items (pinned kept)");
                    } else {
                        self.set_toast("Clipboard history cleared");
                    }
                } else if id == ids.quit {
                    self.history.flush();
                    self.allow_quit = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }

        // Drain completed background OCR results and persist into SQLite.
        let finished_ocr: Vec<(i64, String)> = self
            .ocr_results
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        if !finished_ocr.is_empty() {
            for (id, text) in finished_ocr {
                self.history.set_ocr_text(id, &text);
                if let Some(pr) = self.preview.as_mut() {
                    if pr.item.id == id {
                        pr.item.ocr_text = if text.is_empty() { None } else { Some(text) };
                    }
                }
            }
            self.reload_items();
            if self.window_visible {
                ctx.request_repaint();
            }
        }

        // Drain completed background AI responses.
        let finished_ai: Vec<(i64, Result<String, String>)> = self
            .ai_results
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        for (id, res) in finished_ai {
            if let Some(pr) = self.preview.as_mut() {
                if pr.item.id == id {
                    pr.ai_busy = false;
                    match res {
                        Ok(out) => {
                            pr.ai_output = Some(out);
                            pr.ai_error = None;
                        }
                        Err(err) => {
                            pr.ai_output = None;
                            pr.ai_error = Some(err);
                        }
                    }
                }
            }
            if self.window_visible {
                ctx.request_repaint();
            }
        }

        let finished_tests: Vec<Result<String, String>> = self
            .ai_test_results
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        for res in finished_tests {
            self.ai_testing = false;
            self.ai_test_status = Some(match res {
                Ok(msg) => (true, msg),
                Err(err) => (false, err),
            });
            if self.window_visible {
                ctx.request_repaint();
            }
        }

        // Drain completed active-source lookups for clipboard copies & screenshots.
        let finished_sources: Vec<(i64, SourceContext)> = self
            .source_results
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        if !finished_sources.is_empty() {
            for (id, source) in finished_sources {
                if let Some(warn) = source.permission_warning.as_ref() {
                    self.automation_warning = Some(warn.clone());
                }
                self.history.apply_source_to_item(id, &source, None);
                if let Some(pr) = self.preview.as_mut() {
                    if pr.item.id == id {
                        pr.item.source_app = source.app_name;
                        pr.item.source_url = source.url;
                        pr.item.source_title = source.title;
                    }
                }
            }
            self.reload_items();
            if self.window_visible {
                ctx.request_repaint();
            }
        }

        // Drain newly detected macOS file-saved screenshots (Desktop / custom location).
        let incoming_shots: Vec<CapturedFileScreenshot> = self
            .file_screenshots
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        if !incoming_shots.is_empty() && !self.settings.monitoring_paused {
            for shot in incoming_shots {
                if let Some(warn) = shot.source.permission_warning.as_ref() {
                    self.automation_warning = Some(warn.clone());
                }
                if let Ok((id, stored_png)) = self.history.import_file_screenshot(
                    &shot.file_path,
                    &shot.source,
                    self.settings.max_items,
                ) {
                    self.spawn_ocr_for_image(ctx, id, stored_png);
                    let src_label = shot
                        .source
                        .app_name
                        .as_deref()
                        .unwrap_or("macOS Screenshot");
                    self.set_toast(format!("Saved screenshot source ({src_label})"));
                }
            }
            self.reload_items();
            if self.window_visible {
                ctx.request_repaint();
            }
        }

        let poll_interval = if self.window_visible {
            Duration::from_millis(150)
        } else {
            Duration::from_millis(250)
        };
        if !self.settings.monitoring_paused && self.last_poll.elapsed() >= poll_interval {
            self.last_poll = Instant::now();
            match self.history.poll_clipboard(
                &mut self.clipboard,
                self.settings.max_items,
                self.settings.auto_skip_secrets,
            ) {
                PollResult::SavedText(id) => {
                    self.spawn_source_capture(ctx, id);
                    self.reload_items();
                    if self.window_visible {
                        ctx.request_repaint();
                    }
                }
                PollResult::SavedImage(id, path) => {
                    self.spawn_source_capture(ctx, id);
                    self.spawn_ocr_for_image(ctx, id, path);
                    self.reload_items();
                    if self.window_visible {
                        ctx.request_repaint();
                    }
                }
                PollResult::SkippedSecret => {
                    self.set_toast("Skipped secret / API key (Privacy Guard)");
                    if self.window_visible {
                        ctx.request_repaint();
                    }
                }
                PollResult::None => {}
            }
        }

        if let Some((_, expires)) = &self.toast {
            if Instant::now() >= *expires {
                self.toast = None;
            }
        }

        ctx.request_repaint_after(poll_interval);
    }

    fn ensure_thumbnails_loaded(&mut self, ctx: &egui::Context) {
        let missing: Vec<String> = self
            .items
            .iter()
            .filter(|i| i.kind == ClipKind::Image && !self.thumb_cache.contains_key(&i.content_hash))
            .map(|i| i.content_hash.clone())
            .collect();

        for hash in missing {
            if let Ok((w, h, rgba)) = self.history.load_thumb_rgba(&hash) {
                let image = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
                let handle =
                    ctx.load_texture(format!("thumb-{hash}"), image, TextureOptions::LINEAR);
                self.thumb_cache.insert(hash, handle);
            }
        }
    }

    fn handle_shortcut_recording(&mut self, ctx: &egui::Context) {
        if !self.recording_shortcut {
            return;
        }
        let mut captured: Option<ParsedShortcut> = None;
        let mut cancel = false;
        ctx.input(|i| {
            for ev in &i.events {
                if let egui::Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } = ev
                {
                    if *key == egui::Key::Escape && !modifiers.any() {
                        cancel = true;
                        break;
                    }
                    if let Some(sc) = egui_event_to_shortcut(*key, *modifiers) {
                        captured = Some(sc);
                        break;
                    }
                }
            }
        });

        if cancel {
            self.recording_shortcut = false;
            self.shortcut_error = None;
        } else if let Some(sc) = captured {
            self.apply_shortcut_setting(Some(sc.display_string()));
        }
    }

    fn render_header(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, p: &Palette) {
        Frame::new()
            .fill(p.bg_chrome)
            .inner_margin(Margin::symmetric(16, 11))
            .stroke(Stroke::new(1.0, p.border))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("ClipMind")
                            .font(FontId::proportional(19.0))
                            .strong()
                            .color(p.text_primary),
                    );
                    ui.add_space(6.0);

                    let (status_text, status_color) = if self.settings.monitoring_paused {
                        ("Paused", p.accent_amber)
                    } else {
                        ("● Live", p.accent_green)
                    };
                    let pill = egui::Button::new(
                        RichText::new(status_text)
                            .size(11.5)
                            .strong()
                            .color(status_color),
                    )
                    .fill(status_color.linear_multiply(if p.is_dark { 0.16 } else { 0.12 }))
                    .stroke(Stroke::new(1.0, status_color.linear_multiply(0.45)))
                    .corner_radius(CornerRadius::same(12));
                    if ui
                        .add(pill)
                        .on_hover_text("Click to pause or resume background clipboard capture")
                        .clicked()
                    {
                        self.toggle_pause();
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let settings_btn = tab_button("Settings", self.tab == UiTab::Settings, p);
                        if ui.add(settings_btn).clicked() {
                            self.tab = UiTab::Settings;
                            self.confirm_clear = false;
                            self.close_preview();
                        }
                        let history_btn = tab_button("History", self.tab == UiTab::History, p);
                        if ui.add(history_btn).clicked() {
                            self.tab = UiTab::History;
                            self.recording_shortcut = false;
                            self.reload_items();
                        }

                        // Compact theme cycle button
                        let theme_label = match self.settings.theme {
                            ThemeMode::System => "Auto",
                            ThemeMode::Dark => "Dark",
                            ThemeMode::Light => "Light",
                        };
                        let theme_btn = egui::Button::new(
                            RichText::new(theme_label)
                                .size(11.5)
                                .color(p.text_secondary),
                        )
                        .fill(p.bg_button_subtle)
                        .stroke(Stroke::new(1.0, p.border))
                        .corner_radius(CornerRadius::same(8));
                        if ui
                            .add(theme_btn)
                            .on_hover_text("Switch theme: Auto (System) → Light → Dark")
                            .clicked()
                        {
                            self.cycle_theme(ctx);
                        }
                    });
                });
            });
    }

    fn render_history_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, p: &Palette) {
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.preview.is_some() {
                self.close_preview();
            } else if !self.search.is_empty() {
                self.search.clear();
                self.reload_items();
            } else {
                self.hide_window(ctx);
                return;
            }
        }

        if self.preview.is_some() {
            self.render_preview_panel(ui, ctx, p);
            return;
        }

        // Search & filter bar
        Frame::new()
            .fill(p.bg_app)
            .inner_margin(Margin::symmetric(16, 11))
            .show(ui, |ui| {
                Frame::new()
                    .fill(p.bg_input)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Search").size(12.0).color(p.text_muted));
                            let search_w = if self.search.is_empty() {
                                ui.available_width().max(80.0)
                            } else {
                                (ui.available_width() - 24.0).max(80.0)
                            };
                            let response = ui.add(
                                egui::TextEdit::singleline(&mut self.search)
                                    .frame(Frame::NONE)
                                    .desired_width(search_w)
                                    .text_color(p.text_primary)
                                    .hint_text(
                                        RichText::new("Search text & text inside screenshots…")
                                            .color(p.text_muted),
                                    ),
                            );
                            if self.focus_search_next_frame {
                                response.request_focus();
                                self.focus_search_next_frame = false;
                            }
                            if response.changed() {
                                self.reload_items();
                            }
                            if !self.search.is_empty()
                                && ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("×").size(15.0).color(p.text_secondary),
                                        )
                                        .frame(false),
                                    )
                                    .clicked()
                            {
                                self.search.clear();
                                self.reload_items();
                            }
                        });
                    });

                ui.add_space(9.0);

                ui.horizontal(|ui| {
                    for (f, label) in [
                        (
                            HistoryFilter::All,
                            format!("All ({})", self.cached_stats.total_items),
                        ),
                        (
                            HistoryFilter::Pinned,
                            format!("Pinned ({})", self.cached_stats.pinned_items),
                        ),
                        (
                            HistoryFilter::Text,
                            format!("Text ({})", self.cached_stats.text_items),
                        ),
                        (
                            HistoryFilter::Images,
                            format!("Images ({})", self.cached_stats.image_items),
                        ),
                    ] {
                        let active = self.filter == f;
                        let active_color = if f == HistoryFilter::Pinned {
                            p.accent_amber
                        } else {
                            p.accent_blue
                        };
                        let btn = egui::Button::new(
                            RichText::new(label)
                                .size(11.5)
                                .strong()
                                .color(if active {
                                    if p.is_dark {
                                        p.text_primary
                                    } else {
                                        active_color
                                    }
                                } else {
                                    p.text_secondary
                                }),
                        )
                        .fill(if active {
                            active_color.linear_multiply(if p.is_dark { 0.24 } else { 0.12 })
                        } else {
                            p.bg_card
                        })
                        .stroke(Stroke::new(
                            1.0,
                            if active { active_color } else { p.border },
                        ))
                        .corner_radius(CornerRadius::same(10));
                        if ui.add(btn).clicked() {
                            self.filter = f;
                            self.reload_items();
                        }
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!(
                                "{} / {} max",
                                self.cached_stats.total_items, self.settings.max_items
                            ))
                            .size(11.0)
                            .color(p.text_muted),
                        );
                    });
                });
            });

        // Sticky Ordered Bundle Action Bar
        if !self.selected_order.is_empty() {
            let count = self.selected_order.len();
            let order_summary = if count <= 6 {
                (1..=count)
                    .map(|n| n.to_string())
                    .collect::<Vec<_>>()
                    .join(" → ")
            } else {
                format!("1 → 2 → … → {count}")
            };
            let cursor_display = (self.step_paste_cursor % count) + 1;

            let mut do_bundle_copy = false;
            let mut do_step_copy = false;
            let mut do_clear_selection = false;

            Frame::new()
                .fill(p.accent_blue.linear_multiply(if p.is_dark { 0.16 } else { 0.10 }))
                .stroke(Stroke::new(1.0, p.accent_blue.linear_multiply(0.45)))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(12, 8))
                .outer_margin(Margin::symmetric(16, 4))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("{count} selected"))
                                .size(12.0)
                                .strong()
                                .color(p.text_primary),
                        );
                        ui.label(
                            RichText::new(format!("({order_summary})"))
                                .size(11.0)
                                .strong()
                                .color(p.accent_blue_text),
                        );

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(secondary_button("Clear", p)).clicked() {
                                do_clear_selection = true;
                            }

                            let step_btn = egui::Button::new(
                                RichText::new(format!("Step Copy ({cursor_display}/{count})"))
                                    .size(11.5)
                                    .color(p.text_primary),
                            )
                            .fill(p.bg_card)
                            .stroke(Stroke::new(1.0, p.border))
                            .corner_radius(CornerRadius::same(7));
                            if ui
                                .add(step_btn)
                                .on_hover_text("Load items one by one in order (1, 2, 3…)")
                                .clicked()
                            {
                                do_step_copy = true;
                            }

                            let bundle_btn = egui::Button::new(
                                RichText::new(format!("Bundle Copy ({count})"))
                                    .size(11.5)
                                    .strong()
                                    .color(p.on_accent),
                            )
                            .fill(p.accent_blue)
                            .corner_radius(CornerRadius::same(7));
                            if ui
                                .add(bundle_btn)
                                .on_hover_text(
                                    "Copy all selected items together in order for Cmd+V paste",
                                )
                                .clicked()
                            {
                                do_bundle_copy = true;
                            }
                        });
                    });
                });

            if do_clear_selection {
                self.selected_order.clear();
                self.step_paste_cursor = 0;
            } else if do_bundle_copy {
                match self
                    .history
                    .bundle_copy(&self.selected_order, &mut self.clipboard)
                {
                    Ok(BundleCopyOutcome::Files(n)) => {
                        self.set_toast(format!("Bundled {n} files (1→{n}) — press Cmd+V!"));
                        if self.settings.hide_after_copy {
                            self.hide_window(ctx);
                        }
                    }
                    Ok(BundleCopyOutcome::TextJoined(n)) => {
                        self.set_toast(format!("Copied {n} text items in order (1→{n})!"));
                        if self.settings.hide_after_copy {
                            self.hide_window(ctx);
                        }
                    }
                    Err(err) => self.set_toast(format!("Bundle failed: {err}")),
                }
            } else if do_step_copy {
                let idx = self.step_paste_cursor % self.selected_order.len();
                let item_id = self.selected_order[idx];
                if let Some(item) = self.history.get_item_by_id(item_id) {
                    match self.history.restore_item(&item, &mut self.clipboard) {
                        Ok(()) => {
                            let step_num = idx + 1;
                            let total = self.selected_order.len();
                            self.step_paste_cursor = (idx + 1) % total;
                            self.set_toast(format!("Copied #{step_num} of {total} — press Cmd+V!"));
                        }
                        Err(err) => self.set_toast(format!("Step copy failed: {err}")),
                    }
                }
            }
        }

        self.ensure_thumbnails_loaded(ctx);

        let mut action: Option<CardAction> = None;
        // Reserve horizontal space for outer margins (16 left + 16 right) and scrollbar (~12px)
        // so cards and action buttons NEVER clip past the right edge of the window.
        let card_outer_w = (ui.available_width() - 44.0).max(260.0);

        egui::ScrollArea::vertical()
            .id_salt("history_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Frame::new()
                    .inner_margin(Margin {
                        left: 16,
                        right: 16,
                        top: 4,
                        bottom: 10,
                    })
                    .show(ui, |ui| {
                        ui.set_max_width(card_outer_w);
                        if self.items.is_empty() {
                            ui.add_space(64.0);
                            ui.vertical_centered(|ui| {
                                let title = if self.filter == HistoryFilter::Pinned {
                                    "No pinned items yet"
                                } else if !self.search.trim().is_empty() {
                                    "No matching items"
                                } else if self.settings.monitoring_paused {
                                    "Monitoring is paused"
                                } else {
                                    "Your clipboard history is empty"
                                };
                                let subtitle = if self.filter == HistoryFilter::Pinned {
                                    "Click 'Pin' on any text or image card to keep it at the top."
                                } else if !self.search.trim().is_empty() {
                                    "Try a different search term or clear the filter."
                                } else if self.settings.monitoring_paused {
                                    "Click 'Paused' above to resume saving copied items."
                                } else {
                                    "Copy any text or image (Cmd+C) up to 10 MB — it saves automatically."
                                };
                                ui.label(
                                    RichText::new(title)
                                        .size(15.0)
                                        .strong()
                                        .color(p.text_primary),
                                );
                                ui.add_space(6.0);
                                ui.label(RichText::new(subtitle).size(12.5).color(p.text_muted));
                            });
                            return;
                        }

                        for (idx, item) in self.items.iter().enumerate() {
                            let thumb_tex = if item.kind == ClipKind::Image {
                                self.thumb_cache.get(&item.content_hash)
                            } else {
                                None
                            };
                            let order_num = self
                                .selected_order
                                .iter()
                                .position(|&id| id == item.id)
                                .map(|pos| pos + 1);

                            if let Some(card_action) = draw_clip_card(
                                ui,
                                idx,
                                item,
                                thumb_tex,
                                order_num,
                                card_outer_w,
                                self.settings.mask_secrets,
                                !self.search.trim().is_empty(),
                                p,
                            ) {
                                action = Some(card_action);
                            }
                            ui.add_space(8.0);
                        }
                    });
            });

        if let Some(act) = action {
            match act {
                CardAction::TogglePin(id, new_pinned) => {
                    self.history.set_pinned(id, new_pinned);
                    self.reload_items();
                    self.set_toast(if new_pinned {
                        "Pinned to top"
                    } else {
                        "Unpinned item"
                    });
                }
                CardAction::ToggleSelect(id) => {
                    if let Some(pos) = self.selected_order.iter().position(|&x| x == id) {
                        self.selected_order.remove(pos);
                        if self.step_paste_cursor >= self.selected_order.len() {
                            self.step_paste_cursor = 0;
                        }
                    } else {
                        self.selected_order.push(id);
                    }
                }
                CardAction::Delete(id) => {
                    self.selected_order.retain(|&x| x != id);
                    if self.step_paste_cursor >= self.selected_order.len() {
                        self.step_paste_cursor = 0;
                    }
                    if let Some(removed_hash) = self.history.delete_item(id) {
                        self.thumb_cache.remove(&removed_hash);
                    }
                    self.reload_items();
                    self.set_toast("Item deleted");
                }
                CardAction::Copy(idx) => {
                    if let Some(item) = self.items.get(idx).cloned() {
                        match self.history.restore_item(&item, &mut self.clipboard) {
                            Ok(()) => {
                                self.set_toast("Copied to clipboard!");
                                if self.settings.hide_after_copy {
                                    self.hide_window(ctx);
                                }
                            }
                            Err(err) => self.set_toast(format!("Copy failed: {err}")),
                        }
                    }
                }
                CardAction::Preview(idx) => {
                    if let Some(item) = self.items.get(idx).cloned() {
                        self.open_preview(ctx, item);
                    }
                }
            }
        }
    }

    fn render_preview_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, p: &Palette) {
        let Some(preview) = self.preview.as_mut() else {
            return;
        };

        let mut do_close = false;
        let mut do_copy = false;
        let mut do_toggle_pin = false;
        let mut do_delete = false;
        let mut do_save_crop: Option<bool> = None; // Some(also_copy)
        let mut do_save_text: Option<bool> = None; // Some(also_copy)
        let mut do_copy_ocr = false;
        let mut do_rescan_ocr = false;
        let mut do_open_source = false;
        let mut do_ai_action: Option<(AiAction, String)> = None;
        let mut do_apply_ai: Option<String> = None;
        let mut do_copy_ai: Option<String> = None;

        // Trackpad pinch / Cmd+Scroll zoom inside Preview
        if preview.item.kind == ClipKind::Image {
            let zoom_delta = ctx.input(|i| i.zoom_delta());
            if (zoom_delta - 1.0).abs() > 0.001 {
                preview.zoom = (preview.zoom * zoom_delta).clamp(0.25, 4.0);
            }
        }

        let item_snapshot = preview.item.clone();
        let text_dirty = item_snapshot.kind == ClipKind::Text
            && preview.edit_text != item_snapshot.text_content.as_deref().unwrap_or("");
        let img_res = preview
            .full_texture
            .as_ref()
            .map(TextureHandle::resolution_vec2);

        Frame::new()
            .fill(p.bg_app)
            .inner_margin(Margin::symmetric(16, 12))
            .show(ui, |ui| {
                // Header bar
                Frame::new()
                    .fill(p.bg_card)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (badge, color) = match item_snapshot.kind {
                                ClipKind::Text => ("TEXT PREVIEW", p.accent_blue),
                                ClipKind::Image => ("IMAGE PREVIEW", p.accent_green),
                            };
                            Frame::new()
                                .fill(color.linear_multiply(if p.is_dark { 0.18 } else { 0.12 }))
                                .corner_radius(CornerRadius::same(5))
                                .inner_margin(Margin::symmetric(6, 2))
                                .show(ui, |ui| {
                                    ui.label(RichText::new(badge).size(9.5).strong().color(color));
                                });
                            if item_snapshot.pinned {
                                Frame::new()
                                    .fill(p.accent_amber.linear_multiply(0.18))
                                    .corner_radius(CornerRadius::same(5))
                                    .inner_margin(Margin::symmetric(6, 2))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new("PINNED")
                                                .size(9.5)
                                                .strong()
                                                .color(p.accent_amber),
                                        );
                                    });
                            }

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.add(secondary_button("Back", p)).clicked() {
                                    do_close = true;
                                }
                                let del_btn = egui::Button::new(
                                    RichText::new("Delete").size(11.0).color(p.accent_red),
                                )
                                .fill(p.accent_red.linear_multiply(0.12))
                                .stroke(Stroke::new(1.0, p.accent_red.linear_multiply(0.35)))
                                .corner_radius(CornerRadius::same(6));
                                if ui.add(del_btn).clicked() {
                                    do_delete = true;
                                }
                                let pin_label = if item_snapshot.pinned { "Unpin" } else { "Pin" };
                                let pin_btn = egui::Button::new(
                                    RichText::new(pin_label).size(11.0).color(
                                        if item_snapshot.pinned {
                                            p.accent_amber
                                        } else {
                                            p.text_primary
                                        },
                                    ),
                                )
                                .fill(if item_snapshot.pinned {
                                    p.accent_amber.linear_multiply(0.18)
                                } else {
                                    p.bg_button_subtle
                                })
                                .stroke(Stroke::new(
                                    1.0,
                                    if item_snapshot.pinned {
                                        p.accent_amber.linear_multiply(0.55)
                                    } else {
                                        p.border
                                    },
                                ))
                                .corner_radius(CornerRadius::same(6));
                                if ui.add(pin_btn).clicked() {
                                    do_toggle_pin = true;
                                }
                                let copy_btn = egui::Button::new(
                                    RichText::new("Copy")
                                        .size(11.0)
                                        .strong()
                                        .color(p.on_accent),
                                )
                                .fill(p.accent_blue)
                                .corner_radius(CornerRadius::same(6));
                                if ui.add(copy_btn).clicked() {
                                    do_copy = true;
                                }
                            });
                        });
                    });

                // Text Edit toolbar
                if item_snapshot.kind == ClipKind::Text {
                    ui.add_space(8.0);
                    Frame::new()
                        .fill(p.bg_card)
                        .stroke(Stroke::new(1.0, p.border))
                        .corner_radius(CornerRadius::same(9))
                        .inner_margin(Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                if text_dirty {
                                    ui.label(
                                        RichText::new("● Unsaved changes")
                                            .size(11.5)
                                            .strong()
                                            .color(p.accent_amber),
                                    );
                                } else {
                                    ui.label(
                                        RichText::new("Edit directly below")
                                            .size(11.5)
                                            .color(p.text_muted),
                                    );
                                }

                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let save_copy_btn = egui::Button::new(
                                        RichText::new("Save & Copy")
                                            .size(11.5)
                                            .strong()
                                            .color(if text_dirty {
                                                p.on_accent
                                            } else {
                                                p.text_muted
                                            }),
                                    )
                                    .fill(if text_dirty {
                                        p.accent_blue
                                    } else {
                                        p.bg_button_subtle
                                    })
                                    .corner_radius(CornerRadius::same(6));
                                    if ui
                                        .add_enabled(text_dirty, save_copy_btn)
                                        .on_hover_text("Save edits to history and copy to clipboard")
                                        .clicked()
                                    {
                                        do_save_text = Some(true);
                                    }

                                    let save_btn = egui::Button::new(
                                        RichText::new("Save")
                                            .size(11.5)
                                            .strong()
                                            .color(if text_dirty {
                                                p.on_accent
                                            } else {
                                                p.text_muted
                                            }),
                                    )
                                    .fill(if text_dirty {
                                        p.accent_green
                                    } else {
                                        p.bg_button_subtle
                                    })
                                    .corner_radius(CornerRadius::same(6));
                                    if ui
                                        .add_enabled(text_dirty, save_btn)
                                        .on_hover_text("Save edits to this history item")
                                        .clicked()
                                    {
                                        do_save_text = Some(false);
                                    }

                                    if ui
                                        .add_enabled(text_dirty, small_tool_btn("Revert", p))
                                        .on_hover_text("Discard unsaved edits")
                                        .clicked()
                                    {
                                        preview.edit_text = item_snapshot
                                            .text_content
                                            .clone()
                                            .unwrap_or_default();
                                        preview.edit_error = None;
                                    }
                                });
                            });
                        });
                }

                // Image Zoom & Crop toolbar
                if item_snapshot.kind == ClipKind::Image {
                    ui.add_space(8.0);
                    Frame::new()
                        .fill(p.bg_card)
                        .stroke(Stroke::new(1.0, p.border))
                        .corner_radius(CornerRadius::same(9))
                        .inner_margin(Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("Zoom:").size(11.5).color(p.text_muted));
                                if ui.add(small_tool_btn("−", p)).clicked() {
                                    preview.zoom = (preview.zoom - 0.25).max(0.25);
                                }
                                ui.label(
                                    RichText::new(format!("{}%", (preview.zoom * 100.0).round() as i32))
                                        .size(11.5)
                                        .strong()
                                        .color(p.text_primary),
                                );
                                if ui.add(small_tool_btn("+", p)).clicked() {
                                    preview.zoom = (preview.zoom + 0.25).min(4.0);
                                }
                                if ui.add(small_tool_btn("Fit", p)).clicked() {
                                    preview.zoom = 1.0;
                                }

                                ui.separator();

                                let crop_btn = egui::Button::new(
                                    RichText::new(if preview.crop_mode { "Crop: ON" } else { "Crop" })
                                        .size(11.5)
                                        .strong()
                                        .color(if preview.crop_mode {
                                            p.on_accent
                                        } else {
                                            p.text_primary
                                        }),
                                )
                                .fill(if preview.crop_mode {
                                    p.accent_blue
                                } else {
                                    p.bg_button_subtle
                                })
                                .stroke(Stroke::new(
                                    1.0,
                                    if preview.crop_mode {
                                        p.accent_blue
                                    } else {
                                        p.border
                                    },
                                ))
                                .corner_radius(CornerRadius::same(6));
                                if ui.add(crop_btn).clicked() {
                                    preview.crop_mode = !preview.crop_mode;
                                    preview.crop_error = None;
                                    if preview.crop_mode {
                                        // Fit image cleanly while cropping so dragging is easy.
                                        preview.zoom = 1.0;
                                    }
                                }

                                if preview.crop_mode {
                                    if ui.add(small_tool_btn("Full", p)).clicked() {
                                        preview.reset_crop();
                                    }
                                    if ui.add(small_tool_btn("80%", p)).clicked() {
                                        preview.crop_rect = [0.1, 0.1, 0.9, 0.9];
                                        preview.crop_error = None;
                                    }
                                    if let Some(sz) = img_res {
                                        if ui.add(small_tool_btn("16:9", p)).clicked() {
                                            preview.set_aspect_crop(sz.x, sz.y, 16.0 / 9.0);
                                        }
                                        if ui.add(small_tool_btn("4:3", p)).clicked() {
                                            preview.set_aspect_crop(sz.x, sz.y, 4.0 / 3.0);
                                        }
                                        if ui.add(small_tool_btn("1:1", p)).clicked() {
                                            preview.set_aspect_crop(sz.x, sz.y, 1.0);
                                        }
                                    }

                                    let can_save = preview.is_cropped();
                                    let save_btn = egui::Button::new(
                                        RichText::new("Save Crop")
                                            .size(11.5)
                                            .strong()
                                            .color(if can_save {
                                                p.on_accent
                                            } else {
                                                p.text_muted
                                            }),
                                    )
                                    .fill(if can_save {
                                        p.accent_green
                                    } else {
                                        p.bg_button_subtle
                                    })
                                    .corner_radius(CornerRadius::same(6));
                                    if ui
                                        .add_enabled(can_save, save_btn)
                                        .on_hover_text("Save cropped image as a new history item")
                                        .clicked()
                                    {
                                        do_save_crop = Some(false);
                                    }

                                    let save_copy_btn = egui::Button::new(
                                        RichText::new("Crop & Copy")
                                            .size(11.5)
                                            .strong()
                                            .color(if can_save {
                                                p.on_accent
                                            } else {
                                                p.text_muted
                                            }),
                                    )
                                    .fill(if can_save {
                                        p.accent_blue
                                    } else {
                                        p.bg_button_subtle
                                    })
                                    .corner_radius(CornerRadius::same(6));
                                    if ui
                                        .add_enabled(can_save, save_copy_btn)
                                        .on_hover_text("Save cropped copy and copy it to clipboard")
                                        .clicked()
                                    {
                                        do_save_crop = Some(true);
                                    }
                                }

                                if !preview.crop_mode {
                                    let has_ocr = item_snapshot
                                        .ocr_text
                                        .as_deref()
                                        .is_some_and(|s| !s.trim().is_empty());
                                    if has_ocr {
                                        let ocr_btn = egui::Button::new(
                                            RichText::new("Copy Text (OCR)")
                                                .size(11.0)
                                                .strong()
                                                .color(p.on_accent),
                                        )
                                        .fill(p.accent_green)
                                        .corner_radius(CornerRadius::same(6));
                                        if ui
                                            .add(ocr_btn)
                                            .on_hover_text("Copy text extracted from this image")
                                            .clicked()
                                        {
                                            do_copy_ocr = true;
                                        }
                                    }
                                    if ui
                                        .add(small_tool_btn("Scan OCR", p))
                                        .on_hover_text("Re-run on-device OCR on this image")
                                        .clicked()
                                    {
                                        do_rescan_ocr = true;
                                    }
                                    if item_snapshot.source_url.is_some()
                                        || item_snapshot.source_file_path.is_some()
                                    {
                                        if ui
                                            .add(small_tool_btn("Open Source", p))
                                            .on_hover_text(
                                                "Open the original browser tab, Finder folder, or kMDItemWhereFroms link",
                                            )
                                            .clicked()
                                        {
                                            do_open_source = true;
                                        }
                                    }
                                }
                            });
                        });
                }

                ui.add_space(6.0);

                // Metadata readout
                let detail_meta = match item_snapshot.kind {
                    ClipKind::Text => {
                        let text = preview.edit_text.as_str();
                        format!(
                            "{} chars  •  {}  •  {} lines  •  Esc to return",
                            text.chars().count(),
                            format_bytes_u64(text.len() as u64),
                            text.lines().count().max(1),
                        )
                    }
                    ClipKind::Image => {
                        let (w, h) = (
                            item_snapshot.image_width.unwrap_or(0),
                            item_snapshot.image_height.unwrap_or(0),
                        );
                        if preview.crop_mode {
                            let (x0, y0, x1, y1) = preview.normalized_crop();
                            let cw = ((x1 - x0) * w as f32).round() as u32;
                            let ch = ((y1 - y0) * h as f32).round() as u32;
                            format!(
                                "Drag on image to crop  •  Selection: {cw} × {ch} px (original {w} × {h} px)"
                            )
                        } else {
                            format!(
                                "{w} × {h} px  •  {} PNG  •  Pinch or use +/- to zoom  •  Esc to return",
                                format_bytes_u64(item_snapshot.byte_size as u64)
                            )
                        }
                    }
                };
                ui.label(RichText::new(detail_meta).size(11.0).color(p.text_muted));
                if let Some(err) = preview.crop_error.as_deref() {
                    ui.label(RichText::new(err).size(11.0).color(p.accent_red));
                }
                if let Some(err) = preview.edit_error.as_deref() {
                    ui.label(RichText::new(err).size(11.0).color(p.accent_red));
                }
                ui.add_space(6.0);

                // Preview body
                // Instant 0-MB transforms (Text) + optional AI toolbar (Text & OCR images)
                let ai_source_text: Option<String> = match item_snapshot.kind {
                    ClipKind::Text => Some(preview.edit_text.clone()),
                    ClipKind::Image => item_snapshot
                        .ocr_text
                        .clone()
                        .filter(|s| !s.trim().is_empty()),
                };

                if item_snapshot.kind == ClipKind::Text {
                    let cls = classifier::classify_text(&preview.edit_text);
                    Frame::new()
                        .fill(p.bg_card)
                        .stroke(Stroke::new(1.0, p.border))
                        .corner_radius(CornerRadius::same(9))
                        .inner_margin(Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("Tools:").size(11.0).color(p.text_muted));
                                if cls.tag == Some(AutoTag::Json) {
                                    if ui.add(small_tool_btn("Format JSON", p)).clicked() {
                                        match ai::format_json(&preview.edit_text) {
                                            Ok(out) => {
                                                preview.edit_text = out;
                                                preview.edit_error = None;
                                            }
                                            Err(err) => preview.edit_error = Some(err),
                                        }
                                    }
                                    if ui.add(small_tool_btn("Minify", p)).clicked() {
                                        match ai::minify_json(&preview.edit_text) {
                                            Ok(out) => {
                                                preview.edit_text = out;
                                                preview.edit_error = None;
                                            }
                                            Err(err) => preview.edit_error = Some(err),
                                        }
                                    }
                                }
                                if cls.tag == Some(AutoTag::Url) {
                                    if ui
                                        .add(small_tool_btn("Clean URL", p))
                                        .on_hover_text("Strip utm_*, fbclid, gclid, etc. tracking params")
                                        .clicked()
                                    {
                                        preview.edit_text = ai::clean_url(&preview.edit_text);
                                    }
                                }
                                if ui.add(small_tool_btn("Trim", p)).clicked() {
                                    preview.edit_text = ai::trim_whitespace(&preview.edit_text);
                                }
                                if ui.add(small_tool_btn("Title", p)).clicked() {
                                    preview.edit_text = ai::to_title_case(&preview.edit_text);
                                }
                                if ui.add(small_tool_btn("UPPER", p)).clicked() {
                                    preview.edit_text = preview.edit_text.to_uppercase();
                                }
                                if ui.add(small_tool_btn("lower", p)).clicked() {
                                    preview.edit_text = preview.edit_text.to_lowercase();
                                }
                                if ui
                                    .add(small_tool_btn("Quick Sum", p))
                                    .on_hover_text("Instant offline 0-MB summary (no model or API needed)")
                                    .clicked()
                                {
                                    preview.ai_output = Some(ai::quick_summary(&preview.edit_text, 3));
                                    preview.ai_error = None;
                                    preview.ai_action_label = "Quick Summary (0 MB Offline)".to_string();
                                }
                            });
                        });
                    ui.add_space(6.0);
                }

                if let Some(src_text) = ai_source_text {
                    let provider_badge = match self.settings.ai_provider {
                        AiProvider::Off => "AI (Off)",
                        AiProvider::Ollama => "AI • Ollama",
                        AiProvider::Gemini => "AI • Gemini",
                        AiProvider::OpenAi => "AI • API",
                    };
                    Frame::new()
                        .fill(p.bg_card)
                        .stroke(Stroke::new(1.0, p.border))
                        .corner_radius(CornerRadius::same(9))
                        .inner_margin(Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(provider_badge)
                                        .size(11.0)
                                        .strong()
                                        .color(if self.settings.ai_provider == AiProvider::Off {
                                            p.text_muted
                                        } else {
                                            p.accent_blue_text
                                        }),
                                );
                                for action in [
                                    AiAction::Summarize,
                                    AiAction::Rewrite,
                                    AiAction::FixGrammar,
                                    AiAction::ExplainCode,
                                ] {
                                    let btn = small_tool_btn(action.label(), p);
                                    if ui
                                        .add_enabled(!preview.ai_busy, btn)
                                        .on_hover_text(if self.settings.ai_provider == AiProvider::Off {
                                            "Click to configure Ollama or API key in Settings → AI"
                                        } else {
                                            "Run AI action on demand (never sends automatically)"
                                        })
                                        .clicked()
                                    {
                                        do_ai_action = Some((action, src_text.clone()));
                                    }
                                }
                                if preview.ai_busy {
                                    ui.label(
                                        RichText::new(format!("Running {}…", preview.ai_action_label))
                                            .size(11.0)
                                            .color(p.accent_amber),
                                    );
                                }
                            });

                            if let Some(err) = preview.ai_error.as_deref() {
                                ui.add_space(4.0);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(err).size(11.0).color(p.accent_red),
                                    )
                                    .wrap(),
                                );
                            }

                            if let Some(out) = preview.ai_output.clone() {
                                ui.add_space(6.0);
                                Frame::new()
                                    .fill(p.bg_input)
                                    .stroke(Stroke::new(1.0, p.accent_blue.linear_multiply(0.5)))
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(Margin::same(8))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(&preview.ai_action_label)
                                                    .size(10.5)
                                                    .strong()
                                                    .color(p.accent_blue_text),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    if ui
                                                        .add(small_tool_btn("Dismiss", p))
                                                        .clicked()
                                                    {
                                                        preview.ai_output = None;
                                                    }
                                                    if ui
                                                        .add(small_tool_btn("Copy Result", p))
                                                        .clicked()
                                                    {
                                                        do_copy_ai = Some(out.clone());
                                                    }
                                                    if item_snapshot.kind == ClipKind::Text
                                                        && ui
                                                            .add(small_tool_btn("Apply to Editor", p))
                                                            .clicked()
                                                    {
                                                        do_apply_ai = Some(out.clone());
                                                    }
                                                },
                                            );
                                        });
                                        ui.add_space(4.0);
                                        egui::ScrollArea::vertical()
                                            .id_salt("ai_result_scroll")
                                            .max_height(130.0)
                                            .show(ui, |ui| {
                                                let mut readonly = out.as_str();
                                                ui.add(
                                                    egui::TextEdit::multiline(&mut readonly)
                                                        .frame(Frame::NONE)
                                                        .desired_width(ui.available_width())
                                                        .font(FontId::proportional(12.0))
                                                        .text_color(p.text_primary)
                                                        .interactive(true),
                                                );
                                            });
                                    });
                            }
                        });
                    ui.add_space(6.0);
                }

                // Preview body
                Frame::new()
                    .fill(p.bg_input)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(CornerRadius::same(11))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        let avail = ui.available_size();
                        egui::ScrollArea::both()
                            .id_salt("preview_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| match item_snapshot.kind {
                                ClipKind::Text => {
                                    let min_rows = ((avail.y - 24.0) / 18.0).max(8.0) as usize;
                                    let resp = ui.add(
                                        egui::TextEdit::multiline(&mut preview.edit_text)
                                            .frame(Frame::NONE)
                                            .desired_width((avail.x - 20.0).max(200.0))
                                            .desired_rows(min_rows)
                                            .font(FontId::monospace(12.5))
                                            .text_color(p.text_primary)
                                            .hint_text(
                                                RichText::new("Type or paste text…")
                                                    .color(p.text_muted),
                                            ),
                                    );
                                    if resp.changed() {
                                        preview.edit_error = None;
                                    }
                                }
                                ClipKind::Image => {
                                    if let Some(tex) = preview.full_texture.as_ref() {
                                        let size = tex.resolution_vec2();
                                        let fit_w = (avail.x - 20.0).max(120.0);
                                        let fit_h = (avail.y - 20.0).max(120.0);
                                        let base_scale = (fit_w / size.x.max(1.0))
                                            .min(fit_h / size.y.max(1.0))
                                            .min(1.0);
                                        let draw_size = size * (base_scale * preview.zoom);

                                        let sense = if preview.crop_mode {
                                            Sense::click_and_drag()
                                        } else {
                                            Sense::hover()
                                        };
                                        let (img_rect, img_resp) =
                                            ui.allocate_exact_size(draw_size, sense);
                                        ui.painter().image(
                                            tex.id(),
                                            img_rect,
                                            Rect::from_min_max(
                                                Pos2::new(0.0, 0.0),
                                                Pos2::new(1.0, 1.0),
                                            ),
                                            Color32::WHITE,
                                        );

                                        if preview.crop_mode {
                                            if img_resp.hovered() {
                                                ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
                                            }
                                            if img_resp.drag_started() {
                                                if let Some(pos) = img_resp.interact_pointer_pos() {
                                                    let nx = ((pos.x - img_rect.left())
                                                        / img_rect.width().max(1.0))
                                                    .clamp(0.0, 1.0);
                                                    let ny = ((pos.y - img_rect.top())
                                                        / img_rect.height().max(1.0))
                                                    .clamp(0.0, 1.0);
                                                    preview.crop_drag_start = Some([nx, ny]);
                                                    preview.crop_rect = [nx, ny, nx, ny];
                                                    preview.crop_error = None;
                                                }
                                            }
                                            if img_resp.dragged() {
                                                if let (Some(start), Some(pos)) = (
                                                    preview.crop_drag_start,
                                                    img_resp.interact_pointer_pos(),
                                                ) {
                                                    let nx = ((pos.x - img_rect.left())
                                                        / img_rect.width().max(1.0))
                                                    .clamp(0.0, 1.0);
                                                    let ny = ((pos.y - img_rect.top())
                                                        / img_rect.height().max(1.0))
                                                    .clamp(0.0, 1.0);
                                                    preview.crop_rect = [start[0], start[1], nx, ny];
                                                }
                                            }
                                            if img_resp.drag_stopped() {
                                                preview.crop_drag_start = None;
                                                let (x0, y0, x1, y1) = preview.normalized_crop();
                                                if (x1 - x0) < 0.01 || (y1 - y0) < 0.01 {
                                                    preview.reset_crop();
                                                } else {
                                                    preview.crop_rect = [x0, y0, x1, y1];
                                                }
                                            }

                                            // Draw dimmed outside scrim + crisp crop border
                                            let (x0, y0, x1, y1) = preview.normalized_crop();
                                            let crop_px = Rect::from_min_max(
                                                Pos2::new(
                                                    img_rect.left() + x0 * img_rect.width(),
                                                    img_rect.top() + y0 * img_rect.height(),
                                                ),
                                                Pos2::new(
                                                    img_rect.left() + x1 * img_rect.width(),
                                                    img_rect.top() + y1 * img_rect.height(),
                                                ),
                                            );
                                            let painter = ui.painter();
                                            // Top, bottom, left, right scrims
                                            painter.rect_filled(
                                                Rect::from_min_max(
                                                    img_rect.min,
                                                    Pos2::new(img_rect.right(), crop_px.top()),
                                                ),
                                                CornerRadius::ZERO,
                                                p.crop_scrim,
                                            );
                                            painter.rect_filled(
                                                Rect::from_min_max(
                                                    Pos2::new(img_rect.left(), crop_px.bottom()),
                                                    img_rect.max,
                                                ),
                                                CornerRadius::ZERO,
                                                p.crop_scrim,
                                            );
                                            painter.rect_filled(
                                                Rect::from_min_max(
                                                    Pos2::new(img_rect.left(), crop_px.top()),
                                                    Pos2::new(crop_px.left(), crop_px.bottom()),
                                                ),
                                                CornerRadius::ZERO,
                                                p.crop_scrim,
                                            );
                                            painter.rect_filled(
                                                Rect::from_min_max(
                                                    Pos2::new(crop_px.right(), crop_px.top()),
                                                    Pos2::new(img_rect.right(), crop_px.bottom()),
                                                ),
                                                CornerRadius::ZERO,
                                                p.crop_scrim,
                                            );
                                            painter.rect_stroke(
                                                crop_px,
                                                CornerRadius::ZERO,
                                                Stroke::new(2.0, p.accent_blue),
                                                StrokeKind::Inside,
                                            );
                                            // Corner ticks
                                            for corner in [
                                                crop_px.left_top(),
                                                crop_px.right_top(),
                                                crop_px.left_bottom(),
                                                crop_px.right_bottom(),
                                            ] {
                                                painter.circle_filled(corner, 4.5, p.accent_blue);
                                            }
                                        }
                                    } else if let Some(err) = preview.load_error.as_deref() {
                                        ui.label(
                                            RichText::new(format!("Could not load image: {err}"))
                                                .color(p.accent_red),
                                        );
                                    }
                                }
                            });
                    });
            });

        if let Some((action, input_text)) = do_ai_action {
            self.spawn_ai_action(ctx, item_snapshot.id, action, input_text);
        } else if let Some(text) = do_apply_ai {
            if let Some(pr) = self.preview.as_mut() {
                pr.edit_text = text;
                pr.ai_output = None;
                pr.edit_error = None;
            }
            self.set_toast("Applied AI result to editor (click Save to persist)");
        } else if let Some(text) = do_copy_ai {
            if self.clipboard.write_text(&text).is_ok() {
                self.history.sync_change_count();
                self.set_toast("Copied AI result to clipboard!");
            }
        } else if do_open_source {
            let open_res = if let Some(orig) = item_snapshot.source_file_path.as_deref() {
                screenshot_source::open_screenshot_source(std::path::Path::new(orig)).or_else(
                    |_| {
                        let stored = self.history.image_path(&item_snapshot.content_hash);
                        screenshot_source::open_screenshot_source(&stored)
                    },
                )
            } else {
                let stored = self.history.image_path(&item_snapshot.content_hash);
                screenshot_source::open_screenshot_source(&stored)
            };
            let final_res = open_res.or_else(|_| {
                if let Some(url) = item_snapshot.source_url.as_deref() {
                    screenshot_source::open_url(url).map(|()| url.to_string())
                } else {
                    Err("No source URL saved for this item.".to_string())
                }
            });
            match final_res {
                Ok(_) => self.set_toast("Opened original source!"),
                Err(err) => self.set_toast(err),
            }
        } else if do_copy_ocr {
            if let Some(ocr_txt) = item_snapshot.ocr_text.as_deref() {
                if self.clipboard.write_text(ocr_txt).is_ok() {
                    self.history.sync_change_count();
                    self.set_toast("Copied OCR text from image!");
                }
            }
        } else if do_rescan_ocr {
            let path = self.history.image_path(&item_snapshot.content_hash);
            self.spawn_ocr_for_image(ctx, item_snapshot.id, path);
            self.set_toast("Running on-device OCR…");
        } else if let Some(also_copy) = do_save_text {
            let new_text = self
                .preview
                .as_ref()
                .map(|pr| pr.edit_text.clone())
                .unwrap_or_default();
            match self.history.update_text_item(item_snapshot.id, &new_text) {
                Ok(updated) => {
                    if let Some(pr) = self.preview.as_mut() {
                        pr.item = updated.clone();
                        pr.edit_text = updated.text_content.clone().unwrap_or_default();
                        pr.edit_error = None;
                    }
                    self.reload_items();
                    if also_copy {
                        let _ = self.history.restore_item(&updated, &mut self.clipboard);
                        self.set_toast("Saved edits & copied to clipboard!");
                    } else {
                        self.set_toast("Text changes saved!");
                    }
                }
                Err(err) => {
                    if let Some(pr) = self.preview.as_mut() {
                        pr.edit_error = Some(err);
                    }
                }
            }
        } else if let Some(also_copy) = do_save_crop {
            let (x0, y0, x1, y1) = self
                .preview
                .as_ref()
                .map(PreviewState::normalized_crop)
                .unwrap_or((0.0, 0.0, 1.0, 1.0));
            match self.history.save_cropped_image(
                &item_snapshot.content_hash,
                x0,
                y0,
                x1,
                y1,
                self.settings.max_items,
            ) {
                Ok(new_item) => {
                    let img_path = self.history.image_path(&new_item.content_hash);
                    self.spawn_ocr_for_image(ctx, new_item.id, img_path);
                    self.reload_items();
                    if also_copy {
                        let _ = self.history.restore_item(&new_item, &mut self.clipboard);
                        self.set_toast("Cropped copy saved & copied!");
                    } else {
                        self.set_toast("Cropped copy saved to history!");
                    }
                    self.open_preview(ctx, new_item);
                }
                Err(err) => {
                    if let Some(pr) = self.preview.as_mut() {
                        pr.crop_error = Some(err);
                    }
                }
            }
        } else if do_toggle_pin {
            let new_pinned = !item_snapshot.pinned;
            self.history.set_pinned(item_snapshot.id, new_pinned);
            if let Some(pr) = self.preview.as_mut() {
                pr.item.pinned = new_pinned;
            }
            self.reload_items();
            self.set_toast(if new_pinned {
                "Pinned to top"
            } else {
                "Unpinned item"
            });
        } else if do_delete {
            self.selected_order.retain(|&x| x != item_snapshot.id);
            if let Some(removed_hash) = self.history.delete_item(item_snapshot.id) {
                self.thumb_cache.remove(&removed_hash);
            }
            self.close_preview();
            self.reload_items();
            self.set_toast("Item deleted");
        } else if do_copy {
            let copy_res = if item_snapshot.kind == ClipKind::Text {
                let text = self
                    .preview
                    .as_ref()
                    .map(|pr| pr.edit_text.as_str())
                    .unwrap_or_else(|| item_snapshot.text_content.as_deref().unwrap_or(""));
                let res = self.clipboard.write_text(text);
                if res.is_ok() {
                    self.history.sync_change_count();
                }
                res
            } else {
                self.history.restore_item(&item_snapshot, &mut self.clipboard)
            };
            match copy_res {
                Ok(()) => {
                    self.set_toast("Copied to clipboard!");
                    if self.settings.hide_after_copy {
                        self.hide_window(ctx);
                    }
                }
                Err(err) => self.set_toast(format!("Copy failed: {err}")),
            }
        } else if do_close {
            self.close_preview();
        }
    }

    fn render_settings_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, p: &Palette) {
        let card_outer_w = (ui.available_width() - 44.0).max(260.0);
        egui::ScrollArea::vertical()
            .id_salt("settings_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Frame::new()
                    .inner_margin(Margin {
                        left: 16,
                        right: 16,
                        top: 12,
                        bottom: 14,
                    })
                    .show(ui, |ui| {
                        ui.set_max_width(card_outer_w);
                        // 1. Appearance (Dark / Light / System)
                        settings_card(
                            ui,
                            "Appearance",
                            "Match macOS automatically or pick Dark / Light mode.",
                            p,
                            |ui| {
                                ui.horizontal(|ui| {
                                    for mode in [
                                        ThemeMode::System,
                                        ThemeMode::Light,
                                        ThemeMode::Dark,
                                    ] {
                                        let active = self.settings.theme == mode;
                                        let btn = egui::Button::new(
                                            RichText::new(mode.label())
                                                .size(12.5)
                                                .strong()
                                                .color(if active {
                                                    p.on_accent
                                                } else {
                                                    p.text_primary
                                                }),
                                        )
                                        .fill(if active {
                                            p.accent_blue
                                        } else {
                                            p.bg_button_subtle
                                        })
                                        .stroke(Stroke::new(
                                            1.0,
                                            if active { p.accent_blue } else { p.border },
                                        ))
                                        .corner_radius(CornerRadius::same(8))
                                        .min_size(Vec2::new(90.0, 30.0));
                                        if ui.add(btn).clicked() {
                                            self.set_theme(mode, ctx);
                                        }
                                    }
                                });
                            },
                        );

                        ui.add_space(12.0);

                        // 2. Global Shortcut
                        settings_card(
                            ui,
                            "Global Shortcut",
                            "Toggle ClipMind from any macOS app.",
                            p,
                            |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("Current:")
                                            .size(12.5)
                                            .color(p.text_secondary),
                                    );
                                    ui.add_space(6.0);
                                    if let Some(parsed) = self
                                        .settings
                                        .shortcut
                                        .as_deref()
                                        .and_then(ParsedShortcut::parse)
                                    {
                                        for cap in parsed.keycap_symbols() {
                                            draw_keycap(ui, cap, p);
                                        }
                                    } else {
                                        ui.label(
                                            RichText::new("Disabled")
                                                .size(12.5)
                                                .italics()
                                                .color(p.text_muted),
                                        );
                                    }
                                });

                                ui.add_space(10.0);

                                ui.horizontal(|ui| {
                                    let record_label = if self.recording_shortcut {
                                        "Press keys now… (Esc to cancel)"
                                    } else {
                                        "Record New Shortcut"
                                    };
                                    let record_btn = egui::Button::new(
                                        RichText::new(record_label)
                                            .size(12.5)
                                            .strong()
                                            .color(if self.recording_shortcut {
                                                Color32::from_rgb(20, 20, 24)
                                            } else {
                                                p.on_accent
                                            }),
                                    )
                                    .fill(if self.recording_shortcut {
                                        p.accent_amber
                                    } else {
                                        p.accent_blue
                                    })
                                    .corner_radius(CornerRadius::same(8))
                                    .min_size(Vec2::new(190.0, 32.0));
                                    if ui.add(record_btn).clicked() {
                                        self.recording_shortcut = !self.recording_shortcut;
                                        self.shortcut_error = None;
                                    }

                                    if ui.add(secondary_button("Reset Default", p)).clicked() {
                                        self.apply_shortcut_setting(Some(
                                            DEFAULT_SHORTCUT.to_string(),
                                        ));
                                    }
                                    if ui.add(secondary_button("Disable", p)).clicked() {
                                        self.apply_shortcut_setting(None);
                                    }
                                });

                                ui.add_space(10.0);
                                ui.label(
                                    RichText::new("Quick Presets:")
                                        .size(11.5)
                                        .color(p.text_muted),
                                );
                                ui.add_space(4.0);
                                ui.horizontal_wrapped(|ui| {
                                    for (raw, display) in SHORTCUT_PRESETS {
                                        let is_active =
                                            self.settings.shortcut.as_deref() == Some(*raw);
                                        let btn = egui::Button::new(
                                            RichText::new(*display).size(11.5).color(
                                                if is_active {
                                                    p.accent_blue_text
                                                } else {
                                                    p.text_secondary
                                                },
                                            ),
                                        )
                                        .fill(if is_active {
                                            p.accent_blue
                                                .linear_multiply(if p.is_dark { 0.24 } else { 0.12 })
                                        } else {
                                            p.bg_keycap
                                        })
                                        .stroke(Stroke::new(
                                            1.0,
                                            if is_active { p.accent_blue } else { p.border },
                                        ))
                                        .corner_radius(CornerRadius::same(7));
                                        if ui.add(btn).clicked() {
                                            self.apply_shortcut_setting(Some((*raw).to_string()));
                                        }
                                    }
                                });

                                if let Some(err) = &self.shortcut_error {
                                    ui.add_space(8.0);
                                    ui.label(RichText::new(err).size(11.5).color(p.accent_red));
                                }
                            },
                        );

                        ui.add_space(12.0);

                        // 3. Startup & Behavior
                        settings_card(
                            ui,
                            "Startup & Behavior",
                            "Keep ClipMind quietly protecting your copies in the background.",
                            p,
                            |ui| {
                                let mut launch = self.launch_at_login;
                                if ui
                                    .checkbox(
                                        &mut launch,
                                        RichText::new(
                                            "Start automatically in background when Mac starts",
                                        )
                                        .color(p.text_primary),
                                    )
                                    .changed()
                                {
                                    match macos::set_launch_at_login(launch) {
                                        Ok(()) => {
                                            self.launch_at_login = launch;
                                            self.set_toast(if launch {
                                                "Auto-start enabled"
                                            } else {
                                                "Auto-start disabled"
                                            });
                                        }
                                        Err(err) => self.set_toast(err),
                                    }
                                }
                                ui.label(
                                    RichText::new(if self.launch_at_login {
                                        "Active — starts silently at login. Click 'Hide' (not Quit) to keep saving copies in the background."
                                    } else {
                                        "Off — you must open ClipMind manually after restarting your Mac."
                                    })
                                    .size(11.0)
                                    .color(if self.launch_at_login {
                                        p.accent_green
                                    } else {
                                        p.text_muted
                                    }),
                                );

                                ui.add_space(8.0);
                                let mut hide = self.settings.hide_after_copy;
                                if ui
                                    .checkbox(
                                        &mut hide,
                                        RichText::new("Hide window automatically after copying")
                                            .color(p.text_primary),
                                    )
                                    .changed()
                                {
                                    self.settings.hide_after_copy = hide;
                                    self.history.save_settings(&self.settings);
                                }

                                ui.add_space(10.0);
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("Max history items:")
                                            .size(12.5)
                                            .color(p.text_secondary),
                                    );
                                    let mut max_items = self.settings.max_items;
                                    let slider = egui::Slider::new(
                                        &mut max_items,
                                        MIN_MAX_ITEMS..=MAX_MAX_ITEMS,
                                    )
                                    .step_by(10.0);
                                    if ui.add(slider).changed() {
                                        self.settings.max_items = max_items;
                                        self.history.save_settings(&self.settings);
                                        self.reload_items();
                                    }
                                });
                            },
                        );

                        ui.add_space(12.0);

                        // 4. AI Assistant (Optional — Off by default)
                        let mut test_clicked = false;
                        settings_card(
                            ui,
                            "AI Assistant (Optional)",
                            "Off by default. Choose local Ollama or your own API key — only runs when you click a button in Preview.",
                            p,
                            |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    for provider in [
                                        AiProvider::Off,
                                        AiProvider::Ollama,
                                        AiProvider::Gemini,
                                        AiProvider::OpenAi,
                                    ] {
                                        let active = self.settings.ai_provider == provider;
                                        let btn = egui::Button::new(
                                            RichText::new(provider.label())
                                                .size(11.5)
                                                .strong()
                                                .color(if active {
                                                    p.on_accent
                                                } else {
                                                    p.text_primary
                                                }),
                                        )
                                        .fill(if active {
                                            p.accent_blue
                                        } else {
                                            p.bg_button_subtle
                                        })
                                        .stroke(Stroke::new(
                                            1.0,
                                            if active { p.accent_blue } else { p.border },
                                        ))
                                        .corner_radius(CornerRadius::same(7));
                                        if ui.add(btn).clicked() {
                                            self.settings.ai_provider = provider;
                                            self.settings.ai_model.clear();
                                            self.settings.ai_base_url.clear();
                                            self.history.save_settings(&self.settings);
                                            self.ai_api_key = ai::load_api_key(provider);
                                            self.ai_test_status = None;
                                        }
                                    }
                                });

                                if self.settings.ai_provider != AiProvider::Off {
                                    ui.add_space(10.0);
                                    let default_model = self.settings.ai_provider.default_model();
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new("Model:")
                                                .size(12.0)
                                                .color(p.text_secondary),
                                        );
                                        let r = ui.add(
                                            egui::TextEdit::singleline(&mut self.settings.ai_model)
                                                .desired_width(220.0)
                                                .hint_text(default_model),
                                        );
                                        if r.changed() {
                                            self.history.save_settings(&self.settings);
                                        }
                                    });

                                    if matches!(
                                        self.settings.ai_provider,
                                        AiProvider::Ollama | AiProvider::OpenAi
                                    ) {
                                        ui.add_space(6.0);
                                        let default_url =
                                            self.settings.ai_provider.default_base_url();
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new("Base URL:")
                                                    .size(12.0)
                                                    .color(p.text_secondary),
                                            );
                                            let r = ui.add(
                                                egui::TextEdit::singleline(
                                                    &mut self.settings.ai_base_url,
                                                )
                                                .desired_width(280.0)
                                                .hint_text(default_url),
                                            );
                                            if r.changed() {
                                                self.history.save_settings(&self.settings);
                                            }
                                        });
                                    }

                                    if matches!(
                                        self.settings.ai_provider,
                                        AiProvider::Gemini | AiProvider::OpenAi
                                    ) {
                                        ui.add_space(6.0);
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new("API Key:")
                                                    .size(12.0)
                                                    .color(p.text_secondary),
                                            );
                                            ui.add(
                                                egui::TextEdit::singleline(&mut self.ai_api_key)
                                                    .password(true)
                                                    .desired_width(210.0)
                                                    .hint_text("Stored in Keychain"),
                                            );
                                            if ui.add(small_tool_btn("Save Key", p)).clicked() {
                                                match ai::save_api_key(
                                                    self.settings.ai_provider,
                                                    &self.ai_api_key,
                                                ) {
                                                    Ok(()) => self.set_toast(
                                                        "API key saved securely in Keychain",
                                                    ),
                                                    Err(e) => self.set_toast(e),
                                                }
                                            }
                                            if ui.add(small_tool_btn("Clear", p)).clicked() {
                                                self.ai_api_key.clear();
                                                let _ = ai::clear_api_key(self.settings.ai_provider);
                                                self.set_toast("API key cleared");
                                            }
                                        });
                                    }

                                    ui.add_space(8.0);
                                    ui.horizontal(|ui| {
                                        let label = if self.ai_testing {
                                            "Testing…"
                                        } else {
                                            "Test Connection"
                                        };
                                        if ui
                                            .add_enabled(!self.ai_testing, secondary_button(label, p))
                                            .clicked()
                                        {
                                            test_clicked = true;
                                        }
                                    });
                                    if let Some((ok, msg)) = &self.ai_test_status {
                                        ui.add_space(6.0);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(msg).size(11.5).color(if *ok {
                                                    p.accent_green
                                                } else {
                                                    p.accent_red
                                                }),
                                            )
                                            .wrap(),
                                        );
                                    }
                                } else {
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new(
                                            "Instant offline tools (Format JSON, Clean URL, Trim, Quick Summary) still work in Preview with 0 MB overhead.",
                                        )
                                        .size(11.0)
                                        .color(p.text_muted),
                                    );
                                }
                            },
                        );
                        if test_clicked {
                            self.spawn_ai_test(ctx);
                        }

                        ui.add_space(12.0);

                        // 5. Storage & Privacy
                        let max_mb = MAX_ITEM_BYTES / (1024 * 1024);
                        settings_card(
                            ui,
                            "Storage & Privacy",
                            "All clipboard data, OCR & smart tags stay 100% local on this Mac.",
                            p,
                            |ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "Saved: {} ({} pinned, {} text, {} images — {} OCR indexed)  •  Disk: {}",
                                        self.cached_stats.total_items,
                                        self.cached_stats.pinned_items,
                                        self.cached_stats.text_items,
                                        self.cached_stats.image_items,
                                        self.cached_stats.ocr_indexed_images,
                                        format_bytes_u64(self.cached_stats.image_bytes_on_disk)
                                    ))
                                    .size(12.0)
                                    .color(p.text_secondary),
                                );
                                if let Some(watch_dir) = &self.watched_screenshot_dir {
                                    ui.add_space(4.0);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format!(
                                                "Watching screenshots: {}",
                                                watch_dir.to_string_lossy()
                                            ))
                                            .size(11.0)
                                            .color(p.accent_green),
                                        )
                                        .wrap(),
                                    );
                                }
                                if let Some(warn) = &self.automation_warning {
                                    ui.add_space(4.0);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format!("⚠ {warn}"))
                                                .size(11.0)
                                                .color(p.accent_amber),
                                        )
                                        .wrap(),
                                    );
                                }
                                ui.add_space(8.0);
                                let mut mask_secrets = self.settings.mask_secrets;
                                if ui
                                    .checkbox(
                                        &mut mask_secrets,
                                        RichText::new(
                                            "Mask detected API keys, tokens & secrets in history list",
                                        )
                                        .color(p.text_primary),
                                    )
                                    .changed()
                                {
                                    self.settings.mask_secrets = mask_secrets;
                                    self.history.save_settings(&self.settings);
                                }
                                let mut auto_skip = self.settings.auto_skip_secrets;
                                if ui
                                    .checkbox(
                                        &mut auto_skip,
                                        RichText::new(
                                            "Privacy Guard: Auto-skip saving detected API keys & private keys",
                                        )
                                        .color(p.text_primary),
                                    )
                                    .changed()
                                {
                                    self.settings.auto_skip_secrets = auto_skip;
                                    self.history.save_settings(&self.settings);
                                }
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(format!(
                                        "• Max file / item size: {max_mb} MB (text & compressed PNG)\n\
                                         • On-device Vision OCR indexes screenshots offline (searchable!)\n\
                                         • Auto-tags: URL, Email, JSON, Color swatch, Code, Secret warning\n\
                                         • Zero network access or cloud sync; never logs clipboard text\n\
                                         • Storage folder restricted to your user account (0700)"
                                    ))
                                    .size(11.5)
                                    .color(p.text_muted),
                                );
                                ui.add_space(10.0);
                                ui.horizontal(|ui| {
                                    if ui.add(secondary_button("Open Data Folder", p)).clicked() {
                                        macos::reveal_folder(self.history.data_dir());
                                    }
                                    if ui.add(secondary_button("Copy Folder Path", p)).clicked() {
                                        let path_str =
                                            self.history.data_dir().to_string_lossy().to_string();
                                        let _ = self.clipboard.write_text(&path_str);
                                        self.history.sync_change_count();
                                        self.set_toast("Data folder path copied");
                                    }
                                });
                            },
                        );
                    });
            });
    }

    fn render_footer(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, p: &Palette) {
        Frame::new()
            .fill(p.bg_chrome)
            .inner_margin(Margin::symmetric(16, 10))
            .stroke(Stroke::new(1.0, p.border))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if let Some((msg, _)) = &self.toast {
                        ui.label(
                            RichText::new(msg)
                                .size(12.0)
                                .strong()
                                .color(p.accent_green),
                        );
                    } else if let Some(parsed) = self
                        .settings
                        .shortcut
                        .as_deref()
                        .and_then(ParsedShortcut::parse)
                    {
                        ui.label(RichText::new("Toggle:").size(11.5).color(p.text_muted));
                        for cap in parsed.keycap_symbols() {
                            draw_keycap(ui, cap, p);
                        }
                    } else {
                        ui.label(
                            RichText::new("Auto-saving copies locally")
                                .size(11.5)
                                .color(p.text_muted),
                        );
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let hide_btn = secondary_button("Hide", p);
                        if ui
                            .add(hide_btn)
                            .on_hover_text(
                                "Hide window — ClipMind keeps saving copies in the background (use menu bar to Quit)",
                            )
                            .clicked()
                        {
                            self.hide_window(ctx);
                        }

                        if self.confirm_clear {
                            let confirm_btn = egui::Button::new(
                                RichText::new("Confirm Clear")
                                    .size(11.5)
                                    .strong()
                                    .color(p.on_accent),
                            )
                            .fill(p.accent_red)
                            .corner_radius(CornerRadius::same(7));
                            if ui.add(confirm_btn).clicked() {
                                self.history.clear_unpinned();
                                self.selected_order.clear();
                                self.step_paste_cursor = 0;
                                self.confirm_clear = false;
                                self.reload_items();
                                if self.cached_stats.pinned_items > 0 {
                                    self.set_toast("Cleared unpinned items (pinned kept)");
                                } else {
                                    self.set_toast("All history cleared");
                                }
                            }
                            if ui.add(secondary_button("Cancel", p)).clicked() {
                                self.confirm_clear = false;
                            }
                        } else if ui.add(secondary_button("Clear All", p)).clicked() {
                            self.confirm_clear = true;
                        }
                    });
                });
            });
    }
}

impl eframe::App for ClipMindApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.process_background_events(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_shortcut_recording(&ctx);

        let p = Palette::resolve(self.settings.theme, &ctx);
        if self.applied_is_dark != Some(p.is_dark) {
            apply_visuals(&ctx, &p);
            self.applied_is_dark = Some(p.is_dark);
        }

        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, CornerRadius::ZERO, p.bg_app);

        egui::Panel::top("clipmind_header")
            .frame(Frame::NONE)
            .show(ui, |ui| self.render_header(ui, &ctx, &p));

        egui::Panel::bottom("clipmind_footer")
            .frame(Frame::NONE)
            .show(ui, |ui| self.render_footer(ui, &ctx, &p));

        egui::CentralPanel::default()
            .frame(Frame::new().fill(p.bg_app))
            .show(ui, |ui| match self.tab {
                UiTab::History => self.render_history_tab(ui, &ctx, &p),
                UiTab::Settings => self.render_settings_tab(ui, &ctx, &p),
            });
    }
}

fn draw_clip_card(
    ui: &mut egui::Ui,
    idx: usize,
    item: &ClipItem,
    thumb: Option<&TextureHandle>,
    order_num: Option<usize>,
    card_outer_w: f32,
    mask_secrets: bool,
    is_searching: bool,
    p: &Palette,
) -> Option<CardAction> {
    let mut action: Option<CardAction> = None;
    let mut body_hovered = false;

    let classification = if item.kind == ClipKind::Text {
        Some(classifier::classify_text(
            item.text_content.as_deref().unwrap_or(""),
        ))
    } else {
        None
    };
    let is_secret = classification
        .as_ref()
        .is_some_and(|c| c.secret.is_some());

    let accent = if is_secret {
        p.accent_red
    } else if order_num.is_some() {
        p.accent_blue
    } else if item.pinned {
        p.accent_amber
    } else {
        match item.kind {
            ClipKind::Text => p.accent_blue,
            ClipKind::Image => p.accent_green,
        }
    };

    // Exact inner width: outer width minus 12px left + 12px right inner margin + ~3px stroke.
    let inner_w = (card_outer_w - 28.0).max(200.0);
    let frame = Frame::new()
        .fill(if order_num.is_some() {
            p.bg_card_selected
        } else {
            p.bg_card
        })
        .stroke(Stroke::new(
            if order_num.is_some() || item.pinned {
                1.3
            } else {
                1.0
            },
            if order_num.is_some() {
                p.accent_blue
            } else if item.pinned {
                p.accent_amber.linear_multiply(0.65)
            } else {
                p.border
            },
        ))
        .corner_radius(CornerRadius::same(11))
        .inner_margin(Margin::symmetric(12, 10));

    let resp = frame.show(ui, |ui| {
        ui.set_width(inner_w);
        ui.set_max_width(inner_w);

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            let select_label = match order_num {
                Some(n) => format!("{n}"),
                None => "+".to_string(),
            };
            let select_btn = egui::Button::new(
                RichText::new(select_label)
                    .size(11.0)
                    .strong()
                    .color(if order_num.is_some() {
                        p.on_accent
                    } else {
                        p.text_secondary
                    }),
            )
            .fill(if order_num.is_some() {
                p.accent_blue
            } else {
                p.bg_input
            })
            .stroke(Stroke::new(
                1.0,
                if order_num.is_some() {
                    p.accent_blue
                } else {
                    p.border
                },
            ))
            .corner_radius(CornerRadius::same(6))
            .min_size(Vec2::new(22.0, 20.0));
            if ui
                .add(select_btn)
                .on_hover_text(match order_num {
                    Some(n) => format!("Selected #{n} — click to remove from bundle"),
                    None => "Select for ordered Bundle Copy (1, 2, 3…)".to_string(),
                })
                .clicked()
            {
                action = Some(CardAction::ToggleSelect(item.id));
            }

            let (badge_label, kind_color) = match item.kind {
                ClipKind::Text => ("TEXT", p.accent_blue),
                ClipKind::Image => ("IMG", p.accent_green),
            };
            Frame::new()
                .fill(kind_color.linear_multiply(if p.is_dark { 0.18 } else { 0.12 }))
                .corner_radius(CornerRadius::same(5))
                .inner_margin(Margin::symmetric(6, 2))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(badge_label)
                            .size(9.5)
                            .strong()
                            .color(kind_color),
                    );
                });

            if item.pinned {
                Frame::new()
                    .fill(p.accent_amber.linear_multiply(0.18))
                    .corner_radius(CornerRadius::same(5))
                    .inner_margin(Margin::symmetric(6, 2))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("PINNED")
                                .size(9.5)
                                .strong()
                                .color(p.accent_amber),
                        );
                    });
            }

            ui.label(
                RichText::new(item.formatted_time())
                    .size(11.0)
                    .color(p.text_muted),
            );
            ui.label(RichText::new("•").size(10.0).color(p.text_muted));
            ui.label(
                RichText::new(item.meta_badge())
                    .size(11.0)
                    .color(p.text_muted),
            );

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let del_btn = egui::Button::new(
                    RichText::new("Delete").size(11.0).color(p.accent_red),
                )
                .fill(p.accent_red.linear_multiply(if p.is_dark { 0.14 } else { 0.10 }))
                .stroke(Stroke::new(1.0, p.accent_red.linear_multiply(0.35)))
                .corner_radius(CornerRadius::same(6));
                if ui
                    .add(del_btn)
                    .on_hover_text("Delete this item from history")
                    .clicked()
                {
                    action = Some(CardAction::Delete(item.id));
                }

                let pin_label = if item.pinned { "Unpin" } else { "Pin" };
                let pin_btn = egui::Button::new(
                    RichText::new(pin_label)
                        .size(11.0)
                        .color(if item.pinned {
                            p.accent_amber
                        } else {
                            p.text_primary
                        }),
                )
                .fill(if item.pinned {
                    p.accent_amber.linear_multiply(0.18)
                } else {
                    p.bg_button_subtle
                })
                .stroke(Stroke::new(
                    1.0,
                    if item.pinned {
                        p.accent_amber.linear_multiply(0.55)
                    } else {
                        p.border
                    },
                ))
                .corner_radius(CornerRadius::same(6));
                if ui
                    .add(pin_btn)
                    .on_hover_text(if item.pinned {
                        "Unpin item"
                    } else {
                        "Pin to top (protected from pruning & Clear All)"
                    })
                    .clicked()
                {
                    action = Some(CardAction::TogglePin(item.id, !item.pinned));
                }

                let preview_btn = egui::Button::new(
                    RichText::new("Preview").size(11.0).color(p.text_primary),
                )
                .fill(p.bg_button_subtle)
                .stroke(Stroke::new(1.0, p.border))
                .corner_radius(CornerRadius::same(6));
                if ui
                    .add(preview_btn)
                    .on_hover_text("Open full preview (with zoom & crop for images)")
                    .clicked()
                {
                    action = Some(CardAction::Preview(idx));
                }

                let copy_btn = egui::Button::new(
                    RichText::new("Copy")
                        .size(11.0)
                        .strong()
                        .color(p.on_accent),
                )
                .fill(p.accent_blue)
                .corner_radius(CornerRadius::same(6));
                if ui
                    .add(copy_btn)
                    .on_hover_text("Copy this item back to your clipboard")
                    .clicked()
                {
                    action = Some(CardAction::Copy(idx));
                }
            });
        });

        ui.add_space(6.0);

        let body_resp = ui
            .scope(|ui| {
                ui.set_width(inner_w);
                ui.set_max_width(inner_w);

                // Source badge (browser / Finder / System Settings / active app) when available.
                if item.source_app.is_some() || item.source_title.is_some() {
                    ui.horizontal(|ui| {
                        let label = item
                            .source_app
                            .as_deref()
                            .unwrap_or("Source");
                        let has_url = item.source_url.is_some();
                        let badge_color = if has_url {
                            p.accent_blue_text
                        } else {
                            p.text_secondary
                        };
                        Frame::new()
                            .fill(badge_color.linear_multiply(if p.is_dark { 0.16 } else { 0.10 }))
                            .corner_radius(CornerRadius::same(5))
                            .inner_margin(Margin::symmetric(6, 1))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(format!("From: {label}"))
                                        .size(9.5)
                                        .strong()
                                        .color(badge_color),
                                );
                            });
                        if let Some(title) = item.source_title.as_deref() {
                            let short: String = title.chars().take(48).collect();
                            ui.label(
                                RichText::new(short)
                                    .size(10.5)
                                    .color(p.text_muted),
                            );
                        }
                    });
                    ui.add_space(3.0);
                }

                // Secondary row: smart auto-tags, live color swatch, OCR badge & secret warning.
                if let Some(cls) = classification.as_ref() {
                    if cls.secret.is_some() || cls.tag.is_some() {
                        ui.horizontal(|ui| {
                            if let Some(sec) = cls.secret {
                                Frame::new()
                                    .fill(p.accent_red.linear_multiply(if p.is_dark { 0.22 } else { 0.14 }))
                                    .stroke(Stroke::new(1.0, p.accent_red.linear_multiply(0.45)))
                                    .corner_radius(CornerRadius::same(5))
                                    .inner_margin(Margin::symmetric(6, 1))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(format!("⚠ {}", sec.label()))
                                                .size(9.5)
                                                .strong()
                                                .color(p.accent_red),
                                        );
                                    });
                            }
                            if let Some(tag) = cls.tag {
                                let tag_color = match tag {
                                    AutoTag::Url => p.accent_blue,
                                    AutoTag::Email => p.accent_green,
                                    AutoTag::Json => p.accent_amber,
                                    AutoTag::Code => p.accent_blue_text,
                                    AutoTag::Color => p.accent_green,
                                };
                                Frame::new()
                                    .fill(tag_color.linear_multiply(if p.is_dark { 0.18 } else { 0.12 }))
                                    .corner_radius(CornerRadius::same(5))
                                    .inner_margin(Margin::symmetric(6, 1))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            if let Some([r, g, b]) = cls.color_rgb {
                                                let (sw, _) = ui.allocate_exact_size(
                                                    Vec2::new(10.0, 10.0),
                                                    Sense::hover(),
                                                );
                                                ui.painter().rect_filled(
                                                    sw,
                                                    CornerRadius::same(2),
                                                    Color32::from_rgb(r, g, b),
                                                );
                                                ui.painter().rect_stroke(
                                                    sw,
                                                    CornerRadius::same(2),
                                                    Stroke::new(1.0, p.border),
                                                    StrokeKind::Inside,
                                                );
                                            }
                                            ui.label(
                                                RichText::new(tag.label())
                                                    .size(9.5)
                                                    .strong()
                                                    .color(tag_color),
                                            );
                                        });
                                    });
                            }
                        });
                        ui.add_space(4.0);
                    }
                } else if item
                    .ocr_text
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
                {
                    ui.horizontal(|ui| {
                        Frame::new()
                            .fill(p.accent_green.linear_multiply(if p.is_dark { 0.18 } else { 0.12 }))
                            .corner_radius(CornerRadius::same(5))
                            .inner_margin(Margin::symmetric(6, 1))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new("OCR")
                                        .size(9.5)
                                        .strong()
                                        .color(p.accent_green),
                                );
                            });
                        if let Some(ocr_txt) = item.ocr_text.as_deref() {
                            let one_line: String = ocr_txt
                                .lines()
                                .map(str::trim)
                                .find(|l| !l.is_empty())
                                .unwrap_or("")
                                .chars()
                                .take(if is_searching { 72 } else { 48 })
                                .collect();
                            if !one_line.is_empty() {
                                ui.label(
                                    RichText::new(format!("\"{one_line}\""))
                                        .size(11.0)
                                        .italics()
                                        .color(p.text_muted),
                                );
                            }
                        }
                    });
                    ui.add_space(4.0);
                }

                match item.kind {
                    ClipKind::Text => {
                        let raw_text = item.text_content.as_deref().unwrap_or("");
                        let display = if is_secret && mask_secrets {
                            format!(
                                "{}  (masked — open Preview to inspect)",
                                classifier::mask_secret(raw_text)
                            )
                        } else {
                            item.preview_body().unwrap_or_else(|| item.preview_title())
                        };
                        ui.label(
                            RichText::new(display)
                                .size(13.0)
                                .color(if is_secret && mask_secrets {
                                    p.accent_red
                                } else {
                                    p.text_primary
                                }),
                        );
                    }
                    ClipKind::Image => {
                        ui.label(
                            RichText::new(item.preview_title())
                                .size(12.5)
                                .strong()
                                .color(p.text_primary),
                        );
                        if let Some(tex) = thumb {
                            ui.add_space(6.0);
                            let size = tex.resolution_vec2();
                            let max_w = (inner_w - 12.0).min(320.0).max(80.0);
                            let max_h = 135.0;
                            let scale = (max_w / size.x.max(1.0))
                                .min(max_h / size.y.max(1.0))
                                .min(1.0);
                            let draw_size = size * scale;
                            Frame::new()
                                .fill(p.bg_input)
                                .stroke(Stroke::new(1.0, p.border))
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(Margin::same(4))
                                .show(ui, |ui| {
                                    ui.image((tex.id(), draw_size));
                                });
                        }
                    }
                }
            })
            .response;

        let body_click = ui.interact(
            body_resp.rect,
            ui.scope_id().with(("clip_body", item.id)),
            Sense::click(),
        );
        if body_click.hovered() {
            body_hovered = true;
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if body_click.clicked() && action.is_none() {
            action = Some(CardAction::Copy(idx));
        }
    });

    if body_hovered {
        ui.painter().rect_stroke(
            resp.response.rect,
            CornerRadius::same(11),
            Stroke::new(1.2, accent.linear_multiply(0.85)),
            StrokeKind::Inside,
        );
    }

    action
}

fn settings_card(
    ui: &mut egui::Ui,
    title: &str,
    subtitle: &str,
    p: &Palette,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    let inner_w = (ui.available_width() - 28.0).max(200.0);
    Frame::new()
        .fill(p.bg_card)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(inner_w);
            ui.set_max_width(inner_w);
            ui.label(
                RichText::new(title)
                    .size(14.5)
                    .strong()
                    .color(p.text_primary),
            );
            ui.add(
                egui::Label::new(RichText::new(subtitle).size(11.5).color(p.text_muted)).wrap(),
            );
            ui.add_space(10.0);
            add_contents(ui);
        });
}

fn draw_keycap(ui: &mut egui::Ui, label: &str, p: &Palette) {
    Frame::new()
        .fill(p.bg_keycap)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(
                RichText::new(label)
                    .size(11.0)
                    .strong()
                    .color(p.text_primary),
            );
        });
}

fn tab_button(label: &str, active: bool, p: &Palette) -> egui::Button<'static> {
    egui::Button::new(
        RichText::new(label.to_string())
            .size(12.0)
            .strong()
            .color(if active {
                p.text_primary
            } else {
                p.text_secondary
            }),
    )
    .fill(if active {
        p.bg_card_hover
    } else {
        Color32::TRANSPARENT
    })
    .stroke(Stroke::new(
        1.0,
        if active {
            p.border
        } else {
            Color32::TRANSPARENT
        },
    ))
    .corner_radius(CornerRadius::same(8))
}

fn secondary_button(label: &str, p: &Palette) -> egui::Button<'static> {
    egui::Button::new(
        RichText::new(label.to_string())
            .size(11.5)
            .color(p.text_primary),
    )
    .fill(p.bg_button_subtle)
    .stroke(Stroke::new(1.0, p.border))
    .corner_radius(CornerRadius::same(7))
}

fn small_tool_btn(label: &str, p: &Palette) -> egui::Button<'static> {
    egui::Button::new(
        RichText::new(label.to_string())
            .size(11.5)
            .strong()
            .color(p.text_primary),
    )
    .fill(p.bg_button_subtle)
    .stroke(Stroke::new(1.0, p.border))
    .corner_radius(CornerRadius::same(6))
    .min_size(Vec2::new(26.0, 22.0))
}

fn show_menu_label(settings: &AppSettings) -> String {
    match &settings.shortcut {
        Some(sc) => format!("Show ClipMind ({sc})"),
        None => "Show ClipMind".to_string(),
    }
}

fn build_tray(
    settings: &AppSettings,
) -> (
    Option<TrayIcon>,
    Option<TrayMenuIds>,
    Option<MenuItem>,
    Option<MenuItem>,
) {
    let menu = Menu::new();
    let show_item = MenuItem::new(show_menu_label(settings), true, None);
    let pause_item = MenuItem::new(
        if settings.monitoring_paused {
            "Resume Monitoring"
        } else {
            "Pause Monitoring"
        },
        true,
        None,
    );
    let settings_item = MenuItem::new("Settings…", true, None);
    let clear_item = MenuItem::new("Clear History", true, None);
    let quit_item = MenuItem::new("Quit ClipMind (Stops Saving)", true, None);

    let _ = menu.append(&show_item);
    let _ = menu.append(&pause_item);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&settings_item);
    let _ = menu.append(&clear_item);
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&quit_item);

    let (rgba, w, h) = macos::build_tray_icon_rgba();
    let icon = match Icon::from_rgba(rgba, w, h) {
        Ok(i) => i,
        Err(_) => return (None, None, None, None),
    };

    let tray = TrayIconBuilder::new()
        .with_tooltip("ClipMind — Clipboard History")
        .with_icon_templated(icon)
        .with_menu(Box::new(menu))
        .build()
        .ok();

    let ids = TrayMenuIds {
        show: show_item.id().clone(),
        toggle_pause: pause_item.id().clone(),
        settings: settings_item.id().clone(),
        clear: clear_item.id().clone(),
        quit: quit_item.id().clone(),
    };

    (tray, Some(ids), Some(pause_item), Some(show_item))
}

fn apply_visuals(ctx: &egui::Context, p: &Palette) {
    let mut visuals = if p.is_dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    visuals.window_fill = p.bg_app;
    visuals.panel_fill = p.bg_app;
    visuals.override_text_color = Some(p.text_primary);
    visuals.widgets.noninteractive.bg_fill = p.bg_card;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text_primary);
    visuals.widgets.inactive.bg_fill = p.bg_button_subtle;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, p.text_primary);
    visuals.widgets.hovered.bg_fill = p.bg_card_hover;
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, p.text_primary);
    visuals.selection.bg_fill = p.accent_blue.linear_multiply(if p.is_dark { 0.35 } else { 0.22 });
    visuals.selection.stroke = Stroke::new(1.0, p.accent_blue);
    ctx.set_visuals(visuals);
}

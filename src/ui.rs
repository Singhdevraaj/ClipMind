use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Color32, ColorImage, CornerRadius, FontData, FontDefinitions, FontFamily, FontId,
    Frame, Layout, Margin, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, TextStyle,
    TextureHandle, TextureOptions, Vec2, ViewportCommand,
};
use global_hotkey::{GlobalHotKeyEvent, HotKeyState};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::ai::{self, AiAction, AiRequestConfig};
use crate::classifier::{self, AutoTag};
use crate::clipboard::SystemClipboard;
use crate::history::{BundleCopyOutcome, HistoryManager, PollResult};
use crate::image_store;
use crate::macos;
use crate::models::{
    format_bytes_u64, AiProvider, AppSettings, ClipItem, ClipKind, Collection, DateFilter,
    ExcludedApp, HistoryFilter, ItemGroup, Note, ParsedShortcut, RetentionPeriod, SearchFilters,
    SearchHit, StorageStats, ThemeMode, UiTab, DEFAULT_SHORTCUT, MAX_ITEM_BYTES, MAX_MAX_ITEMS,
    MIN_MAX_ITEMS,
};
use crate::backup::{self, BackupSummary, VerifiedRestore};
use crate::nl_search;
use crate::ocr;
use crate::related::{self, CollectionSuggestion, RelatedCluster};
use crate::screenshot_intel::{self, ScreenshotCategory};
use crate::screenshot_source::{self, CapturedFileScreenshot, SourceContext};
use crate::shortcuts::{egui_event_to_shortcut, ShortcutController};
use crate::workflows::{self, Workflow, WorkflowStep};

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
    open_full: MenuId,
    toggle_pause: MenuId,
    settings: MenuId,
    clear: MenuId,
    quit: MenuId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SmartBoard {
    CodeJson,
    Urls,
    Emails,
    Colors,
    Errors,
    Receipts,
    Sensitive,
}

impl SmartBoard {
    const ALL: [SmartBoard; 7] = [
        SmartBoard::CodeJson,
        SmartBoard::Urls,
        SmartBoard::Emails,
        SmartBoard::Colors,
        SmartBoard::Errors,
        SmartBoard::Receipts,
        SmartBoard::Sensitive,
    ];

    fn label(self) -> &'static str {
        match self {
            SmartBoard::CodeJson => "Code & JSON",
            SmartBoard::Urls => "URLs",
            SmartBoard::Emails => "Emails",
            SmartBoard::Colors => "Colors",
            SmartBoard::Errors => "Errors",
            SmartBoard::Receipts => "Receipts",
            SmartBoard::Sensitive => "Sensitive",
        }
    }

    fn matches(self, item: &ClipItem) -> bool {
        match self {
            SmartBoard::CodeJson => match item.kind {
                ClipKind::Text => matches!(
                    classifier::classify_text(item.text_content.as_deref().unwrap_or("")).tag,
                    Some(AutoTag::Code | AutoTag::Json)
                ),
                ClipKind::Image => {
                    screenshot_intel::classify_screenshot(item) == Some(ScreenshotCategory::Code)
                }
            },
            SmartBoard::Urls => {
                item.kind == ClipKind::Text
                    && classifier::classify_text(item.text_content.as_deref().unwrap_or("")).tag
                        == Some(AutoTag::Url)
            }
            SmartBoard::Emails => {
                item.kind == ClipKind::Text
                    && classifier::classify_text(item.text_content.as_deref().unwrap_or("")).tag
                        == Some(AutoTag::Email)
            }
            SmartBoard::Colors => {
                item.kind == ClipKind::Text
                    && classifier::classify_text(item.text_content.as_deref().unwrap_or("")).tag
                        == Some(AutoTag::Color)
            }
            SmartBoard::Errors => match item.kind {
                ClipKind::Image => {
                    screenshot_intel::classify_screenshot(item) == Some(ScreenshotCategory::Error)
                }
                ClipKind::Text => {
                    let raw = item.text_content.as_deref().unwrap_or("");
                    let mut end = raw.len().min(16 * 1024);
                    while end > 0 && !raw.is_char_boundary(end) {
                        end -= 1;
                    }
                    let t = raw[..end].to_ascii_lowercase();
                    ["error:", "error[", "exception", "traceback", "panic", "failed", "timeout"]
                        .iter()
                        .any(|kw| t.contains(kw))
                }
            },
            SmartBoard::Receipts => {
                item.kind == ClipKind::Image
                    && screenshot_intel::classify_screenshot(item)
                        == Some(ScreenshotCategory::Receipt)
            }
            SmartBoard::Sensitive => {
                item.is_sensitive() || screenshot_intel::ocr_contains_secret(item)
            }
        }
    }
}

enum BackupTaskResult {
    Created(Result<BackupSummary, String>),
    Verified(Result<VerifiedRestore, String>),
    Staged(Result<(), String>),
}

enum CardAction {
    Copy(usize),
    CopyKeepOpen(usize),
    Preview(usize),
    Delete(i64),
    TogglePin(i64, bool),
    ToggleSelect(i64),
    OpenSource(usize),
    CopyOcr(usize),
    ToggleCollection(i64, i64),
    GoToCollections,
    QuickTransform(usize, &'static str),
    RunWorkflow(usize, i64),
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
    item_snippets: HashMap<i64, String>,
    cached_stats: StorageStats,
    filter: HistoryFilter,
    date_filter: DateFilter,
    app_filter: Option<String>,
    collection_filter: Option<i64>,
    show_advanced_filters: bool,
    source_apps: Vec<String>,
    collections: Vec<Collection>,
    collection_memberships: HashMap<i64, HashSet<i64>>,
    collection_suggestions: Vec<CollectionSuggestion>,
    related_clusters: Vec<RelatedCluster>,
    item_groups: Vec<ItemGroup>,
    excluded_apps: Vec<ExcludedApp>,
    selected_collection_id: Option<i64>,
    selected_smart_board: Option<SmartBoard>,
    show_new_col_input: bool,
    show_col_suggestions: bool,
    new_snippet_buf: String,
    new_collection_name: String,
    renaming_collection_id: Option<i64>,
    rename_collection_buf: String,
    collection_search: String,
    confirm_delete_collection: Option<i64>,
    timeline_search: String,
    timeline_date_input: String,
    timeline_exact_day: Option<chrono::NaiveDate>,
    timeline_app_filter: Option<String>,
    timeline_type_filter: HistoryFilter,
    new_excluded_pattern: String,
    new_excluded_name: String,
    last_retention_check: Instant,
    // Release 1.2: NL search chips, Notes, Screenshot Intelligence & Duplicate Compare
    nl_chips: Vec<String>,
    notes: Vec<Note>,
    editing_note_id: Option<i64>,
    note_title_buf: String,
    note_body_buf: String,
    note_confirm_delete: Option<i64>,
    duplicate_groups: Vec<Vec<ClipItem>>,
    compare_pair: Option<(ClipItem, ClipItem)>,
    failed_ocr_count: usize,
    // Release 1.3: Custom Workflows, Preview output, Encrypted Backup & Restore
    workflows: Vec<Workflow>,
    workflow_preview: Option<(String, String)>, // (title, preview_text)
    new_workflow_name: String,
    new_workflow_steps: Vec<WorkflowStep>,
    backup_password: String,
    restore_password: String,
    restore_path_input: String,
    backup_status: Option<(bool, String)>,
    backup_busy: bool,
    backup_results: Arc<Mutex<Vec<BackupTaskResult>>>,
    pending_restore: Option<VerifiedRestore>,
    include_secrets_export: bool,
    include_secrets_ai: bool,
    tab: UiTab,
    search: String,
    thumb_cache: HashMap<String, TextureHandle>,
    thumb_in_flight: HashSet<String>,
    thumb_results: Arc<Mutex<Vec<(String, u32, u32, Vec<u8>)>>>,
    preview_img_results: Arc<Mutex<Vec<(String, Result<(u32, u32, Vec<u8>), String>)>>>,
    all_items_cache: Vec<ClipItem>,
    classification_cache: HashMap<i64, (String, classifier::TextClassification)>,
    smart_board_counts: [usize; 7],
    reload_generation: u64,
    board_cache_key: Option<(Option<i64>, Option<SmartBoard>, String, u64)>,
    board_cache_items: Vec<ClipItem>,
    timeline_cache_key: Option<(String, HistoryFilter, Option<String>, Option<chrono::NaiveDate>, u64)>,
    timeline_cache_hits: Vec<SearchHit>,
    card_heights: HashMap<i64, f32>,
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
    copied_feedback: Option<(i64, Instant)>,
    selected_index: usize,
    scroll_to_selected: bool,
    open_anim_start: Option<Instant>,
    open_anim_target_origin: Option<(f64, f64)>,
    close_anim_start: Option<Instant>,
    close_anim_origin: Option<(f64, f64)>,
    close_anim_restore_focus: bool,
    /// True = compact floating Recent popup over fullscreen (auto-hides after copy).
    /// False = full normal desktop window with Collections, Timeline, Notes & Settings.
    popup_mode: bool,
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
    /// Background on-device OCR results: `(item_id, Result<extracted_text, error>)`.
    ocr_results: Arc<Mutex<Vec<(i64, Result<String, String>)>>>,
    ocr_pending_count: Arc<AtomicUsize>,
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
        install_sf_fonts(&cc.egui_ctx);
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
        let _ = history.enforce_retention(settings.retention);
        let items = history.list(HistoryFilter::All, "");
        let cached_stats = history.stats();
        let source_apps = history.distinct_source_apps();
        let collections = history.list_collections();
        let collection_memberships = history.collection_memberships();
        let dismissed = history.list_dismissed_suggestions();
        let collection_suggestions = related::compute_collection_suggestions(
            &items,
            &collections,
            &collection_memberships,
            &dismissed,
            8,
        );
        let related_clusters = related::find_related_clusters(&items, 6);
        let item_groups = history.list_groups();
        let excluded_apps = history.list_excluded_apps();
        let notes = history.list_notes();
        let duplicate_groups = screenshot_intel::find_duplicate_screenshot_groups(&items);
        let failed_ocr_count = history.failed_ocr_items().len();
        let workflows = history.list_workflows();
        let launch_at_login = macos::is_launch_at_login_enabled();
        let ocr_results: Arc<Mutex<Vec<(i64, Result<String, String>)>>> =
            Arc::new(Mutex::new(Vec::new()));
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
        let ocr_pending_count = Arc::new(AtomicUsize::new(0));
        let pending_ocr = history.images_missing_ocr(100);
        if !pending_ocr.is_empty() {
            ocr_pending_count.fetch_add(pending_ocr.len(), Ordering::Relaxed);
            let queue = Arc::clone(&ocr_results);
            let counter = Arc::clone(&ocr_pending_count);
            let ctx_ocr = cc.egui_ctx.clone();
            std::thread::spawn(move || {
                for (id, path) in pending_ocr {
                    let res = ocr::extract_text_checked(&path);
                    if let Ok(mut q) = queue.lock() {
                        q.push((id, res));
                    }
                    counter.fetch_sub(1, Ordering::Relaxed);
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

        let thumb_results: Arc<Mutex<Vec<(String, u32, u32, Vec<u8>)>>> =
            Arc::new(Mutex::new(Vec::new()));
        let preview_img_results: Arc<Mutex<Vec<(String, Result<(u32, u32, Vec<u8>), String>)>>> =
            Arc::new(Mutex::new(Vec::new()));
        let mut classification_cache: HashMap<i64, (String, classifier::TextClassification)> =
            HashMap::new();
        for item in &items {
            if item.kind == ClipKind::Text {
                let cls = classifier::classify_text(item.text_content.as_deref().unwrap_or(""));
                classification_cache.insert(item.id, (item.content_hash.clone(), cls));
            }
        }
        let backup_results: Arc<Mutex<Vec<BackupTaskResult>>> =
            Arc::new(Mutex::new(Vec::new()));
        let smart_board_counts = compute_smart_board_counts(&items);
        let all_items_cache = items.clone();

        Self {
            history,
            clipboard,
            shortcuts,
            settings,
            items,
            item_snippets: HashMap::new(),
            cached_stats,
            filter: HistoryFilter::All,
            date_filter: DateFilter::All,
            app_filter: None,
            collection_filter: None,
            show_advanced_filters: false,
            source_apps,
            collections,
            collection_memberships,
            collection_suggestions,
            related_clusters,
            item_groups,
            excluded_apps,
            selected_collection_id: None,
            selected_smart_board: Some(SmartBoard::CodeJson),
            show_new_col_input: false,
            show_col_suggestions: false,
            new_snippet_buf: String::new(),
            new_collection_name: String::new(),
            renaming_collection_id: None,
            rename_collection_buf: String::new(),
            collection_search: String::new(),
            confirm_delete_collection: None,
            timeline_search: String::new(),
            timeline_date_input: String::new(),
            timeline_exact_day: None,
            timeline_app_filter: None,
            timeline_type_filter: HistoryFilter::All,
            new_excluded_pattern: String::new(),
            new_excluded_name: String::new(),
            last_retention_check: Instant::now(),
            nl_chips: Vec::new(),
            notes,
            editing_note_id: None,
            note_title_buf: String::new(),
            note_body_buf: String::new(),
            note_confirm_delete: None,
            duplicate_groups,
            compare_pair: None,
            failed_ocr_count,
            workflows,
            workflow_preview: None,
            new_workflow_name: String::new(),
            new_workflow_steps: vec![WorkflowStep::TrimWhitespace],
            backup_password: String::new(),
            restore_password: String::new(),
            restore_path_input: String::new(),
            backup_status: None,
            backup_busy: false,
            backup_results,
            pending_restore: None,
            include_secrets_export: false,
            include_secrets_ai: false,
            tab: UiTab::History,
            search: String::new(),
            thumb_cache: HashMap::new(),
            thumb_in_flight: HashSet::new(),
            thumb_results,
            preview_img_results,
            all_items_cache,
            classification_cache,
            smart_board_counts,
            reload_generation: 0,
            board_cache_key: None,
            board_cache_items: Vec::new(),
            timeline_cache_key: None,
            timeline_cache_hits: Vec::new(),
            card_heights: HashMap::new(),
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
            copied_feedback: None,
            selected_index: 0,
            scroll_to_selected: false,
            open_anim_start: (!start_hidden).then(Instant::now),
            open_anim_target_origin: None,
            close_anim_start: None,
            close_anim_origin: None,
            close_anim_restore_focus: false,
            popup_mode: start_hidden,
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
            ocr_pending_count,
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
        let include_secrets = std::mem::take(&mut self.include_secrets_ai);
        let (prepared_text, was_redacted) =
            ai::prepare_ai_input(&input_text, cfg.provider, cfg.effective_base_url(), include_secrets);
        if was_redacted {
            self.set_toast("Detected secret redacted before sending to cloud AI");
        }
        let queue = Arc::clone(&self.ai_results);
        let ctx_ai = ctx.clone();
        std::thread::spawn(move || {
            let res = ai::run_ai_action(&cfg, action, &prepared_text);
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
        self.ocr_pending_count.fetch_add(1, Ordering::Relaxed);
        let queue = Arc::clone(&self.ocr_results);
        let counter = Arc::clone(&self.ocr_pending_count);
        let ctx_ocr = ctx.clone();
        std::thread::spawn(move || {
            let res = ocr::extract_text_checked(&path);
            if let Ok(mut q) = queue.lock() {
                q.push((id, res));
            }
            counter.fetch_sub(1, Ordering::Relaxed);
            ctx_ocr.request_repaint();
        });
    }

    fn retry_failed_ocr(&mut self, ctx: &egui::Context) {
        let failed = self.history.failed_ocr_items();
        if failed.is_empty() {
            self.set_toast("No failed OCR items to retry");
            return;
        }
        let n = failed.len();
        for (id, path) in failed {
            self.spawn_ocr_for_image(ctx, id, path);
        }
        self.set_toast(format!("Retrying OCR for {n} screenshot(s)…"));
    }

    fn reload_items(&mut self) {
        // Offline deterministic Natural Language Search parser (falls back cleanly to FTS5).
        let parsed = nl_search::parse_query(&self.search, &self.source_apps);
        let effective_query = if parsed.is_nl {
            self.nl_chips = parsed.chips.clone();
            parsed.keywords.as_str()
        } else {
            self.nl_chips.clear();
            self.search.as_str()
        };
        let filters = SearchFilters {
            filter: if self.filter != HistoryFilter::All {
                self.filter
            } else {
                parsed.filter.unwrap_or(HistoryFilter::All)
            },
            date: if self.date_filter != DateFilter::All {
                self.date_filter
            } else {
                parsed.date.unwrap_or(DateFilter::All)
            },
            app: self.app_filter.clone().or(parsed.app),
            collection_id: self.collection_filter,
            exact_day: None,
        };
        let hits = self.history.search(effective_query, &filters);
        self.item_snippets.clear();
        self.items.clear();
        for hit in hits {
            if let Some(snip) = hit.snippet {
                self.item_snippets.insert(hit.item.id, snip);
            }
            self.items.push(hit.item);
        }
        self.cached_stats = self.history.stats();
        self.source_apps = self.history.distinct_source_apps();
        self.collections = self.history.list_collections();
        self.collection_memberships = self.history.collection_memberships();
        self.excluded_apps = self.history.list_excluded_apps();
        self.item_groups = self.history.list_groups();
        self.notes = self.history.list_notes();
        self.workflows = self.history.list_workflows();
        self.failed_ocr_count = self.history.failed_ocr_items().len();

        if self
            .selected_collection_id
            .is_some_and(|cid| !self.collections.iter().any(|c| c.id == cid))
        {
            self.selected_collection_id = None;
        }
        if self
            .collection_filter
            .is_some_and(|cid| !self.collections.iter().any(|c| c.id == cid))
        {
            self.collection_filter = None;
        }

        let all_items_fresh = if self.filter == HistoryFilter::All
            && self.search.trim().is_empty()
            && self.date_filter == DateFilter::All
            && self.app_filter.is_none()
            && self.collection_filter.is_none()
        {
            self.items.clone()
        } else {
            self.history.list(HistoryFilter::All, "")
        };
        let dismissed = self.history.list_dismissed_suggestions();
        self.collection_suggestions = related::compute_collection_suggestions(
            &all_items_fresh,
            &self.collections,
            &self.collection_memberships,
            &dismissed,
            8,
        );
        self.related_clusters = related::find_related_clusters(&all_items_fresh, 6);
        self.duplicate_groups = screenshot_intel::find_duplicate_screenshot_groups(&all_items_fresh);
        self.smart_board_counts = compute_smart_board_counts(&all_items_fresh);
        self.all_items_cache = all_items_fresh;
        self.reload_generation = self.reload_generation.wrapping_add(1);

        // Refresh cached classifications only for new or changed text items.
        let mut next_cls_cache = HashMap::with_capacity(self.all_items_cache.len());
        for item in &self.all_items_cache {
            if item.kind == ClipKind::Text {
                if let Some((prev_hash, prev_cls)) = self.classification_cache.get(&item.id) {
                    if prev_hash == &item.content_hash {
                        next_cls_cache.insert(item.id, (prev_hash.clone(), prev_cls.clone()));
                        continue;
                    }
                }
                let cls = classifier::classify_text(item.text_content.as_deref().unwrap_or(""));
                next_cls_cache.insert(item.id, (item.content_hash.clone(), cls));
            }
        }
        self.classification_cache = next_cls_cache;

        let live_all_ids: HashSet<i64> = self.all_items_cache.iter().map(|i| i.id).collect();
        self.card_heights.retain(|id, _| live_all_ids.contains(id));

        if self.items.is_empty() {
            self.selected_index = 0;
        } else if self.selected_index >= self.items.len() {
            self.selected_index = self.items.len() - 1;
        }

        if self.filter == HistoryFilter::All
            && self.search.trim().is_empty()
            && self.date_filter == DateFilter::All
            && self.app_filter.is_none()
            && self.collection_filter.is_none()
        {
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
        self.open_full_app(ctx, self.tab);
    }

    fn open_full_app(&mut self, ctx: &egui::Context, target_tab: UiTab) {
        self.popup_mode = false;
        self.close_anim_start = None;
        self.tab = target_tab;
        self.window_visible = true;
        self.was_app_active = true;
        self.became_active_since_show = true;
        self.popup_opened_at = Some(Instant::now());
        self.enforce_overlay_frames = 0;
        self.focus_search_next_frame = target_tab == UiTab::History && self.preview.is_none();
        self.reload_items();
        macos::set_window_alpha(0.08);
        macos::configure_normal_window();
        macos::set_window_size_animated(580.0, 620.0, true, true);
        self.open_anim_target_origin = macos::get_window_origin();
        self.open_anim_start = Some(Instant::now());
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        ctx.request_repaint();
    }

    fn open_quick_popup(&mut self, ctx: &egui::Context, near_cursor: bool) {
        if let Some(pid) = macos::capture_previous_frontmost_pid() {
            self.prev_frontmost_pid = Some(pid);
        }
        self.popup_mode = true;
        self.close_anim_start = None;
        self.tab = UiTab::History;
        self.preview = None;
        self.compare_pair = None;
        self.workflow_preview = None;
        self.show_advanced_filters = false;
        self.window_visible = true;
        self.was_app_active = true;
        self.became_active_since_show = false;
        self.popup_opened_at = Some(Instant::now());
        self.enforce_overlay_frames = 4;
        self.scroll_to_selected = true;
        self.selected_index = 0;
        self.focus_search_next_frame = true;
        self.reload_items();
        macos::set_window_size_animated(460.0, 480.0, !near_cursor, false);
        if near_cursor {
            macos::position_window_near_cursor();
        }
        let target_origin = macos::get_window_origin();
        self.open_anim_target_origin = target_origin;
        if let Some((x, y)) = target_origin {
            macos::set_window_origin(x, y - 10.0);
        }
        self.open_anim_start = Some(Instant::now());
        macos::set_window_alpha(0.05);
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

    fn dismiss_popup(&mut self, _ctx: &egui::Context, restore_focus: bool) {
        if !self.window_visible || self.close_anim_start.is_some() {
            return;
        }
        // Start lightweight ~100ms fade-out + 8px downward glide before orderOut.
        self.open_anim_start = None;
        self.close_anim_origin = macos::get_window_origin();
        self.close_anim_start = Some(Instant::now());
        self.close_anim_restore_focus = restore_focus;
        self.recording_shortcut = false;
        self.confirm_clear = false;
        _ctx.request_repaint();
    }

    fn finish_dismiss(&mut self, ctx: &egui::Context) {
        let prev_pid = self.prev_frontmost_pid.take();
        let restore_focus = self.close_anim_restore_focus;
        self.window_visible = false;
        self.close_anim_start = None;
        self.close_anim_origin = None;
        self.open_anim_start = None;
        self.open_anim_target_origin = None;
        self.popup_opened_at = None;
        self.became_active_since_show = false;
        self.preview = None;
        macos::set_window_alpha(1.0);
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
        if item.kind == ClipKind::Image {
            let hash = item.content_hash.clone();
            let path = self.history.image_path(&hash);
            let queue = Arc::clone(&self.preview_img_results);
            let ctx_img = ctx.clone();
            std::thread::spawn(move || {
                let res = image_store::load_png_rgba_from_path(&path);
                if let Ok(mut q) = queue.lock() {
                    q.push((hash, res));
                }
                ctx_img.request_repaint();
            });
        }
        let edit_text = if item.kind == ClipKind::Text {
            item.text_content.clone().unwrap_or_default()
        } else {
            String::new()
        };
        self.preview = Some(PreviewState {
            item,
            full_texture: None,
            load_error: None,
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
        if self.window_visible && self.close_anim_start.is_none() {
            self.dismiss_popup(ctx, true);
        } else {
            self.open_quick_popup(ctx, true);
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

        if self.enforce_overlay_frames > 0 && self.popup_mode {
            self.enforce_overlay_frames -= 1;
            macos::configure_fullscreen_overlay();
        }

        // Smooth lightweight ease-out fade + 10px upward glide (90ms) on open.
        if let Some(started) = self.open_anim_start {
            const OPEN_SECS: f64 = 0.09;
            let t = (started.elapsed().as_secs_f64() / OPEN_SECS).clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - t).powi(3);
            macos::set_window_alpha(eased);
            if let Some((tx, ty)) = self.open_anim_target_origin {
                if self.popup_mode {
                    let y = ty - (10.0 * (1.0 - eased));
                    macos::set_window_origin(tx, y);
                }
            }
            if t >= 1.0 {
                self.open_anim_start = None;
                macos::set_window_alpha(1.0);
                if let Some((tx, ty)) = self.open_anim_target_origin.take() {
                    if self.popup_mode {
                        macos::set_window_origin(tx, ty);
                    }
                }
            } else {
                ctx.request_repaint();
            }
        }

        // Smooth lightweight ease-in fade + 8px downward glide (~100ms) on close.
        if let Some(started) = self.close_anim_start {
            const CLOSE_SECS: f64 = 0.10;
            let t = (started.elapsed().as_secs_f64() / CLOSE_SECS).clamp(0.0, 1.0);
            let eased = t * t;
            macos::set_window_alpha(1.0 - eased);
            if let Some((ox, oy)) = self.close_anim_origin {
                if self.popup_mode {
                    macos::set_window_origin(ox, oy - (8.0 * eased));
                }
            }
            if t >= 1.0 {
                self.finish_dismiss(ctx);
            } else {
                ctx.request_repaint();
            }
            return;
        }

        if let Some((_, expires)) = &self.copied_feedback {
            if Instant::now() >= *expires {
                self.copied_feedback = None;
            }
        }

        let app_active_now = macos::is_app_active();
        if self.window_visible && app_active_now {
            self.became_active_since_show = true;
        } else if self.window_visible
            && self.popup_mode
            && !app_active_now
            && self.became_active_since_show
            && !self.recording_shortcut
            && self
                .popup_opened_at
                .is_some_and(|t| t.elapsed() >= Duration::from_millis(350))
        {
            // Clicked outside the Quick Popup -> dismiss smoothly without pulling focus back.
            self.dismiss_popup(ctx, false);
        } else if !self.window_visible && app_active_now && !self.was_app_active {
            // Dock icon / Cmd+Tab click -> open Full App window.
            self.open_full_app(ctx, self.tab);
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
                    self.open_quick_popup(ctx, true);
                } else if id == ids.open_full {
                    self.close_preview();
                    self.open_full_app(ctx, UiTab::History);
                } else if id == ids.toggle_pause {
                    self.toggle_pause();
                } else if id == ids.settings {
                    self.close_preview();
                    self.open_full_app(ctx, UiTab::Settings);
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

        // Drain completed background OCR results and persist into SQLite (tracking failures for retry).
        let finished_ocr: Vec<(i64, Result<String, String>)> = self
            .ocr_results
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        if !finished_ocr.is_empty() {
            for (id, res) in finished_ocr {
                match res {
                    Ok(text) => {
                        self.history.clear_ocr_failure(id);
                        self.history.set_ocr_text(id, &text);
                        if let Some(pr) = self.preview.as_mut() {
                            if pr.item.id == id {
                                pr.item.ocr_text =
                                    if text.is_empty() { None } else { Some(text) };
                            }
                        }
                    }
                    Err(err) => {
                        self.history.record_ocr_failure(id, &err);
                    }
                }
            }
            self.reload_items();
            if self.window_visible {
                ctx.request_repaint();
            }
        }

        // Drain completed background thumbnail decodes.
        let finished_thumbs: Vec<(String, u32, u32, Vec<u8>)> = self
            .thumb_results
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        if !finished_thumbs.is_empty() {
            for (hash, w, h, rgba) in finished_thumbs {
                self.thumb_in_flight.remove(&hash);
                if w > 0 && h > 0 && !rgba.is_empty() && !self.thumb_cache.contains_key(&hash) {
                    let image = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
                    let handle =
                        ctx.load_texture(format!("thumb-{hash}"), image, TextureOptions::LINEAR);
                    self.thumb_cache.insert(hash, handle);
                }
            }
            if self.window_visible {
                ctx.request_repaint();
            }
        }

        // Drain completed background preview full-image decodes.
        let finished_previews: Vec<(String, Result<(u32, u32, Vec<u8>), String>)> = self
            .preview_img_results
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        for (hash, res) in finished_previews {
            if let Some(pr) = self.preview.as_mut() {
                if pr.item.kind == ClipKind::Image && pr.item.content_hash == hash {
                    match res {
                        Ok((w, h, rgba)) => {
                            let image =
                                ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
                            pr.full_texture = Some(ctx.load_texture(
                                format!("preview-{hash}"),
                                image,
                                TextureOptions::LINEAR,
                            ));
                            pr.load_error = None;
                        }
                        Err(err) => {
                            pr.load_error = Some(err);
                        }
                    }
                    if self.window_visible {
                        ctx.request_repaint();
                    }
                }
            }
        }

        // Drain completed background backup/restore operations.
        let finished_backup: Vec<BackupTaskResult> = self
            .backup_results
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        for res in finished_backup {
            self.backup_busy = false;
            match res {
                BackupTaskResult::Created(Ok(summary)) => {
                    self.restore_path_input = summary.path.to_string_lossy().to_string();
                    self.backup_status = Some((
                        true,
                        format!(
                            "Saved encrypted backup ({}) — {}",
                            format_bytes_u64(summary.bytes),
                            summary.path.display()
                        ),
                    ));
                    if let Some(parent) = summary.path.parent() {
                        macos::reveal_folder(parent);
                    }
                }
                BackupTaskResult::Created(Err(err)) => {
                    self.backup_status = Some((false, err));
                }
                BackupTaskResult::Verified(Ok(verified)) => {
                    self.backup_status = Some((
                        true,
                        format!(
                            "Integrity OK! Backup contains {} items. Click Confirm Restore to apply.",
                            verified.item_count
                        ),
                    ));
                    self.pending_restore = Some(verified);
                }
                BackupTaskResult::Verified(Err(err)) => {
                    self.pending_restore = None;
                    self.backup_status = Some((false, err));
                }
                BackupTaskResult::Staged(Ok(())) => {
                    self.pending_restore = None;
                    self.backup_status = Some((
                        true,
                        "Restore staged safely! Quit & reopen ClipMind to apply it (current DB will be saved as clipmind.db.pre-restore).".to_string(),
                    ));
                }
                BackupTaskResult::Staged(Err(err)) => {
                    self.backup_status = Some((false, err));
                }
            }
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
                PollResult::SkippedExcludedApp(app) => {
                    self.set_toast(format!("Skipped copy from excluded app ({app})"));
                    if self.window_visible {
                        ctx.request_repaint();
                    }
                }
                PollResult::SkippedConcealed => {
                    self.set_toast("Skipped concealed / password copy");
                    if self.window_visible {
                        ctx.request_repaint();
                    }
                }
                PollResult::None => {}
            }
        }

        // Periodically enforce automatic retention rules (every 60s; pinned items protected).
        if self.last_retention_check.elapsed() >= Duration::from_secs(60) {
            self.last_retention_check = Instant::now();
            if self.history.enforce_retention(self.settings.retention) > 0 {
                self.reload_items();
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
        const MAX_IN_FLIGHT_THUMBS: usize = 6;
        if self.thumb_in_flight.len() >= MAX_IN_FLIGHT_THUMBS {
            return;
        }
        let budget = MAX_IN_FLIGHT_THUMBS - self.thumb_in_flight.len();
        let missing: Vec<(String, std::path::PathBuf, std::path::PathBuf)> = self
            .items
            .iter()
            .filter(|i| {
                i.kind == ClipKind::Image
                    && !self.thumb_cache.contains_key(&i.content_hash)
                    && !self.thumb_in_flight.contains(&i.content_hash)
            })
            .take(budget)
            .map(|i| {
                let h = i.content_hash.clone();
                let t = self.history.thumb_path(&h);
                let f = self.history.image_path(&h);
                (h, t, f)
            })
            .collect();

        for (hash, thumb_path, full_path) in missing {
            self.thumb_in_flight.insert(hash.clone());
            let queue = Arc::clone(&self.thumb_results);
            let ctx_thumb = ctx.clone();
            std::thread::spawn(move || {
                let path = if thumb_path.exists() {
                    &thumb_path
                } else {
                    &full_path
                };
                let payload = image_store::load_png_rgba_from_path(path)
                    .unwrap_or((0, 0, Vec::new()));
                if let Ok(mut q) = queue.lock() {
                    q.push((hash, payload.0, payload.1, payload.2));
                }
                ctx_thumb.request_repaint();
            });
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
        let on_history_list = self.tab == UiTab::History && self.preview.is_none();
        Frame::new()
            .fill(p.bg_chrome)
            .inner_margin(Margin {
                left: 14,
                right: 14,
                top: 0,
                bottom: 9,
            })
            .stroke(Stroke::new(0.75, p.border))
            .show(ui, |ui| {
                // Dedicated slim top drag grip so dragging empty top chrome moves the popup
                // without ever intercepting clicks or text selection in Search or buttons.
                let (grip_rect, grip_resp) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width().max(60.0), 9.0),
                    Sense::drag(),
                );
                if grip_resp.drag_started() {
                    ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                }
                let pill_w = 34.0;
                let pill_rect = egui::Rect::from_center_size(
                    grip_rect.center(),
                    Vec2::new(pill_w, 3.0),
                );
                ui.painter().rect_filled(
                    pill_rect,
                    CornerRadius::same(2),
                    p.border.linear_multiply(if grip_resp.hovered() { 1.0 } else { 0.6 }),
                );

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;

                    if on_history_list {
                        // Reserve width for the compact right-side controls so search bar fills hero space.
                        let right_controls_w = 152.0;
                        let search_box_w = (ui.available_width() - right_controls_w).max(180.0);
                        let search_id = ui.scope_id().with("hero_search_input");
                        let is_focused = ctx.memory(|m| m.has_focus(search_id));

                        Frame::new()
                            .fill(p.bg_input)
                            .stroke(Stroke::new(
                                if is_focused { 1.4 } else { 1.0 },
                                if is_focused { p.accent_blue } else { p.border },
                            ))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(10, 7))
                            .show(ui, |ui| {
                                ui.set_width((search_box_w - 22.0).max(120.0));
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    ui.label(
                                        RichText::new("⌕")
                                            .size(14.5)
                                            .color(if is_focused {
                                                p.accent_blue_text
                                            } else {
                                                p.text_muted
                                            }),
                                    );
                                    let text_w = if self.search.is_empty() {
                                        ui.available_width().max(60.0)
                                    } else {
                                        (ui.available_width() - 22.0).max(60.0)
                                    };
                                    let response = ui.add(
                                        egui::TextEdit::singleline(&mut self.search)
                                            .id(search_id)
                                            .frame(Frame::NONE)
                                            .desired_width(text_w)
                                            .font(FontId::proportional(13.5))
                                            .text_color(p.text_primary)
                                            .hint_text(
                                                RichText::new(
                                                    "Search clipboard, links, files & OCR…",
                                                )
                                                .size(13.0)
                                                .color(p.text_muted),
                                            ),
                                    );
                                    if self.focus_search_next_frame {
                                        response.request_focus();
                                        self.focus_search_next_frame = false;
                                    }
                                    if response.changed() {
                                        self.selected_index = 0;
                                        self.scroll_to_selected = true;
                                        self.reload_items();
                                    }
                                    if !self.search.is_empty()
                                        && ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("×")
                                                        .size(14.5)
                                                        .color(p.text_secondary),
                                                )
                                                .frame(false),
                                            )
                                            .on_hover_text("Clear search (Esc)")
                                            .clicked()
                                    {
                                        self.search.clear();
                                        self.selected_index = 0;
                                        self.reload_items();
                                    }
                                });
                            });

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 5.0;

                            let settings_btn = egui::Button::new(
                                RichText::new("⚙")
                                    .size(13.5)
                                    .color(p.text_secondary),
                            )
                            .fill(p.bg_button_subtle)
                            .stroke(Stroke::new(1.0, p.border))
                            .corner_radius(CornerRadius::same(8))
                            .min_size(Vec2::new(28.0, 28.0));
                            if ui
                                .add(settings_btn)
                                .on_hover_text("Settings (retention, shortcut, privacy, startup)")
                                .clicked()
                            {
                                self.tab = UiTab::Settings;
                                self.confirm_clear = false;
                                self.close_preview();
                            }

                            let theme_label = match self.settings.theme {
                                ThemeMode::System => "Auto",
                                ThemeMode::Dark => "Dark",
                                ThemeMode::Light => "Light",
                            };
                            let theme_btn = egui::Button::new(
                                RichText::new(theme_label)
                                    .size(11.0)
                                    .color(p.text_secondary),
                            )
                            .fill(p.bg_button_subtle)
                            .stroke(Stroke::new(1.0, p.border))
                            .corner_radius(CornerRadius::same(8))
                            .min_size(Vec2::new(38.0, 28.0));
                            if ui
                                .add(theme_btn)
                                .on_hover_text("Switch theme: Auto → Light → Dark")
                                .clicked()
                            {
                                self.cycle_theme(ctx);
                            }

                            let (dot, color, tip) = if self.settings.monitoring_paused {
                                (
                                    "II",
                                    p.accent_amber,
                                    "Monitoring paused — click to resume",
                                )
                            } else {
                                (
                                    "●",
                                    p.accent_green,
                                    "Monitoring live — click to pause",
                                )
                            };
                            let pill = egui::Button::new(
                                RichText::new(dot).size(11.0).strong().color(color),
                            )
                            .fill(color.linear_multiply(if p.is_dark { 0.16 } else { 0.12 }))
                            .stroke(Stroke::new(1.0, color.linear_multiply(0.42)))
                            .corner_radius(CornerRadius::same(8))
                            .min_size(Vec2::new(28.0, 28.0));
                            if ui.add(pill).on_hover_text(tip).clicked() {
                                self.toggle_pause();
                            }
                        });
                    } else {
                        let back_btn = secondary_button("← History", p);
                        if ui.add(back_btn).clicked() {
                            self.tab = UiTab::History;
                            self.recording_shortcut = false;
                            self.close_preview();
                            self.focus_search_next_frame = true;
                            self.reload_items();
                        }
                        ui.add_space(4.0);
                        let title = match self.tab {
                            UiTab::Settings => "Settings",
                            UiTab::Collections => "Collections",
                            UiTab::Timeline => "Timeline",
                            UiTab::Notes => "Notes",
                            UiTab::History => "Preview",
                        };
                        ui.label(
                            RichText::new(title)
                                .font(FontId::proportional(15.5))
                                .strong()
                                .color(p.text_primary),
                        );

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 5.0;
                            let theme_label = match self.settings.theme {
                                ThemeMode::System => "Auto",
                                ThemeMode::Dark => "Dark",
                                ThemeMode::Light => "Light",
                            };
                            let theme_btn = egui::Button::new(
                                RichText::new(theme_label)
                                    .size(11.0)
                                    .color(p.text_secondary),
                            )
                            .fill(p.bg_button_subtle)
                            .stroke(Stroke::new(1.0, p.border))
                            .corner_radius(CornerRadius::same(8));
                            if ui
                                .add(theme_btn)
                                .on_hover_text("Switch theme: Auto → Light → Dark")
                                .clicked()
                            {
                                self.cycle_theme(ctx);
                            }

                            let (status_text, status_color) = if self.settings.monitoring_paused {
                                ("Paused", p.accent_amber)
                            } else {
                                ("● Live", p.accent_green)
                            };
                            let pill = egui::Button::new(
                                RichText::new(status_text)
                                    .size(11.0)
                                    .strong()
                                    .color(status_color),
                            )
                            .fill(
                                status_color
                                    .linear_multiply(if p.is_dark { 0.16 } else { 0.12 }),
                            )
                            .stroke(Stroke::new(1.0, status_color.linear_multiply(0.42)))
                            .corner_radius(CornerRadius::same(8));
                        if ui
                            .add(pill)
                            .on_hover_text("Click to pause or resume clipboard capture")
                            .clicked()
                        {
                            self.toggle_pause();
                        }
                        });
                    }
                });

                // Compact mode-aware header switcher:
                // - Quick Popup mode: focused strictly on Recent + "⤢ Full App" button.
                // - Full App mode: full tab workspace + "⤡ Quick" button.
                if self.preview.is_none() {
                    ui.add_space(7.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        if self.popup_mode {
                            ui.label(
                                RichText::new("Recent")
                                    .size(11.5)
                                    .strong()
                                    .color(p.text_primary),
                            );
                            ui.label(
                                RichText::new("•  Copy to paste & auto-hide")
                                    .size(10.5)
                                    .color(p.text_muted),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let full_btn = egui::Button::new(
                                    RichText::new("⤢ Full App")
                                        .size(10.5)
                                        .strong()
                                        .color(p.accent_blue_text),
                                )
                                .fill(p.accent_blue.linear_multiply(if p.is_dark { 0.16 } else { 0.10 }))
                                .stroke(Stroke::new(1.0, p.accent_blue.linear_multiply(0.45)))
                                .corner_radius(CornerRadius::same(7));
                                if ui
                                    .add(full_btn)
                                    .on_hover_text("Open full window (Collections, Timeline, Notes & Settings)")
                                    .clicked()
                                {
                                    self.open_full_app(ctx, UiTab::History);
                                }
                            });
                        } else {
                            for (target_tab, label) in [
                                (UiTab::History, "Recent"),
                                (UiTab::Collections, "Collections"),
                                (UiTab::Timeline, "Timeline"),
                                (UiTab::Notes, "Notes"),
                                (UiTab::Settings, "Settings"),
                            ] {
                                let active = self.tab == target_tab;
                                let chip_text = if target_tab == UiTab::Collections
                                    && !self.collection_suggestions.is_empty()
                                {
                                    format!("{label} •{}", self.collection_suggestions.len())
                                } else {
                                    label.to_string()
                                };
                                let btn = egui::Button::new(
                                    RichText::new(chip_text)
                                        .size(11.0)
                                        .strong()
                                        .color(if active {
                                            p.on_accent
                                        } else {
                                            p.text_secondary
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
                                    self.tab = target_tab;
                                    self.confirm_clear = false;
                                    self.recording_shortcut = false;
                                    self.close_preview();
                                    if target_tab == UiTab::History {
                                        self.focus_search_next_frame = true;
                                    }
                                    self.reload_items();
                                }
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .add(secondary_button("⤡ Quick", p))
                                    .on_hover_text("Switch to compact fullscreen Quick Popup mode")
                                    .clicked()
                                {
                                    self.open_quick_popup(ctx, false);
                                }
                            });
                        }
                    });
                }
            });
    }

    fn render_history_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, p: &Palette) {
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.preview.is_some() {
                self.close_preview();
                self.focus_search_next_frame = true;
            } else if !self.search.is_empty() {
                self.search.clear();
                self.selected_index = 0;
                self.reload_items();
                self.focus_search_next_frame = true;
            } else {
                self.hide_window(ctx);
                return;
            }
        }

        if self.compare_pair.is_some() {
            self.render_compare_panel(ui, ctx, p);
            return;
        }

        if self.workflow_preview.is_some() {
            self.render_workflow_preview(ui, ctx, p);
            return;
        }

        if self.preview.is_some() {
            self.render_preview_panel(ui, ctx, p);
            return;
        }

        // Keyboard-first navigation while popup list is open (works even with Search focused!).
        let (down_pressed, up_pressed, enter_pressed, cmd_enter, cmd_y, cmd_shift_p, cmd_back, cmd_f) =
            ctx.input(|i| {
                let cmd = i.modifiers.mac_cmd || i.modifiers.command;
                (
                    i.key_pressed(egui::Key::ArrowDown),
                    i.key_pressed(egui::Key::ArrowUp),
                    i.key_pressed(egui::Key::Enter) && !cmd && !i.modifiers.alt,
                    i.key_pressed(egui::Key::Enter) && cmd,
                    i.key_pressed(egui::Key::Y) && cmd,
                    i.key_pressed(egui::Key::P) && cmd && i.modifiers.shift,
                    i.key_pressed(egui::Key::Backspace) && cmd,
                    i.key_pressed(egui::Key::F) && cmd,
                )
            });

        if cmd_f {
            self.focus_search_next_frame = true;
        }
        if !self.items.is_empty() {
            if down_pressed {
                self.selected_index = (self.selected_index + 1).min(self.items.len() - 1);
                self.scroll_to_selected = true;
            }
            if up_pressed {
                self.selected_index = self.selected_index.saturating_sub(1);
                self.scroll_to_selected = true;
            }
            let clamped = self.selected_index.min(self.items.len() - 1);
            if enter_pressed || cmd_enter {
                if let Some(item) = self.items.get(clamped).cloned() {
                    match self.history.restore_item(&item, &mut self.clipboard) {
                        Ok(()) => {
                            self.copied_feedback =
                                Some((item.id, Instant::now() + Duration::from_millis(1200)));
                            self.set_toast("✓ Copied to clipboard");
                            if enter_pressed && (self.popup_mode || self.settings.hide_after_copy) {
                                self.hide_window(ctx);
                                return;
                            }
                        }
                        Err(err) => self.set_toast(format!("Copy failed: {err}")),
                    }
                }
            } else if cmd_y {
                if let Some(item) = self.items.get(clamped).cloned() {
                    self.open_preview(ctx, item);
                    return;
                }
            } else if cmd_shift_p {
                if let Some(item) = self.items.get(clamped).cloned() {
                    let new_pinned = !item.pinned;
                    self.history.set_pinned(item.id, new_pinned);
                    self.reload_items();
                    self.set_toast(if new_pinned {
                        "Pinned to top"
                    } else {
                        "Unpinned item"
                    });
                }
            } else if cmd_back {
                if let Some(item) = self.items.get(clamped).cloned() {
                    self.selected_order.retain(|&x| x != item.id);
                    if self.step_paste_cursor >= self.selected_order.len() {
                        self.step_paste_cursor = 0;
                    }
                    if let Some(removed_hash) = self.history.delete_item(item.id) {
                        self.thumb_cache.remove(&removed_hash);
                    }
                    self.reload_items();
                    self.set_toast("Item deleted");
                }
            }
        }

        // Compact wrapped filter tab strip (All, Text, Images, Files, Links, Pinned) + Advanced Filters toggle.
        let ocr_pending = self.ocr_pending_count.load(Ordering::Relaxed);
        let has_adv = self.date_filter != DateFilter::All
            || self.app_filter.is_some()
            || self.collection_filter.is_some();
        Frame::new()
            .fill(p.bg_app)
            .inner_margin(Margin {
                left: 14,
                right: 14,
                top: 9,
                bottom: 6,
            })
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(5.0, 5.0);
                    for (f, label) in [
                        (
                            HistoryFilter::All,
                            format!("All {}", self.cached_stats.total_items),
                        ),
                        (
                            HistoryFilter::Text,
                            format!("Text {}", self.cached_stats.text_items),
                        ),
                        (
                            HistoryFilter::Images,
                            format!("Images {}", self.cached_stats.image_items),
                        ),
                        (
                            HistoryFilter::Files,
                            format!("Files {}", self.cached_stats.file_items),
                        ),
                        (
                            HistoryFilter::Links,
                            format!("Links {}", self.cached_stats.link_items),
                        ),
                        (
                            HistoryFilter::Pinned,
                            format!("Pinned {}", self.cached_stats.pinned_items),
                        ),
                    ] {
                        let active = self.filter == f;
                        let active_color = match f {
                            HistoryFilter::Pinned => p.accent_amber,
                            HistoryFilter::Images => p.accent_green,
                            _ => p.accent_blue,
                        };
                        let btn = egui::Button::new(
                            RichText::new(label)
                                .size(11.0)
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
                        .corner_radius(CornerRadius::same(9));
                        if ui.add(btn).clicked() {
                            self.filter = f;
                            self.selected_index = 0;
                            self.scroll_to_selected = true;
                            self.reload_items();
                        }
                    }

                    let filter_btn_label = if self.show_advanced_filters {
                        "▴ Filters"
                    } else if has_adv {
                        "▾ Filters •"
                    } else {
                        "▾ Filters"
                    };
                    let filter_btn = egui::Button::new(
                        RichText::new(filter_btn_label)
                            .size(10.5)
                            .strong()
                            .color(if has_adv || self.show_advanced_filters {
                                p.accent_blue_text
                            } else {
                                p.text_secondary
                            }),
                    )
                    .fill(if has_adv {
                        p.accent_blue.linear_multiply(if p.is_dark { 0.18 } else { 0.10 })
                    } else {
                        p.bg_card
                    })
                    .stroke(Stroke::new(
                        1.0,
                        if has_adv { p.accent_blue } else { p.border },
                    ))
                    .corner_radius(CornerRadius::same(9));
                    if ui
                        .add(filter_btn)
                        .on_hover_text("Filter by Date, Source App, or Collection")
                        .clicked()
                    {
                        self.show_advanced_filters = !self.show_advanced_filters;
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!(
                                "{}/{}",
                                self.cached_stats.total_items, self.settings.max_items
                            ))
                            .size(10.5)
                            .color(p.text_muted),
                        );
                        if ocr_pending > 0 {
                            ui.label(
                                RichText::new(format!("OCR ({ocr_pending})…"))
                                    .size(10.5)
                                    .color(p.accent_green),
                            );
                        }
                    });
                });

                if !self.nl_chips.is_empty() {
                    ui.add_space(5.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                        ui.label(
                            RichText::new("Understood:")
                                .size(10.0)
                                .color(p.text_muted),
                        );
                        for chip in &self.nl_chips {
                            Frame::new()
                                .fill(p.accent_blue.linear_multiply(if p.is_dark { 0.22 } else { 0.12 }))
                                .stroke(Stroke::new(1.0, p.accent_blue.linear_multiply(0.45)))
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(Margin::symmetric(6, 1))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(chip)
                                            .size(10.0)
                                            .strong()
                                            .color(p.accent_blue_text),
                                    );
                                });
                        }
                    });
                }

                if self.failed_ocr_count > 0
                    || (self.filter == HistoryFilter::Images && !self.duplicate_groups.is_empty())
                {
                    ui.add_space(5.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                        if self.filter == HistoryFilter::Images && !self.duplicate_groups.is_empty()
                        {
                            let dup_count = self.duplicate_groups.len();
                            let btn = egui::Button::new(
                                RichText::new(format!("Compare Duplicates ({dup_count})"))
                                    .size(10.5)
                                    .strong()
                                    .color(p.accent_amber),
                            )
                            .fill(p.accent_amber.linear_multiply(0.14))
                            .stroke(Stroke::new(1.0, p.accent_amber.linear_multiply(0.45)))
                            .corner_radius(CornerRadius::same(7));
                            if ui.add(btn).clicked() {
                                if let Some(grp) = self.duplicate_groups.first() {
                                    if grp.len() >= 2 {
                                        self.compare_pair = Some((grp[0].clone(), grp[1].clone()));
                                    }
                                }
                            }
                        }
                        if self.failed_ocr_count > 0 {
                            let failed = self.failed_ocr_count;
                            if ui
                                .add(secondary_button(&format!("Retry Failed OCR ({failed})"), p))
                                .clicked()
                            {
                                self.retry_failed_ocr(ctx);
                            }
                        }
                    });
                }

                if self.show_advanced_filters {
                    ui.add_space(6.0);
                    Frame::new()
                        .fill(p.bg_card)
                        .stroke(Stroke::new(0.85, p.border))
                        .corner_radius(CornerRadius::same(9))
                        .inner_margin(Margin::symmetric(10, 7))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                                ui.label(RichText::new("Date:").size(10.5).color(p.text_muted));
                                for df in DateFilter::ALL {
                                    let active = self.date_filter == df;
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(df.label()).size(10.5).color(
                                                    if active {
                                                        p.on_accent
                                                    } else {
                                                        p.text_secondary
                                                    },
                                                ),
                                            )
                                            .fill(if active {
                                                p.accent_blue
                                            } else {
                                                p.bg_button_subtle
                                            })
                                            .corner_radius(CornerRadius::same(6)),
                                        )
                                        .clicked()
                                    {
                                        self.date_filter = df;
                                        self.selected_index = 0;
                                        self.reload_items();
                                    }
                                }
                            });
                            if !self.source_apps.is_empty() {
                                ui.add_space(4.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                                    ui.label(RichText::new("App:").size(10.5).color(p.text_muted));
                                    let any_active = self.app_filter.is_none();
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("Any").size(10.5).color(
                                                    if any_active {
                                                        p.on_accent
                                                    } else {
                                                        p.text_secondary
                                                    },
                                                ),
                                            )
                                            .fill(if any_active {
                                                p.accent_blue
                                            } else {
                                                p.bg_button_subtle
                                            })
                                            .corner_radius(CornerRadius::same(6)),
                                        )
                                        .clicked()
                                    {
                                        self.app_filter = None;
                                        self.selected_index = 0;
                                        self.reload_items();
                                    }
                                    for app in self.source_apps.clone().into_iter().take(8) {
                                        let active = self.app_filter.as_deref() == Some(app.as_str());
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(&app).size(10.5).color(
                                                        if active {
                                                            p.on_accent
                                                        } else {
                                                            p.text_secondary
                                                        },
                                                    ),
                                                )
                                                .fill(if active {
                                                    p.accent_blue
                                                } else {
                                                    p.bg_button_subtle
                                                })
                                                .corner_radius(CornerRadius::same(6)),
                                            )
                                            .clicked()
                                        {
                                            self.app_filter = Some(app);
                                            self.selected_index = 0;
                                            self.reload_items();
                                        }
                                    }
                                });
                            }
                            if !self.collections.is_empty() {
                                ui.add_space(4.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                                    ui.label(
                                        RichText::new("Collection:").size(10.5).color(p.text_muted),
                                    );
                                    let any_col = self.collection_filter.is_none();
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("Any").size(10.5).color(if any_col {
                                                    p.on_accent
                                                } else {
                                                    p.text_secondary
                                                }),
                                            )
                                            .fill(if any_col {
                                                p.accent_blue
                                            } else {
                                                p.bg_button_subtle
                                            })
                                            .corner_radius(CornerRadius::same(6)),
                                        )
                                        .clicked()
                                    {
                                        self.collection_filter = None;
                                        self.selected_index = 0;
                                        self.reload_items();
                                    }
                                    for col in self.collections.clone() {
                                        let active = self.collection_filter == Some(col.id);
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(&col.name).size(10.5).color(
                                                        if active {
                                                            p.on_accent
                                                        } else {
                                                            p.text_secondary
                                                        },
                                                    ),
                                                )
                                                .fill(if active {
                                                    p.accent_blue
                                                } else {
                                                    p.bg_button_subtle
                                                })
                                                .corner_radius(CornerRadius::same(6)),
                                            )
                                            .clicked()
                                        {
                                            self.collection_filter = Some(col.id);
                                            self.selected_index = 0;
                                            self.reload_items();
                                        }
                                    }
                                });
                            }
                            if has_adv {
                                ui.add_space(4.0);
                                if ui.add(secondary_button("Reset Filters", p)).clicked() {
                                    self.date_filter = DateFilter::All;
                                    self.app_filter = None;
                                    self.collection_filter = None;
                                    self.selected_index = 0;
                                    self.reload_items();
                                }
                            }
                        });
                }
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
            let mut do_create_note = false;
            let mut do_export_bundle = false;
            let mut do_add_to_col: Option<i64> = None;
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

                            if !self.collections.is_empty() {
                                ui.menu_button("+ Board", |ui| {
                                    for col in &self.collections {
                                        if ui.button(&col.name).clicked() {
                                            do_add_to_col = Some(col.id);
                                            ui.close();
                                        }
                                    }
                                });
                            }

                            ui.checkbox(&mut self.include_secrets_export, "Secrets")
                                .on_hover_text("Include detected secrets in this export/note (off by default)");

                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Export")
                                            .size(11.0)
                                            .color(p.text_primary),
                                    )
                                    .fill(p.bg_card)
                                    .stroke(Stroke::new(1.0, p.border))
                                    .corner_radius(CornerRadius::same(7)),
                                )
                                .on_hover_text("Export ordered bundle folder with index.md")
                                .clicked()
                            {
                                do_export_bundle = true;
                            }

                            let note_btn = egui::Button::new(
                                RichText::new("Create Note")
                                    .size(11.0)
                                    .color(p.text_primary),
                            )
                            .fill(p.bg_card)
                            .stroke(Stroke::new(1.0, p.border))
                            .corner_radius(CornerRadius::same(7));
                            if ui
                                .add(note_btn)
                                .on_hover_text("Convert selected items into a local Markdown note")
                                .clicked()
                            {
                                do_create_note = true;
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
            } else if let Some(col_id) = do_add_to_col {
                let n = self.selected_order.len();
                for &id in &self.selected_order {
                    self.history.add_item_to_collection(col_id, id);
                }
                self.reload_items();
                self.set_toast(format!("Added {n} item(s) to board"));
            } else if do_export_bundle {
                let include = std::mem::take(&mut self.include_secrets_export);
                match self
                    .history
                    .export_bundle_to_folder(&self.selected_order, include)
                {
                    Ok(dir) => {
                        macos::reveal_folder(&dir);
                        self.set_toast(if include {
                            "Exported bundle folder (with secrets)"
                        } else {
                            "Exported bundle folder (secrets redacted)"
                        });
                    }
                    Err(err) => self.set_toast(err),
                }
            } else if do_create_note {
                let include = std::mem::take(&mut self.include_secrets_export);
                let mut selected_items = Vec::new();
                for &id in &self.selected_order {
                    if let Some(it) = self.history.get_item_by_id(id) {
                        selected_items.push(it);
                    }
                }
                let default_title = format!(
                    "Notes — {}",
                    chrono::Local::now().format("%b %d, %I:%M %p")
                );
                let md = screenshot_intel::build_note_markdown(
                    &default_title,
                    &selected_items,
                    "",
                    include,
                );
                self.editing_note_id = None;
                self.note_title_buf = default_title;
                self.note_body_buf = md;
                self.tab = UiTab::Notes;
                self.set_toast("Drafted Markdown note — edit & Save");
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
        // Reserve horizontal space for outer margins (14 left + 14 right) and scrollbar (~12px)
        // so cards and action buttons NEVER clip past the right edge of the window.
        let card_outer_w = (ui.available_width() - 40.0).max(240.0);
        let do_scroll_to_selected = std::mem::take(&mut self.scroll_to_selected);

        egui::ScrollArea::vertical()
            .id_salt("history_scroll")
            .auto_shrink([false, false])
            .show_viewport(ui, |ui, viewport| {
                Frame::new()
                    .inner_margin(Margin {
                        left: 14,
                        right: 14,
                        top: 2,
                        bottom: 10,
                    })
                    .show(ui, |ui| {
                        ui.set_max_width(card_outer_w);
                        if self.items.is_empty() {
                            ui.add_space(72.0);
                            ui.vertical_centered(|ui| {
                                let (icon, title, subtitle) = if !self.search.trim().is_empty() {
                                    (
                                        "⌕",
                                        "No matching items",
                                        "Try another search term or press Esc to clear.",
                                    )
                                } else if self.settings.monitoring_paused
                                    && self.filter == HistoryFilter::All
                                {
                                    (
                                        "II",
                                        "Monitoring is paused",
                                        "Click the amber pill in the top bar to resume saving copies.",
                                    )
                                } else {
                                    match self.filter {
                                        HistoryFilter::Pinned => (
                                            "☆",
                                            "No pinned items yet",
                                            "Hover any item and click Pin (or press ⌘⇧P) to keep it here.",
                                        ),
                                        HistoryFilter::Text => (
                                            "T",
                                            "No text snippets saved",
                                            "Copy any text with ⌘C — snippets, code, and JSON appear here.",
                                        ),
                                        HistoryFilter::Images => (
                                            "▣",
                                            "No images or screenshots yet",
                                            "Copy an image or take a screenshot — Vision OCR indexes it offline.",
                                        ),
                                        HistoryFilter::Files => (
                                            "◫",
                                            "No file entries tracked yet",
                                            "Screenshots saved to Desktop or copied from Finder appear here.",
                                        ),
                                        HistoryFilter::Links => (
                                            "↗",
                                            "No links saved yet",
                                            "Copy a URL or take a screenshot in Chrome, Safari, Arc, or Brave.",
                                        ),
                                        HistoryFilter::All => (
                                            "□",
                                            "Your clipboard history is empty",
                                            "Copy any text or image (⌘C) up to 10 MB — it saves automatically.",
                                        ),
                                    }
                                };
                                Frame::new()
                                    .fill(p.bg_card)
                                    .stroke(Stroke::new(1.0, p.border))
                                    .corner_radius(CornerRadius::same(14))
                                    .inner_margin(Margin::symmetric(16, 12))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(icon)
                                                .size(20.0)
                                                .strong()
                                                .color(p.text_muted),
                                        );
                                    });
                                ui.add_space(12.0);
                                ui.label(
                                    RichText::new(title)
                                        .size(14.5)
                                        .strong()
                                        .color(p.text_primary),
                                );
                                ui.add_space(5.0);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(subtitle).size(12.0).color(p.text_muted),
                                    )
                                    .wrap(),
                                );
                            });
                            return;
                        }

                        let content_top_y = ui.cursor().min.y;
                        let cull_top = viewport.min.y - 260.0;
                        let cull_bottom = viewport.max.y + 260.0;
                        for (idx, item) in self.items.iter().enumerate() {
                            let is_selected = idx == self.selected_index;
                            let est_h = self
                                .card_heights
                                .get(&item.id)
                                .copied()
                                .unwrap_or(if item.kind == ClipKind::Image {
                                    170.0
                                } else {
                                    82.0
                                });
                            let rel_y = ui.cursor().min.y - content_top_y;
                            let in_viewport =
                                rel_y + est_h >= cull_top && rel_y <= cull_bottom;
                            if !in_viewport && !(do_scroll_to_selected && is_selected) {
                                ui.allocate_space(Vec2::new(card_outer_w, est_h));
                                ui.add_space(6.0);
                                continue;
                            }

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
                            let just_copied = self
                                .copied_feedback
                                .is_some_and(|(cid, exp)| cid == item.id && Instant::now() < exp);
                            let cached_cls = self
                                .classification_cache
                                .get(&item.id)
                                .map(|(_, c)| c);

                            let (card_rect, card_action) = draw_clip_card(
                                ui,
                                idx,
                                item,
                                cached_cls,
                                thumb_tex,
                                order_num,
                                is_selected,
                                just_copied,
                                card_outer_w,
                                self.settings.mask_secrets,
                                !self.search.trim().is_empty(),
                                self.item_snippets.get(&item.id).map(String::as_str),
                                &self.search,
                                &self.collections,
                                &self.collection_memberships,
                                &self.workflows,
                                p,
                            );
                            if card_rect.height() > 16.0 {
                                self.card_heights.insert(item.id, card_rect.height());
                            }
                            if do_scroll_to_selected && is_selected {
                                ui.scroll_to_rect(card_rect, Some(Align::Center));
                            }
                            if let Some(ca) = card_action {
                                action = Some(ca);
                            }
                            ui.add_space(6.0);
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
                    self.selected_index = idx;
                    if let Some(item) = self.items.get(idx).cloned() {
                        match self.history.restore_item(&item, &mut self.clipboard) {
                            Ok(()) => {
                                self.copied_feedback =
                                    Some((item.id, Instant::now() + Duration::from_millis(1200)));
                                self.set_toast("✓ Copied to clipboard");
                                if self.popup_mode || self.settings.hide_after_copy {
                                    self.hide_window(ctx);
                                }
                            }
                            Err(err) => self.set_toast(format!("Copy failed: {err}")),
                        }
                    }
                }
                CardAction::CopyKeepOpen(idx) => {
                    self.selected_index = idx;
                    if let Some(item) = self.items.get(idx).cloned() {
                        match self.history.restore_item(&item, &mut self.clipboard) {
                            Ok(()) => {
                                self.copied_feedback =
                                    Some((item.id, Instant::now() + Duration::from_millis(1200)));
                                self.set_toast("✓ Copied to clipboard");
                            }
                            Err(err) => self.set_toast(format!("Copy failed: {err}")),
                        }
                    }
                }
                CardAction::Preview(idx) => {
                    self.selected_index = idx;
                    if let Some(item) = self.items.get(idx).cloned() {
                        self.open_preview(ctx, item);
                    }
                }
                CardAction::OpenSource(idx) => {
                    if let Some(item) = self.items.get(idx) {
                        let res = if let Some(path) = item.source_file_path.as_deref() {
                            screenshot_source::open_screenshot_source(std::path::Path::new(path))
                                .map(|_| ())
                        } else if let Some(url) = item.source_url.as_deref() {
                            screenshot_source::open_url(url)
                        } else {
                            let stored = self.history.image_path(&item.content_hash);
                            screenshot_source::open_screenshot_source(&stored).map(|_| ())
                        };
                        match res {
                            Ok(()) => self.set_toast("Opened original source"),
                            Err(err) => self.set_toast(format!("Source unavailable: {err}")),
                        }
                    }
                }
                CardAction::CopyOcr(idx) => {
                    if let Some(ocr) = self
                        .items
                        .get(idx)
                        .and_then(|i| i.ocr_text.as_deref())
                        .filter(|s| !s.trim().is_empty())
                    {
                        match self.clipboard.write_text(ocr) {
                            Ok(()) => {
                                self.history.sync_change_count();
                                self.set_toast("✓ Copied OCR text");
                            }
                            Err(err) => self.set_toast(format!("Copy failed: {err}")),
                        }
                    }
                }
                CardAction::ToggleCollection(col_id, item_id) => {
                    let already_in = self
                        .collection_memberships
                        .get(&col_id)
                        .is_some_and(|set| set.contains(&item_id));
                    if already_in {
                        self.history.remove_item_from_collection(col_id, item_id);
                        self.set_toast("Removed from collection");
                    } else {
                        self.history.add_item_to_collection(col_id, item_id);
                        self.set_toast("Added to collection");
                    }
                    self.reload_items();
                }
                CardAction::GoToCollections => {
                    self.tab = UiTab::Collections;
                    self.close_preview();
                    self.reload_items();
                }
                CardAction::QuickTransform(idx, kind) => {
                    if let Some(item) = self.items.get(idx) {
                        let raw = item.text_content.as_deref().unwrap_or("");
                        let (title, res) = match kind {
                            "clean_url" => ("Clean URL Preview", Ok(ai::clean_url(raw))),
                            "format_json" => ("Formatted JSON Preview", ai::format_json(raw)),
                            "minify_json" => ("Minified JSON Preview", ai::minify_json(raw)),
                            "validate_json" => {
                                let valid = serde_json::from_str::<serde_json::Value>(raw.trim());
                                (
                                    "JSON Validation",
                                    match valid {
                                        Ok(_) => Ok("✓ Valid JSON".to_string()),
                                        Err(e) => Err(format!("Invalid JSON: {e}")),
                                    },
                                )
                            }
                            "trim" => ("Trimmed Whitespace Preview", Ok(ai::trim_whitespace(raw))),
                            "title_case" => ("Title Case Preview", Ok(ai::to_title_case(raw))),
                            "summary" => ("Quick Summary (0 MB)", Ok(ai::quick_summary(raw, 3))),
                            _ => ("Preview", Ok(raw.to_string())),
                        };
                        match res {
                            Ok(out) => {
                                self.workflow_preview = Some((title.to_string(), out));
                            }
                            Err(err) => self.set_toast(err),
                        }
                    }
                }
                CardAction::RunWorkflow(idx, wf_id) => {
                    if let (Some(item), Some(wf)) = (
                        self.items.get(idx),
                        self.workflows.iter().find(|w| w.id == wf_id),
                    ) {
                        let raw = item.text_content.as_deref().unwrap_or("");
                        let ai_cfg = (self.settings.ai_provider != AiProvider::Off)
                            .then(|| self.ai_config());
                        match workflows::run_workflow(wf, raw, ai_cfg.as_ref()) {
                            Ok(out) => {
                                self.workflow_preview = Some((wf.name.clone(), out));
                            }
                            Err(err) => self.set_toast(err),
                        }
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
                                if ai::is_cloud_request(
                                    self.settings.ai_provider,
                                    &self.settings.ai_base_url,
                                ) && classifier::classify_text(&src_text).secret.is_some()
                                {
                                    ui.checkbox(
                                        &mut self.include_secrets_ai,
                                        "Include detected secret",
                                    )
                                    .on_hover_text(
                                        "Cloud AI redacts detected secrets by default. Check only for this action if you want to send the raw value.",
                                    );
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
                                    } else {
                                        ui.label(
                                            RichText::new("Loading image preview…")
                                                .size(12.5)
                                                .color(p.text_muted),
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

    fn render_collections_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, p: &Palette) {
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.tab = UiTab::History;
            self.focus_search_next_frame = true;
            return;
        }

        let card_outer_w = (ui.available_width() - 32.0).max(240.0);

        // Ensure something useful is always selected (defaults to Code & JSON Smart Board).
        if self.selected_collection_id.is_none() && self.selected_smart_board.is_none() {
            self.selected_smart_board = Some(SmartBoard::CodeJson);
        }

        // Collect board items from the cached snapshot (recomputed only when selection/search/history changes).
        let active_custom_col = self
            .selected_collection_id
            .and_then(|cid| self.collections.iter().find(|c| c.id == cid).cloned());
        let search_q = self.collection_search.trim().to_ascii_lowercase();
        let board_key = (
            self.selected_collection_id,
            self.selected_smart_board,
            search_q.clone(),
            self.reload_generation,
        );
        if self.board_cache_key.as_ref() != Some(&board_key) {
            self.board_cache_items = if let Some(ref col) = active_custom_col {
                let member_ids = self.collection_memberships.get(&col.id);
                self.all_items_cache
                    .iter()
                    .filter(|it| member_ids.is_some_and(|set| set.contains(&it.id)))
                    .filter(|it| item_matches_simple_search(it, &search_q))
                    .cloned()
                    .collect()
            } else if let Some(sb) = self.selected_smart_board {
                self.all_items_cache
                    .iter()
                    .filter(|it| sb.matches(it))
                    .filter(|it| item_matches_simple_search(it, &search_q))
                    .cloned()
                    .collect()
            } else {
                Vec::new()
            };
            self.board_cache_key = Some(board_key);
        }
        let board_items = self.board_cache_items.clone();
        let smart_board_counts = self.smart_board_counts;
        let quick_add_preview: Vec<(i64, String)> = if let Some(ref col) = active_custom_col {
            let already = self.collection_memberships.get(&col.id);
            self.all_items_cache
                .iter()
                .filter(|it| !already.is_some_and(|s| s.contains(&it.id)))
                .take(4)
                .map(|it| {
                    let lbl: String = if it.is_sensitive() && self.settings.mask_secrets {
                        "Masked key".to_string()
                    } else {
                        it.preview_title().chars().take(18).collect()
                    };
                    (it.id, lbl)
                })
                .collect()
        } else {
            Vec::new()
        };

        let board_title = active_custom_col
            .as_ref()
            .map(|c| c.name.clone())
            .or_else(|| self.selected_smart_board.map(|s| s.label().to_string()))
            .unwrap_or_else(|| "Board".to_string());

        let mut pending_copy: Option<ClipItem> = None;
        let mut pending_preview: Option<ClipItem> = None;
        let mut pending_pin: Option<(i64, bool)> = None;
        let mut pending_remove_from_col: Option<(i64, i64)> = None;
        let mut pending_copy_all = false;
        let mut pending_save_note = false;
        let mut pending_export_md: Option<i64> = None;

        egui::ScrollArea::vertical()
            .id_salt("collections_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Frame::new()
                    .inner_margin(Margin {
                        left: 14,
                        right: 14,
                        top: 8,
                        bottom: 14,
                    })
                    .show(ui, |ui| {
                        ui.set_max_width(card_outer_w);

                        // 1. AUTO-POPULATED SMART BOARDS (instant value, zero manual sorting!)
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("SMART BOARDS")
                                    .size(9.5)
                                    .strong()
                                    .color(p.text_muted),
                            );
                            ui.label(
                                RichText::new("•  auto-organized from your clipboard")
                                    .size(10.0)
                                    .color(p.text_muted),
                            );
                        });
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(5.0, 5.0);
                            for (sb_idx, sb) in SmartBoard::ALL.into_iter().enumerate() {
                                let count = smart_board_counts[sb_idx];
                                let active = active_custom_col.is_none()
                                    && self.selected_smart_board == Some(sb);
                                let accent = match sb {
                                    SmartBoard::Errors | SmartBoard::Sensitive => p.accent_red,
                                    SmartBoard::Receipts | SmartBoard::Colors => p.accent_green,
                                    _ => p.accent_blue,
                                };
                                let btn = egui::Button::new(
                                    RichText::new(format!("{} ({count})", sb.label()))
                                        .size(11.0)
                                        .strong()
                                        .color(if active {
                                            p.on_accent
                                        } else {
                                            p.text_primary
                                        }),
                                )
                                .fill(if active { accent } else { p.bg_card })
                                .stroke(Stroke::new(1.0, if active { accent } else { p.border }))
                                .corner_radius(CornerRadius::same(8));
                                if ui.add(btn).clicked() {
                                    self.selected_smart_board = Some(sb);
                                    self.selected_collection_id = None;
                                    self.renaming_collection_id = None;
                                    self.confirm_delete_collection = None;
                                }
                            }
                        });

                        ui.add_space(9.0);

                        // 2. YOUR PINBOARDS / SNIPPET COLLECTIONS
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("MY BOARDS")
                                    .size(9.5)
                                    .strong()
                                    .color(p.text_muted),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .add(secondary_button(
                                        if self.show_new_col_input {
                                            "Cancel"
                                        } else {
                                            "+ New Board"
                                        },
                                        p,
                                    ))
                                    .clicked()
                                {
                                    self.show_new_col_input = !self.show_new_col_input;
                                }
                            });
                        });
                        ui.add_space(4.0);

                        if self.show_new_col_input {
                            ui.horizontal(|ui| {
                                let w = (ui.available_width() - 80.0).max(120.0);
                                let resp = ui.add(
                                    egui::TextEdit::singleline(&mut self.new_collection_name)
                                        .desired_width(w)
                                        .hint_text("e.g. Work Replies, Bug Report, Prompts…"),
                                );
                                let enter = resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                if (ui.add(secondary_button("Create", p)).clicked() || enter)
                                    && !self.new_collection_name.trim().is_empty()
                                {
                                    match self
                                        .history
                                        .create_collection(&self.new_collection_name)
                                    {
                                        Ok(cid) => {
                                            self.selected_collection_id = Some(cid);
                                            self.selected_smart_board = None;
                                            self.new_collection_name.clear();
                                            self.show_new_col_input = false;
                                            self.reload_items();
                                            self.set_toast("Created board");
                                        }
                                        Err(err) => self.set_toast(err),
                                    }
                                }
                            });
                            ui.add_space(5.0);
                        }

                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(5.0, 5.0);
                            if self.collections.is_empty() {
                                for preset in ["Work Replies", "Dev Snippets", "Prompts"] {
                                    if ui
                                        .add(secondary_button(&format!("+ {preset}"), p))
                                        .clicked()
                                    {
                                        if let Ok(cid) =
                                            self.history.ensure_collection_by_name(preset)
                                        {
                                            self.selected_collection_id = Some(cid);
                                            self.selected_smart_board = None;
                                            self.reload_items();
                                        }
                                    }
                                }
                            } else {
                                for col in self.collections.clone() {
                                    let active = self.selected_collection_id == Some(col.id);
                                    let btn = egui::Button::new(
                                        RichText::new(format!("{} ({})", col.name, col.item_count))
                                            .size(11.0)
                                            .strong()
                                            .color(if active {
                                                p.on_accent
                                            } else {
                                                p.text_primary
                                            }),
                                    )
                                    .fill(if active {
                                        p.accent_amber
                                    } else {
                                        p.bg_card
                                    })
                                    .stroke(Stroke::new(
                                        1.0,
                                        if active { p.accent_amber } else { p.border },
                                    ))
                                    .corner_radius(CornerRadius::same(8));
                                    if ui.add(btn).clicked() {
                                        self.selected_collection_id = Some(col.id);
                                        self.selected_smart_board = None;
                                        self.renaming_collection_id = None;
                                        self.confirm_delete_collection = None;
                                    }
                                }
                            }
                        });

                        ui.add_space(10.0);

                        // 3. ACTIVE BOARD WORKSPACE (the hero!)
                        let inner_w = (card_outer_w - 24.0).max(200.0);

                        Frame::new()
                            .fill(p.bg_card)
                            .stroke(Stroke::new(1.0, p.border))
                            .corner_radius(CornerRadius::same(11))
                            .inner_margin(Margin::same(11))
                            .show(ui, |ui| {
                                ui.set_width(inner_w);
                                ui.set_max_width(inner_w);

                                // Header + one-click productive actions (Copy All, Note, Export)
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = Vec2::new(5.0, 4.0);
                                    ui.label(
                                        RichText::new(format!(
                                            "{board_title} ({})",
                                            board_items.len()
                                        ))
                                        .size(13.5)
                                        .strong()
                                        .color(p.text_primary),
                                    );
                                    if !board_items.is_empty() {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("Copy All")
                                                        .size(10.5)
                                                        .strong()
                                                        .color(p.on_accent),
                                                )
                                                .fill(p.accent_blue)
                                                .corner_radius(CornerRadius::same(6)),
                                            )
                                            .on_hover_text(
                                                "Bundle-copy every item on this board for pasting",
                                            )
                                            .clicked()
                                        {
                                            pending_copy_all = true;
                                        }
                                        if ui
                                            .add(secondary_button("Save as Note", p))
                                            .on_hover_text("Turn this board into an editable Markdown note")
                                            .clicked()
                                        {
                                            pending_save_note = true;
                                        }
                                    }
                                    if active_custom_col.is_some() || !board_items.is_empty() {
                                        ui.checkbox(&mut self.include_secrets_export, "Secrets")
                                            .on_hover_text("Include detected secrets in this export/note (off by default)");
                                    }
                                    if let Some(ref col) = active_custom_col {
                                        if ui.add(secondary_button("Export .md", p)).clicked() {
                                            pending_export_md = Some(col.id);
                                        }
                                        if self.renaming_collection_id == Some(col.id) {
                                            ui.add(
                                                egui::TextEdit::singleline(
                                                    &mut self.rename_collection_buf,
                                                )
                                                .desired_width(110.0),
                                            );
                                            if ui.add(secondary_button("Save", p)).clicked() {
                                                if self
                                                    .history
                                                    .rename_collection(
                                                        col.id,
                                                        &self.rename_collection_buf,
                                                    )
                                                    .is_ok()
                                                {
                                                    self.renaming_collection_id = None;
                                                    self.reload_items();
                                                }
                                            }
                                        } else if ui.add(secondary_button("Rename", p)).clicked() {
                                            self.renaming_collection_id = Some(col.id);
                                            self.rename_collection_buf = col.name.clone();
                                        }
                                        if self.confirm_delete_collection == Some(col.id) {
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new("Confirm")
                                                            .size(10.5)
                                                            .color(p.on_accent),
                                                    )
                                                    .fill(p.accent_red)
                                                    .corner_radius(CornerRadius::same(6)),
                                                )
                                                .clicked()
                                            {
                                                self.history.delete_collection(col.id);
                                                self.selected_collection_id = None;
                                                self.selected_smart_board =
                                                    Some(SmartBoard::CodeJson);
                                                self.confirm_delete_collection = None;
                                                self.reload_items();
                                                self.set_toast("Board deleted (items kept)");
                                            }
                                        } else if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("Delete")
                                                        .size(10.5)
                                                        .color(p.accent_red),
                                                )
                                                .fill(p.accent_red.linear_multiply(0.12))
                                                .corner_radius(CornerRadius::same(6)),
                                            )
                                            .clicked()
                                        {
                                            self.confirm_delete_collection = Some(col.id);
                                        }
                                    }
                                });

                                ui.add_space(6.0);
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.collection_search)
                                        .desired_width(inner_w)
                                        .hint_text("Filter inside this board…"),
                                );

                                // Inside custom boards: add permanent reusable snippets OR grab from recent in 1 click!
                                if let Some(ref col) = active_custom_col {
                                    ui.add_space(6.0);
                                    ui.horizontal(|ui| {
                                        let sw = (inner_w - 98.0).max(100.0);
                                        let resp = ui.add(
                                            egui::TextEdit::singleline(&mut self.new_snippet_buf)
                                                .desired_width(sw)
                                                .hint_text(
                                                    "+ Add reusable snippet (pinned forever)…",
                                                ),
                                        );
                                        let enter = resp.lost_focus()
                                            && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                        if (ui.add(secondary_button("+ Pin Here", p)).clicked()
                                            || enter)
                                            && !self.new_snippet_buf.trim().is_empty()
                                        {
                                            match self.history.add_snippet_to_collection(
                                                col.id,
                                                &self.new_snippet_buf,
                                            ) {
                                                Ok(_) => {
                                                    self.new_snippet_buf.clear();
                                                    self.reload_items();
                                                    self.set_toast("Saved & pinned snippet");
                                                }
                                                Err(err) => self.set_toast(err),
                                            }
                                        }
                                    });

                                    if !quick_add_preview.is_empty() {
                                        ui.add_space(5.0);
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing = Vec2::new(4.0, 3.0);
                                            ui.label(
                                                RichText::new("Quick add:")
                                                    .size(10.0)
                                                    .color(p.text_muted),
                                            );
                                            for (it_id, lbl) in &quick_add_preview {
                                                if ui
                                                    .add(secondary_button(&format!("+ {lbl}"), p))
                                                    .clicked()
                                                {
                                                    self.history
                                                        .add_item_to_collection(col.id, *it_id);
                                                    self.reload_items();
                                                    self.set_toast("Added to board");
                                                }
                                            }
                                        });
                                    }
                                }

                                ui.add_space(8.0);

                                // Board items rendering (special visual swatch grid for Colors!)
                                if board_items.is_empty() {
                                    ui.label(
                                        RichText::new(if active_custom_col.is_some() {
                                            "This board is empty. Type a reusable snippet above, click a Quick Add pill, or use + Board in Recent."
                                        } else {
                                            "Nothing matching this Smart Board yet — items appear here automatically as you copy them."
                                        })
                                        .size(11.5)
                                        .color(p.text_muted),
                                    );
                                } else if active_custom_col.is_none()
                                    && self.selected_smart_board == Some(SmartBoard::Colors)
                                {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = Vec2::new(7.0, 7.0);
                                        for it in &board_items {
                                            let raw = it.text_content.as_deref().unwrap_or("").trim();
                                            let rgb = classifier::classify_text(raw)
                                                .color_rgb
                                                .unwrap_or([128, 128, 128]);
                                            let (tile, resp) = ui.allocate_exact_size(
                                                Vec2::new(92.0, 56.0),
                                                Sense::click(),
                                            );
                                            ui.painter().rect_filled(
                                                tile,
                                                CornerRadius::same(8),
                                                Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
                                            );
                                            ui.painter().rect_stroke(
                                                tile,
                                                CornerRadius::same(8),
                                                Stroke::new(
                                                    if resp.hovered() { 1.6 } else { 1.0 },
                                                    if resp.hovered() {
                                                        p.text_primary
                                                    } else {
                                                        p.border
                                                    },
                                                ),
                                                StrokeKind::Inside,
                                            );
                                            let lum = 0.299 * rgb[0] as f32
                                                + 0.587 * rgb[1] as f32
                                                + 0.114 * rgb[2] as f32;
                                            let label_col = if lum > 145.0 {
                                                Color32::from_rgb(20, 22, 28)
                                            } else {
                                                Color32::WHITE
                                            };
                                            ui.painter().text(
                                                tile.center(),
                                                egui::Align2::CENTER_CENTER,
                                                raw,
                                                FontId::monospace(10.5),
                                                label_col,
                                            );
                                            if resp.hovered() {
                                                ui.ctx()
                                                    .set_cursor_icon(egui::CursorIcon::PointingHand);
                                            }
                                            if resp.clicked() {
                                                pending_copy = Some(it.clone());
                                            }
                                        }
                                    });
                                } else {
                                    for it in &board_items {
                                        let masked =
                                            it.is_sensitive() && self.settings.mask_secrets;
                                        let title = if masked {
                                            format!(
                                                "⚠ {}",
                                                classifier::mask_secret(
                                                    it.text_content.as_deref().unwrap_or("")
                                                )
                                            )
                                        } else {
                                            it.preview_title()
                                        };
                                        Frame::new()
                                            .fill(p.bg_input)
                                            .stroke(Stroke::new(0.8, p.border))
                                            .corner_radius(CornerRadius::same(8))
                                            .inner_margin(Margin::symmetric(9, 6))
                                            .show(ui, |ui| {
                                                ui.horizontal(|ui| {
                                                    let row_label_w =
                                                        (inner_w - 150.0).max(80.0);
                                                    let click_resp = ui.add_sized(
                                                        [row_label_w, 20.0],
                                                        egui::Label::new(
                                                            RichText::new(title)
                                                                .size(11.5)
                                                                .color(if masked {
                                                                    p.accent_red
                                                                } else {
                                                                    p.text_primary
                                                                }),
                                                        )
                                                        .truncate()
                                                        .sense(Sense::click()),
                                                    );
                                                    if click_resp.hovered() {
                                                        ui.ctx().set_cursor_icon(
                                                            egui::CursorIcon::PointingHand,
                                                        );
                                                    }
                                                    if click_resp.clicked() {
                                                        pending_copy = Some(it.clone());
                                                    }

                                                    ui.with_layout(
                                                        Layout::right_to_left(Align::Center),
                                                        |ui| {
                                                            ui.spacing_mut().item_spacing.x = 3.0;
                                                            if let Some(ref col) = active_custom_col
                                                            {
                                                                if ui
                                                                    .add(small_tool_btn("×", p))
                                                                    .on_hover_text(
                                                                        "Remove from board (keeps item)",
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    pending_remove_from_col =
                                                                        Some((col.id, it.id));
                                                                }
                                                            }
                                                            if ui
                                                                .add(secondary_button(
                                                                    if it.pinned {
                                                                        "Unpin"
                                                                    } else {
                                                                        "Pin"
                                                                    },
                                                                    p,
                                                                ))
                                                                .clicked()
                                                            {
                                                                pending_pin =
                                                                    Some((it.id, !it.pinned));
                                                            }
                                                            if ui
                                                                .add(secondary_button("View", p))
                                                                .clicked()
                                                            {
                                                                pending_preview = Some(it.clone());
                                                            }
                                                            if ui
                                                                .add(
                                                                    egui::Button::new(
                                                                        RichText::new("Copy")
                                                                            .size(10.5)
                                                                            .strong()
                                                                            .color(p.on_accent),
                                                                    )
                                                                    .fill(p.accent_blue)
                                                                    .corner_radius(
                                                                        CornerRadius::same(6),
                                                                    ),
                                                                )
                                                                .clicked()
                                                            {
                                                                pending_copy = Some(it.clone());
                                                            }
                                                        },
                                                    );
                                                });
                                                if let Some(app) = it.source_app.as_deref() {
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "{}  •  {app}",
                                                            it.formatted_time()
                                                        ))
                                                        .size(9.5)
                                                        .color(p.text_muted),
                                                    );
                                                }
                                            });
                                        ui.add_space(4.0);
                                    }
                                }
                            });

                        // 4. COLLAPSIBLE SMART SUGGESTIONS & RELATED GROUPS (never clutters your boards!)
                        let sug_total =
                            self.collection_suggestions.len() + self.related_clusters.len();
                        if sug_total > 0 || !self.item_groups.is_empty() {
                            ui.add_space(8.0);
                            let toggle_lbl = if self.show_col_suggestions {
                                format!("▴ Hide Suggestions & Related Groups ({sug_total})")
                            } else {
                                format!("▾ Suggestions & Related Groups ({sug_total})")
                            };
                            if ui.add(secondary_button(&toggle_lbl, p)).clicked() {
                                self.show_col_suggestions = !self.show_col_suggestions;
                            }
                            if self.show_col_suggestions {
                                ui.add_space(6.0);
                                let suggestions = self.collection_suggestions.clone();
                                for sug in suggestions {
                                    let Some(item) = self.history.get_item_by_id(sug.item_id)
                                    else {
                                        continue;
                                    };
                                    let preview = if item.is_sensitive()
                                        && self.settings.mask_secrets
                                    {
                                        "Masked sensitive entry".to_string()
                                    } else {
                                        item.preview_title()
                                    };
                                    Frame::new()
                                        .fill(p.bg_card)
                                        .stroke(Stroke::new(0.8, p.border))
                                        .corner_radius(CornerRadius::same(8))
                                        .inner_margin(Margin::symmetric(9, 6))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "{}  →  {}",
                                                        preview
                                                            .chars()
                                                            .take(28)
                                                            .collect::<String>(),
                                                        sug.collection_name
                                                    ))
                                                    .size(11.0)
                                                    .color(p.text_primary),
                                                );
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        if ui
                                                            .add(secondary_button("Dismiss", p))
                                                            .clicked()
                                                        {
                                                            self.history
                                                                .dismiss_collection_suggestion(
                                                                    sug.item_id,
                                                                    &sug.collection_name,
                                                                );
                                                            self.reload_items();
                                                        }
                                                        if ui
                                                            .add(secondary_button("Accept", p))
                                                            .clicked()
                                                        {
                                                            if let Ok(cid) = self
                                                                .history
                                                                .ensure_collection_by_name(
                                                                    &sug.collection_name,
                                                                )
                                                            {
                                                                self.history
                                                                    .add_item_to_collection(
                                                                        cid,
                                                                        sug.item_id,
                                                                    );
                                                                self.selected_collection_id =
                                                                    Some(cid);
                                                                self.selected_smart_board = None;
                                                                self.reload_items();
                                                                self.set_toast(format!(
                                                                    "Added to {}",
                                                                    sug.collection_name
                                                                ));
                                                            }
                                                        }
                                                    },
                                                );
                                            });
                                        });
                                    ui.add_space(3.0);
                                }
                                let clusters = self.related_clusters.clone();
                                for cl in clusters {
                                    Frame::new()
                                        .fill(p.bg_card)
                                        .stroke(Stroke::new(0.8, p.border))
                                        .corner_radius(CornerRadius::same(8))
                                        .inner_margin(Margin::symmetric(9, 6))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "{} ({}) • {}",
                                                        cl.title,
                                                        cl.item_ids.len(),
                                                        cl.reason
                                                    ))
                                                    .size(10.5)
                                                    .color(p.text_secondary),
                                                );
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        if ui
                                                            .add(secondary_button(
                                                                "Save Group",
                                                                p,
                                                            ))
                                                            .clicked()
                                                        {
                                                            if self
                                                                .history
                                                                .create_group(
                                                                    &cl.title,
                                                                    &cl.item_ids,
                                                                )
                                                                .is_ok()
                                                            {
                                                                self.reload_items();
                                                                self.set_toast(
                                                                    "Saved related group",
                                                                );
                                                            }
                                                        }
                                                    },
                                                );
                                            });
                                        });
                                    ui.add_space(3.0);
                                }
                            }
                        }
                    });
            });

        // Execute deferred board actions cleanly.
        if let Some(it) = pending_copy {
            if self.history.restore_item(&it, &mut self.clipboard).is_ok() {
                self.set_toast("✓ Copied to clipboard");
            }
        } else if let Some(it) = pending_preview {
            self.tab = UiTab::History;
            self.open_preview(ctx, it);
        } else if let Some((id, pin)) = pending_pin {
            self.history.set_pinned(id, pin);
            self.reload_items();
            self.set_toast(if pin { "Pinned item" } else { "Unpinned item" });
        } else if let Some((cid, iid)) = pending_remove_from_col {
            self.history.remove_item_from_collection(cid, iid);
            self.reload_items();
            self.set_toast("Removed from board");
        } else if pending_copy_all {
            let ids: Vec<i64> = board_items.iter().map(|i| i.id).collect();
            match self.history.bundle_copy(&ids, &mut self.clipboard) {
                Ok(BundleCopyOutcome::Files(n)) => {
                    self.set_toast(format!("Bundled {n} files — press Cmd+V!"));
                }
                Ok(BundleCopyOutcome::TextJoined(n)) => {
                    self.set_toast(format!("Copied all {n} text items!"));
                }
                Err(err) => self.set_toast(err),
            }
        } else if pending_save_note {
            let include = std::mem::take(&mut self.include_secrets_export);
            let md = screenshot_intel::build_note_markdown(&board_title, &board_items, "", include);
            self.editing_note_id = None;
            self.note_title_buf = board_title;
            self.note_body_buf = md;
            self.tab = UiTab::Notes;
            self.set_toast(if include {
                "Saved board as Markdown draft (with secrets)"
            } else {
                "Saved board as Markdown draft (secrets redacted)"
            });
        } else if let Some(cid) = pending_export_md {
            let include = std::mem::take(&mut self.include_secrets_export);
            if let Some(col) = self.collections.iter().find(|c| c.id == cid) {
                match self
                    .history
                    .export_collection_to_file(cid, &col.name, include)
                {
                    Ok(path) => {
                        if let Some(parent) = path.parent() {
                            macos::reveal_folder(parent);
                        }
                        self.set_toast("Exported board (.md)");
                    }
                    Err(err) => self.set_toast(err),
                }
            }
        }
    }

    fn render_timeline_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, p: &Palette) {
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.tab = UiTab::History;
            self.focus_search_next_frame = true;
            return;
        }
        use chrono::{DateTime, Local, TimeZone};
        let card_outer_w = (ui.available_width() - 36.0).max(240.0);

        Frame::new()
            .fill(p.bg_app)
            .inner_margin(Margin {
                left: 14,
                right: 14,
                top: 8,
                bottom: 4,
            })
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let s_w = (ui.available_width() - 180.0).max(110.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.timeline_search)
                            .desired_width(s_w)
                            .hint_text("Search timeline…"),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut self.timeline_date_input)
                            .desired_width(95.0)
                            .hint_text("YYYY-MM-DD"),
                    );
                    if ui.add(secondary_button("Jump", p)).clicked() {
                        match chrono::NaiveDate::parse_from_str(
                            self.timeline_date_input.trim(),
                            "%Y-%m-%d",
                        ) {
                            Ok(day) => self.timeline_exact_day = Some(day),
                            Err(_) => self.set_toast("Use date format YYYY-MM-DD"),
                        }
                    }
                    if self.timeline_exact_day.is_some()
                        && ui.add(secondary_button("All Days", p)).clicked()
                    {
                        self.timeline_exact_day = None;
                        self.timeline_date_input.clear();
                    }
                });
                ui.add_space(5.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                    for (f, lbl) in [
                        (HistoryFilter::All, "All"),
                        (HistoryFilter::Text, "Text"),
                        (HistoryFilter::Images, "Images"),
                        (HistoryFilter::Files, "Files"),
                        (HistoryFilter::Links, "Links"),
                        (HistoryFilter::Pinned, "Pinned"),
                    ] {
                        let active = self.timeline_type_filter == f;
                        if ui
                            .add(
                                egui::Button::new(RichText::new(lbl).size(10.5).color(
                                    if active { p.on_accent } else { p.text_secondary },
                                ))
                                .fill(if active {
                                    p.accent_blue
                                } else {
                                    p.bg_card
                                })
                                .corner_radius(CornerRadius::same(7)),
                            )
                            .clicked()
                        {
                            self.timeline_type_filter = f;
                        }
                    }
                    if !self.source_apps.is_empty() {
                        ui.label(RichText::new("|").color(p.border));
                        let any = self.timeline_app_filter.is_none();
                        if ui
                            .add(
                                egui::Button::new(RichText::new("Any App").size(10.5).color(
                                    if any { p.on_accent } else { p.text_secondary },
                                ))
                                .fill(if any { p.accent_blue } else { p.bg_card })
                                .corner_radius(CornerRadius::same(7)),
                            )
                            .clicked()
                        {
                            self.timeline_app_filter = None;
                        }
                        for app in self.source_apps.clone().into_iter().take(6) {
                            let active = self.timeline_app_filter.as_deref() == Some(app.as_str());
                            if ui
                                .add(
                                    egui::Button::new(RichText::new(&app).size(10.5).color(
                                        if active { p.on_accent } else { p.text_secondary },
                                    ))
                                    .fill(if active { p.accent_blue } else { p.bg_card })
                                    .corner_radius(CornerRadius::same(7)),
                                )
                                .clicked()
                            {
                                self.timeline_app_filter = Some(app);
                            }
                        }
                    }
                });
            });

        let timeline_key = (
            self.timeline_search.clone(),
            self.timeline_type_filter,
            self.timeline_app_filter.clone(),
            self.timeline_exact_day,
            self.reload_generation,
        );
        if self.timeline_cache_key.as_ref() != Some(&timeline_key) {
            let filters = SearchFilters {
                filter: self.timeline_type_filter,
                date: DateFilter::All,
                app: self.timeline_app_filter.clone(),
                collection_id: None,
                exact_day: self.timeline_exact_day,
            };
            let mut fresh_hits = self.history.search(&self.timeline_search, &filters);
            // Timeline is strictly chronological (newest first) regardless of pin status.
            fresh_hits.sort_by(|a, b| b.item.created_at.cmp(&a.item.created_at));
            self.timeline_cache_hits = fresh_hits;
            self.timeline_cache_key = Some(timeline_key);
        }
        let hits = self.timeline_cache_hits.clone();

        let today = Local::now().date_naive();
        let yesterday = today.pred_opt().unwrap_or(today);

        egui::ScrollArea::vertical()
            .id_salt("timeline_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Frame::new()
                    .inner_margin(Margin {
                        left: 14,
                        right: 14,
                        top: 4,
                        bottom: 12,
                    })
                    .show(ui, |ui| {
                        ui.set_max_width(card_outer_w);
                        if hits.is_empty() {
                            ui.add_space(48.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new("No activity matches these timeline filters.")
                                        .size(13.0)
                                        .color(p.text_muted),
                                );
                            });
                            return;
                        }

                        let mut last_bucket: Option<String> = None;
                        for hit in hits {
                            let item = hit.item;
                            let local_date = DateTime::from_timestamp(item.created_at, 0)
                                .map(|dt| Local.from_utc_datetime(&dt.naive_utc()).date_naive())
                                .unwrap_or(today);
                            let bucket = if local_date == today {
                                "Today".to_string()
                            } else if local_date == yesterday {
                                "Yesterday".to_string()
                            } else {
                                local_date.format("%a, %b %d, %Y").to_string()
                            };
                            if last_bucket.as_deref() != Some(bucket.as_str()) {
                                ui.add_space(if last_bucket.is_some() { 10.0 } else { 2.0 });
                                ui.label(
                                    RichText::new(&bucket)
                                        .size(12.0)
                                        .strong()
                                        .color(p.accent_blue_text),
                                );
                                ui.add_space(4.0);
                                last_bucket = Some(bucket);
                            }

                            let time_str = DateTime::from_timestamp(item.created_at, 0)
                                .map(|dt| {
                                    Local
                                        .from_utc_datetime(&dt.naive_utc())
                                        .format("%I:%M %p")
                                        .to_string()
                                })
                                .unwrap_or_default();
                            let ocr_badge = if item.kind == ClipKind::Image {
                                match item.ocr_text.as_deref() {
                                    Some(t) if !t.trim().is_empty() => Some(("OCR ✓", p.accent_green)),
                                    Some(_) => Some(("OCR empty", p.text_muted)),
                                    None => Some(("OCR pending", p.accent_amber)),
                                }
                            } else {
                                None
                            };
                            let preview = if item.is_sensitive() && self.settings.mask_secrets {
                                format!(
                                    "⚠ {}",
                                    classifier::mask_secret(
                                        item.text_content.as_deref().unwrap_or("")
                                    )
                                )
                            } else {
                                item.preview_title()
                            };

                            Frame::new()
                                .fill(p.bg_card)
                                .stroke(Stroke::new(0.85, p.border))
                                .corner_radius(CornerRadius::same(9))
                                .inner_margin(Margin::symmetric(10, 7))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(time_str)
                                                .font(FontId::monospace(10.5))
                                                .color(p.text_muted),
                                        );
                                        let kind_lbl = match item.kind {
                                            ClipKind::Text if item.is_link_entry() => "LINK",
                                            ClipKind::Text => "TEXT",
                                            ClipKind::Image if item.is_file_entry() => "FILE",
                                            ClipKind::Image => "IMG",
                                        };
                                        ui.label(
                                            RichText::new(kind_lbl)
                                                .size(9.5)
                                                .strong()
                                                .color(p.accent_blue_text),
                                        );
                                        if let Some(app) = item.source_app.as_deref() {
                                            ui.label(
                                                RichText::new(app)
                                                    .size(10.5)
                                                    .color(p.text_secondary),
                                            );
                                        }
                                        if let Some((badge, col)) = ocr_badge {
                                            ui.label(
                                                RichText::new(badge).size(9.5).color(col),
                                            );
                                        }
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if ui
                                                    .add(secondary_button("Restore", p))
                                                    .clicked()
                                                {
                                                    if self
                                                        .history
                                                        .restore_item(&item, &mut self.clipboard)
                                                        .is_ok()
                                                    {
                                                        self.set_toast("✓ Restored to clipboard");
                                                    }
                                                }
                                                if ui
                                                    .add(secondary_button("Preview", p))
                                                    .clicked()
                                                {
                                                    self.tab = UiTab::History;
                                                    self.open_preview(ctx, item.clone());
                                                }
                                            },
                                        );
                                    });
                                    if let Some(title) = item.source_title.as_deref() {
                                        ui.label(
                                            RichText::new(title)
                                                .size(10.5)
                                                .italics()
                                                .color(p.text_muted),
                                        );
                                    }
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(preview)
                                                .size(11.5)
                                                .color(p.text_primary),
                                        )
                                        .wrap(),
                                    );
                                });
                            ui.add_space(5.0);
                        }
                    });
            });
    }

    fn render_workflow_preview(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, p: &Palette) {
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.workflow_preview = None;
            return;
        }
        let Some((title, mut text)) = self.workflow_preview.clone() else {
            return;
        };
        let mut close = false;
        let mut copy = false;
        Frame::new()
            .fill(p.bg_app)
            .inner_margin(Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(title)
                            .size(14.0)
                            .strong()
                            .color(p.text_primary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(secondary_button("Back", p)).clicked() {
                            close = true;
                        }
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Copy Result")
                                        .size(11.5)
                                        .strong()
                                        .color(p.on_accent),
                                )
                                .fill(p.accent_blue)
                                .corner_radius(CornerRadius::same(7)),
                            )
                            .clicked()
                        {
                            copy = true;
                        }
                    });
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Preview before replacing your clipboard. Nothing is copied until you click Copy Result.")
                        .size(11.0)
                        .color(p.text_muted),
                );
                ui.add_space(8.0);
                egui::ScrollArea::vertical()
                    .id_salt("wf_preview_scroll")
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut text)
                                .desired_width(ui.available_width().max(160.0))
                                .desired_rows(12)
                                .font(FontId::monospace(12.0)),
                        );
                    });
            });
        if copy {
            if self.clipboard.write_text(&text).is_ok() {
                self.history.sync_change_count();
                self.set_toast("✓ Copied workflow result");
                self.workflow_preview = None;
            }
        } else if close {
            self.workflow_preview = None;
        } else if let Some((_, buf)) = self.workflow_preview.as_mut() {
            *buf = text;
        }
    }

    fn render_compare_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, p: &Palette) {
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.compare_pair = None;
            return;
        }
        let Some((left, right)) = self.compare_pair.clone() else {
            return;
        };
        self.ensure_thumbnails_loaded(ctx);

        let mut close = false;
        let mut delete_id: Option<i64> = None;

        Frame::new()
            .fill(p.bg_app)
            .inner_margin(Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Duplicate Screenshot Comparison")
                            .size(14.0)
                            .strong()
                            .color(p.text_primary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(secondary_button("Back", p)).clicked() {
                            close = true;
                        }
                    });
                });
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "These screenshots share the exact same SHA-256 content hash. Keeping one saves history slots without losing any image data.",
                    )
                    .size(11.5)
                    .color(p.text_muted),
                );
                ui.add_space(10.0);

                ui.columns(2, |cols| {
                    for (col_idx, item) in [(&left, "Copy A"), (&right, "Copy B")]
                        .into_iter()
                        .enumerate()
                    {
                        let (it, label) = item;
                        let ui_col = &mut cols[col_idx];
                        Frame::new()
                            .fill(p.bg_card)
                            .stroke(Stroke::new(1.0, p.border))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::same(10))
                            .show(ui_col, |ui| {
                                ui.label(
                                    RichText::new(label)
                                        .size(12.0)
                                        .strong()
                                        .color(p.accent_blue_text),
                                );
                                ui.label(
                                    RichText::new(it.formatted_time())
                                        .size(10.5)
                                        .color(p.text_muted),
                                );
                                ui.label(
                                    RichText::new(it.preview_title())
                                        .size(11.0)
                                        .color(p.text_primary),
                                );
                                ui.label(
                                    RichText::new(it.meta_badge())
                                        .size(10.5)
                                        .color(p.text_muted),
                                );
                                if let Some(app) = it.source_app.as_deref() {
                                    ui.label(
                                        RichText::new(format!("From {app}"))
                                            .size(10.5)
                                            .color(p.text_secondary),
                                    );
                                }
                                ui.add_space(6.0);
                                if let Some(tex) = self.thumb_cache.get(&it.content_hash) {
                                    let sz = tex.resolution_vec2();
                                    let max_w = ui.available_width().max(100.0);
                                    let scale = (max_w / sz.x.max(1.0)).min(160.0 / sz.y.max(1.0)).min(1.0);
                                    ui.image((tex.id(), sz * scale));
                                }
                                ui.add_space(8.0);
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("Remove This Copy")
                                                .size(11.0)
                                                .color(p.accent_red),
                                        )
                                        .fill(p.accent_red.linear_multiply(0.14))
                                        .corner_radius(CornerRadius::same(7)),
                                    )
                                    .clicked()
                                {
                                    delete_id = Some(it.id);
                                }
                            });
                    }
                });
            });

        if let Some(id) = delete_id {
            let _ = self.history.delete_item(id);
            self.compare_pair = None;
            self.reload_items();
            self.set_toast("Removed duplicate copy (original image kept)");
        } else if close {
            self.compare_pair = None;
        }
    }

    fn render_notes_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, p: &Palette) {
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.tab = UiTab::History;
            self.focus_search_next_frame = true;
            return;
        }

        let card_outer_w = (ui.available_width() - 36.0).max(240.0);
        egui::ScrollArea::vertical()
            .id_salt("notes_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Frame::new()
                    .inner_margin(Margin {
                        left: 14,
                        right: 14,
                        top: 10,
                        bottom: 14,
                    })
                    .show(ui, |ui| {
                        ui.set_max_width(card_outer_w);

                        // Editor card (create new note or edit saved note)
                        settings_card(
                            ui,
                            if self.editing_note_id.is_some() {
                                "Edit Note (Markdown)"
                            } else {
                                "New Note (Markdown)"
                            },
                            "Notes are stored 100% locally in SQLite and preserve links, source apps, and screenshot references.",
                            p,
                            |ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.note_title_buf)
                                        .desired_width(ui.available_width().max(140.0))
                                        .hint_text("Note title…"),
                                );
                                ui.add_space(6.0);
                                ui.add(
                                    egui::TextEdit::multiline(&mut self.note_body_buf)
                                        .desired_width(ui.available_width().max(140.0))
                                        .desired_rows(9)
                                        .font(FontId::monospace(11.5))
                                        .hint_text(
                                            "# Write Markdown here, or select clips in Recent and click Create Note…",
                                        ),
                                );
                                ui.add_space(8.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 5.0);
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("Save Note")
                                                    .size(11.5)
                                                    .strong()
                                                    .color(p.on_accent),
                                            )
                                            .fill(p.accent_blue)
                                            .corner_radius(CornerRadius::same(7)),
                                        )
                                        .clicked()
                                    {
                                        let res = match self.editing_note_id {
                                            Some(id) => self.history.update_note(
                                                id,
                                                &self.note_title_buf,
                                                &self.note_body_buf,
                                            ),
                                            None => self
                                                .history
                                                .create_note(
                                                    &self.note_title_buf,
                                                    &self.note_body_buf,
                                                )
                                                .map(|id| {
                                                    self.editing_note_id = Some(id);
                                                }),
                                        };
                                        match res {
                                            Ok(()) => {
                                                self.reload_items();
                                                self.set_toast("✓ Note saved locally");
                                            }
                                            Err(err) => self.set_toast(err),
                                        }
                                    }

                                    if !self.selected_order.is_empty() {
                                        ui.checkbox(&mut self.include_secrets_export, "Secrets")
                                            .on_hover_text("Include detected secrets when appending (off by default)");
                                    }
                                    if !self.selected_order.is_empty()
                                        && ui
                                            .add(secondary_button(
                                                &format!(
                                                    "+ Append {} Selected",
                                                    self.selected_order.len()
                                                ),
                                                p,
                                            ))
                                            .clicked()
                                    {
                                        let mut sel = Vec::new();
                                        for &id in &self.selected_order {
                                            if let Some(it) = self.history.get_item_by_id(id) {
                                                sel.push(it);
                                            }
                                        }
                                        let include = std::mem::take(&mut self.include_secrets_export);
                                        let snippet = screenshot_intel::build_note_markdown(
                                            "", &sel, "", include,
                                        );
                                        if !self.note_body_buf.is_empty() {
                                            self.note_body_buf.push('\n');
                                        }
                                        self.note_body_buf.push_str(&snippet);
                                        self.set_toast("Appended selected items to note");
                                    }

                                    if ui.add(secondary_button("Export .md", p)).clicked() {
                                        match self.history.export_note_to_file(
                                            &self.note_title_buf,
                                            &self.note_body_buf,
                                            false,
                                        ) {
                                            Ok(path) => {
                                                if let Some(parent) = path.parent() {
                                                    macos::reveal_folder(parent);
                                                }
                                                self.set_toast("Exported note as .md");
                                            }
                                            Err(err) => self.set_toast(err),
                                        }
                                    }

                                    if ui.add(secondary_button("Export .txt", p)).clicked() {
                                        match self.history.export_note_to_file(
                                            &self.note_title_buf,
                                            &self.note_body_buf,
                                            true,
                                        ) {
                                            Ok(path) => {
                                                if let Some(parent) = path.parent() {
                                                    macos::reveal_folder(parent);
                                                }
                                                self.set_toast("Exported note as .txt");
                                            }
                                            Err(err) => self.set_toast(err),
                                        }
                                    }

                                    if ui.add(secondary_button("Copy", p)).clicked() {
                                        if self.clipboard.write_text(&self.note_body_buf).is_ok() {
                                            self.history.sync_change_count();
                                            self.set_toast("✓ Copied note Markdown");
                                        }
                                    }

                                    if ui.add(secondary_button("New Blank", p)).clicked() {
                                        self.editing_note_id = None;
                                        self.note_title_buf.clear();
                                        self.note_body_buf.clear();
                                    }
                                });
                            },
                        );

                        ui.add_space(10.0);

                        // Saved notes list
                        let saved_notes = self.notes.clone();
                        settings_card(
                            ui,
                            "Saved Notes",
                            &format!("{} local note(s)", saved_notes.len()),
                            p,
                            |ui| {
                                if saved_notes.is_empty() {
                                    ui.label(
                                        RichText::new(
                                            "No saved notes yet. Select items in Recent → Create Note, or write one above.",
                                        )
                                        .size(11.5)
                                        .color(p.text_muted),
                                    );
                                } else {
                                    for note in saved_notes {
                                        let active = self.editing_note_id == Some(note.id);
                                        Frame::new()
                                            .fill(if active {
                                                p.bg_card_selected
                                            } else {
                                                p.bg_input
                                            })
                                            .stroke(Stroke::new(
                                                1.0,
                                                if active { p.accent_blue } else { p.border },
                                            ))
                                            .corner_radius(CornerRadius::same(8))
                                            .inner_margin(Margin::symmetric(9, 7))
                                            .show(ui, |ui| {
                                                ui.horizontal(|ui| {
                                                    ui.label(
                                                        RichText::new(&note.title)
                                                            .size(12.0)
                                                            .strong()
                                                            .color(p.text_primary),
                                                    );
                                                    ui.with_layout(
                                                        Layout::right_to_left(Align::Center),
                                                        |ui| {
                                                            if self.note_confirm_delete
                                                                == Some(note.id)
                                                            {
                                                                if ui
                                                                    .add(
                                                                        egui::Button::new(
                                                                            RichText::new("Confirm")
                                                                                .size(10.5)
                                                                                .color(p.on_accent),
                                                                        )
                                                                        .fill(p.accent_red)
                                                                        .corner_radius(
                                                                            CornerRadius::same(6),
                                                                        ),
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    self.history
                                                                        .delete_note(note.id);
                                                                    if self.editing_note_id
                                                                        == Some(note.id)
                                                                    {
                                                                        self.editing_note_id = None;
                                                                    }
                                                                    self.note_confirm_delete = None;
                                                                    self.reload_items();
                                                                    self.set_toast("Note deleted");
                                                                }
                                                                if ui
                                                                    .add(secondary_button(
                                                                        "Cancel", p,
                                                                    ))
                                                                    .clicked()
                                                                {
                                                                    self.note_confirm_delete = None;
                                                                }
                                                            } else if ui
                                                                .add(secondary_button("Delete", p))
                                                                .clicked()
                                                            {
                                                                self.note_confirm_delete =
                                                                    Some(note.id);
                                                            }
                                                            if ui
                                                                .add(secondary_button("Open", p))
                                                                .clicked()
                                                            {
                                                                self.editing_note_id =
                                                                    Some(note.id);
                                                                self.note_title_buf =
                                                                    note.title.clone();
                                                                self.note_body_buf =
                                                                    note.body_markdown.clone();
                                                            }
                                                        },
                                                    );
                                                });
                                            });
                                        ui.add_space(4.0);
                                    }
                                }
                            },
                        );
                    });
            });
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

                        ui.add_space(12.0);

                        // Application Exclusion Rules
                        settings_card(
                            ui,
                            "Excluded Applications",
                            "Copies from these apps are ignored *before* saving anything to disk or SQLite.",
                            p,
                            |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = Vec2::new(5.0, 5.0);
                                    for (pattern, label) in [
                                        ("1password", "1Password"),
                                        ("bitwarden", "Bitwarden"),
                                        ("keychain access", "Keychain Access"),
                                        ("keepassxc", "KeePassXC"),
                                        ("passwords", "Passwords"),
                                    ] {
                                        if ui
                                            .add(secondary_button(&format!("+ {label}"), p))
                                            .clicked()
                                        {
                                            let _ = self.history.add_excluded_app(pattern, label);
                                            self.reload_items();
                                            self.set_toast(format!("Excluded {label}"));
                                        }
                                    }
                                });
                                ui.add_space(7.0);
                                ui.horizontal(|ui| {
                                    let field_w = (ui.available_width() - 160.0).max(80.0);
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.new_excluded_pattern)
                                            .desired_width(field_w)
                                            .hint_text("App name or bundle ID (e.g. com.apple.Notes)"),
                                    );
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.new_excluded_name)
                                            .desired_width(88.0)
                                            .hint_text("Label"),
                                    );
                                    if ui.add(secondary_button("Add", p)).clicked()
                                        && !self.new_excluded_pattern.trim().is_empty()
                                    {
                                        let label = if self.new_excluded_name.trim().is_empty() {
                                            self.new_excluded_pattern.trim().to_string()
                                        } else {
                                            self.new_excluded_name.trim().to_string()
                                        };
                                        let _ = self
                                            .history
                                            .add_excluded_app(&self.new_excluded_pattern, &label);
                                        self.new_excluded_pattern.clear();
                                        self.new_excluded_name.clear();
                                        self.reload_items();
                                        self.set_toast("Added exclusion rule");
                                    }
                                });
                                ui.add_space(6.0);
                                if self.excluded_apps.is_empty() {
                                    ui.label(
                                        RichText::new("No excluded applications configured.")
                                            .size(11.5)
                                            .color(p.text_muted),
                                    );
                                } else {
                                    for ex in self.excluded_apps.clone() {
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(format!(
                                                    "{}  ({})",
                                                    ex.display_name, ex.pattern
                                                ))
                                                .size(11.5)
                                                .color(p.text_primary),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    if ui
                                                        .add(secondary_button("Remove", p))
                                                        .clicked()
                                                    {
                                                        self.history.remove_excluded_app(ex.id);
                                                        self.reload_items();
                                                    }
                                                },
                                            );
                                        });
                                    }
                                }
                            },
                        );

                        ui.add_space(12.0);

                        // Automatic Retention Policies
                        settings_card(
                            ui,
                            "Automatic Retention",
                            "Automatically delete old unpinned entries by category. Pinned items are ALWAYS protected.",
                            p,
                            |ui| {
                                let mut changed = false;
                                for (label, current) in [
                                    ("All unpinned", &mut self.settings.retention.unpinned),
                                    ("Text items", &mut self.settings.retention.text),
                                    ("Images", &mut self.settings.retention.images),
                                    ("Sensitive keys", &mut self.settings.retention.sensitive),
                                ] {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                                        ui.label(
                                            RichText::new(format!("{label}:"))
                                                .size(11.5)
                                                .strong()
                                                .color(p.text_secondary),
                                        );
                                        for period in RetentionPeriod::ALL {
                                            let active = *current == period;
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new(period.label())
                                                            .size(10.5)
                                                            .color(if active {
                                                                p.on_accent
                                                            } else {
                                                                p.text_secondary
                                                            }),
                                                    )
                                                    .fill(if active {
                                                        p.accent_blue
                                                    } else {
                                                        p.bg_button_subtle
                                                    })
                                                    .corner_radius(CornerRadius::same(6)),
                                                )
                                                .clicked()
                                            {
                                                *current = period;
                                                changed = true;
                                            }
                                        }
                                    });
                                    ui.add_space(3.0);
                                }
                                if changed {
                                    self.history.save_settings(&self.settings);
                                    self.reload_items();
                                    self.set_toast("Retention rules saved");
                                }
                                ui.add_space(4.0);
                                if ui.add(secondary_button("Run Cleanup Now", p)).clicked() {
                                    let removed =
                                        self.history.enforce_retention(self.settings.retention);
                                    self.reload_items();
                                    self.set_toast(format!(
                                        "Retention cleanup removed {removed} orphaned image(s)"
                                    ));
                                }
                            },
                        );

                        ui.add_space(12.0);

                        // Custom Workflows (Release 1.3)
                        settings_card(
                            ui,
                            "Custom Workflows",
                            "Build reusable pipelines from offline utilities (and optional AI steps). Results are always previewed before copying — copied code is never executed.",
                            p,
                            |ui| {
                                ui.horizontal(|ui| {
                                    let w = (ui.available_width() - 86.0).max(110.0);
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.new_workflow_name)
                                            .desired_width(w)
                                            .hint_text("New workflow name…"),
                                    );
                                    if ui.add(secondary_button("+ Save", p)).clicked()
                                        && !self.new_workflow_name.trim().is_empty()
                                        && !self.new_workflow_steps.is_empty()
                                    {
                                        match self.history.create_workflow(
                                            &self.new_workflow_name,
                                            &self.new_workflow_steps,
                                        ) {
                                            Ok(_) => {
                                                self.new_workflow_name.clear();
                                                self.reload_items();
                                                self.set_toast("Workflow created");
                                            }
                                            Err(err) => self.set_toast(err),
                                        }
                                    }
                                });
                                ui.add_space(4.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                                    ui.label(
                                        RichText::new("Add step:").size(10.5).color(p.text_muted),
                                    );
                                    for step in WorkflowStep::ALL {
                                        if ui
                                            .add(secondary_button(
                                                &format!("+ {}", step.label()),
                                                p,
                                            ))
                                            .clicked()
                                        {
                                            self.new_workflow_steps.push(step);
                                        }
                                    }
                                });
                                if !self.new_workflow_steps.is_empty() {
                                    ui.add_space(4.0);
                                    let mut move_up = None;
                                    let mut move_dn = None;
                                    let mut rem = None;
                                    for (i, st) in self.new_workflow_steps.iter().enumerate() {
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(format!(
                                                    "{}. {}",
                                                    i + 1,
                                                    st.label()
                                                ))
                                                .size(11.0)
                                                .color(p.text_secondary),
                                            );
                                            if i > 0
                                                && ui
                                                    .add(small_tool_btn("↑", p))
                                                    .clicked()
                                            {
                                                move_up = Some(i);
                                            }
                                            if i + 1 < self.new_workflow_steps.len()
                                                && ui
                                                    .add(small_tool_btn("↓", p))
                                                    .clicked()
                                            {
                                                move_dn = Some(i);
                                            }
                                            if ui
                                                .add(small_tool_btn("×", p))
                                                .clicked()
                                            {
                                                rem = Some(i);
                                            }
                                        });
                                    }
                                    if let Some(i) = move_up {
                                        self.new_workflow_steps.swap(i, i - 1);
                                    }
                                    if let Some(i) = move_dn {
                                        self.new_workflow_steps.swap(i, i + 1);
                                    }
                                    if let Some(i) = rem {
                                        self.new_workflow_steps.remove(i);
                                    }
                                }
                                ui.add_space(8.0);
                                for wf in self.workflows.clone() {
                                    Frame::new()
                                        .fill(p.bg_input)
                                        .stroke(Stroke::new(0.8, p.border))
                                        .corner_radius(CornerRadius::same(7))
                                        .inner_margin(Margin::symmetric(8, 5))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                let mut en = wf.enabled;
                                                if ui
                                                    .checkbox(&mut en, "")
                                                    .changed()
                                                {
                                                    let _ = self.history.update_workflow(
                                                        wf.id, &wf.name, en, &wf.steps,
                                                    );
                                                    self.reload_items();
                                                }
                                                let steps_str = wf
                                                    .steps
                                                    .iter()
                                                    .map(|s| s.label())
                                                    .collect::<Vec<_>>()
                                                    .join(" → ");
                                                ui.label(
                                                    RichText::new(format!(
                                                        "{}  ({})",
                                                        wf.name, steps_str
                                                    ))
                                                    .size(11.0)
                                                    .color(if wf.enabled {
                                                        p.text_primary
                                                    } else {
                                                        p.text_muted
                                                    }),
                                                );
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        if ui
                                                            .add(secondary_button("Delete", p))
                                                            .clicked()
                                                        {
                                                            self.history.delete_workflow(wf.id);
                                                            self.reload_items();
                                                        }
                                                    },
                                                );
                                            });
                                        });
                                    ui.add_space(3.0);
                                }
                            },
                        );

                        ui.add_space(12.0);

                        // Encrypted Local Backup & Restore (Release 1.3)
                        settings_card(
                            ui,
                            "Encrypted Backup & Restore",
                            "Export your SQLite DB, collections, notes, workflows, and images into an authenticated AES-256-CBC + HMAC-SHA256 local backup (.cmbackup).",
                            p,
                            |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("Password:")
                                            .size(11.5)
                                            .color(p.text_secondary),
                                    );
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.backup_password)
                                            .password(true)
                                            .desired_width(170.0)
                                            .hint_text("Min 4 chars"),
                                    );
                                    if ui
                                        .add_enabled(
                                            !self.backup_busy,
                                            secondary_button(
                                                if self.backup_busy {
                                                    "Working…"
                                                } else {
                                                    "Create Backup"
                                                },
                                                p,
                                            ),
                                        )
                                        .clicked()
                                    {
                                        let dest = self
                                            .history
                                            .data_dir()
                                            .join("backups")
                                            .join(format!(
                                                "clipmind-{}.cmbackup",
                                                chrono::Local::now().format("%Y%m%d-%H%M%S")
                                            ));
                                        self.history.flush();
                                        let data_dir = self.history.data_dir().to_path_buf();
                                        let password = self.backup_password.clone();
                                        let queue = Arc::clone(&self.backup_results);
                                        let ctx_bk = ctx.clone();
                                        self.backup_busy = true;
                                        self.backup_status =
                                            Some((true, "Creating encrypted backup…".to_string()));
                                        std::thread::spawn(move || {
                                            let res = backup::create_encrypted_backup(
                                                &data_dir, &dest, &password,
                                            );
                                            if let Ok(mut q) = queue.lock() {
                                                q.push(BackupTaskResult::Created(res));
                                            }
                                            ctx_bk.request_repaint();
                                        });
                                    }
                                });

                                ui.add_space(7.0);
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.restore_path_input)
                                        .desired_width(ui.available_width().max(160.0))
                                        .hint_text("Path to .cmbackup file to verify/restore…"),
                                );
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.restore_password)
                                            .password(true)
                                            .desired_width(170.0)
                                            .hint_text("Backup password"),
                                    );
                                    if ui
                                        .add_enabled(
                                            !self.backup_busy,
                                            secondary_button("Verify Backup", p),
                                        )
                                        .clicked()
                                    {
                                        let path = std::path::PathBuf::from(
                                            self.restore_path_input.trim(),
                                        );
                                        let password = self.restore_password.clone();
                                        let queue = Arc::clone(&self.backup_results);
                                        let ctx_bk = ctx.clone();
                                        self.backup_busy = true;
                                        self.backup_status =
                                            Some((true, "Verifying encrypted backup…".to_string()));
                                        std::thread::spawn(move || {
                                            let res =
                                                backup::verify_and_stage_restore(&path, &password);
                                            if let Ok(mut q) = queue.lock() {
                                                q.push(BackupTaskResult::Verified(res));
                                            }
                                            ctx_bk.request_repaint();
                                        });
                                    }
                                });

                                if let Some(verified) = self.pending_restore.clone() {
                                    ui.add_space(6.0);
                                    ui.horizontal(|ui| {
                                        if ui
                                            .add_enabled(
                                                !self.backup_busy,
                                                egui::Button::new(
                                                    RichText::new(format!(
                                                        "Confirm Restore ({} items)",
                                                        verified.item_count
                                                    ))
                                                    .size(11.0)
                                                    .strong()
                                                    .color(p.on_accent),
                                                )
                                                .fill(p.accent_red)
                                                .corner_radius(CornerRadius::same(7)),
                                            )
                                            .clicked()
                                        {
                                            let staging_dir = verified.staging_dir.clone();
                                            let data_dir = self.history.data_dir().to_path_buf();
                                            let queue = Arc::clone(&self.backup_results);
                                            let ctx_bk = ctx.clone();
                                            self.backup_busy = true;
                                            self.backup_status = Some((
                                                true,
                                                "Staging verified restore…".to_string(),
                                            ));
                                            std::thread::spawn(move || {
                                                let res = backup::stage_pending_restore(
                                                    &staging_dir,
                                                    &data_dir,
                                                );
                                                if let Ok(mut q) = queue.lock() {
                                                    q.push(BackupTaskResult::Staged(res));
                                                }
                                                ctx_bk.request_repaint();
                                            });
                                        }
                                        if ui.add(secondary_button("Cancel", p)).clicked() {
                                            if let Some(parent) = verified.staging_dir.parent() {
                                                let _ = std::fs::remove_dir_all(parent);
                                            }
                                            self.pending_restore = None;
                                        }
                                    });
                                }

                                if let Some((ok, msg)) = &self.backup_status {
                                    ui.add_space(5.0);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(msg).size(11.0).color(if *ok {
                                                p.accent_green
                                            } else {
                                                p.accent_red
                                            }),
                                        )
                                        .wrap(),
                                    );
                                }
                            },
                        );
                    });
            });
    }

    fn render_footer(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, p: &Palette) {
        Frame::new()
            .fill(p.bg_chrome)
            .inner_margin(Margin::symmetric(14, 8))
            .stroke(Stroke::new(0.75, p.border))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    if let Some((msg, _)) = &self.toast {
                        ui.label(
                            RichText::new(msg)
                                .size(11.5)
                                .strong()
                                .color(p.accent_green),
                        );
                    } else if self.tab == UiTab::History && self.preview.is_none() {
                        for cap in ["↑↓", "↵ Copy", "⌘Y", "⌘⇧P", "Esc"] {
                            draw_keycap(ui, cap, p);
                        }
                    } else if let Some(parsed) = self
                        .settings
                        .shortcut
                        .as_deref()
                        .and_then(ParsedShortcut::parse)
                    {
                        ui.label(RichText::new("Toggle:").size(11.0).color(p.text_muted));
                        for cap in parsed.keycap_symbols() {
                            draw_keycap(ui, cap, p);
                        }
                    } else {
                        ui.label(
                            RichText::new("Auto-saving locally")
                                .size(11.0)
                                .color(p.text_muted),
                        );
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        let hide_btn = secondary_button("Hide", p);
                        if ui
                            .add(hide_btn)
                            .on_hover_text(
                                "Hide popup — ClipMind keeps saving in the background",
                            )
                            .clicked()
                        {
                            self.hide_window(ctx);
                        }

                        if self.confirm_clear {
                            let confirm_btn = egui::Button::new(
                                RichText::new("Confirm")
                                    .size(11.0)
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
                                    self.set_toast("Cleared unpinned (pinned kept)");
                                } else {
                                    self.set_toast("All history cleared");
                                }
                            }
                            if ui.add(secondary_button("Cancel", p)).clicked() {
                                self.confirm_clear = false;
                            }
                        } else if ui.add(secondary_button("Clear", p)).clicked() {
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
        if !self.window_visible && self.close_anim_start.is_none() {
            return;
        }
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
                UiTab::Collections => self.render_collections_tab(ui, &ctx, &p),
                UiTab::Timeline => self.render_timeline_tab(ui, &ctx, &p),
                UiTab::Notes => self.render_notes_tab(ui, &ctx, &p),
                UiTab::Settings => self.render_settings_tab(ui, &ctx, &p),
            });
    }
}

fn compute_smart_board_counts(items: &[ClipItem]) -> [usize; 7] {
    let mut counts = [0usize; 7];
    for (idx, sb) in SmartBoard::ALL.into_iter().enumerate() {
        counts[idx] = items.iter().filter(|it| sb.matches(it)).count();
    }
    counts
}

fn draw_clip_card(
    ui: &mut egui::Ui,
    idx: usize,
    item: &ClipItem,
    cached_classification: Option<&classifier::TextClassification>,
    thumb: Option<&TextureHandle>,
    order_num: Option<usize>,
    is_selected: bool,
    just_copied: bool,
    card_outer_w: f32,
    mask_secrets: bool,
    is_searching: bool,
    search_snippet: Option<&str>,
    search_query: &str,
    collections: &[Collection],
    memberships: &HashMap<i64, HashSet<i64>>,
    workflows_list: &[Workflow],
    p: &Palette,
) -> (egui::Rect, Option<CardAction>) {
    let mut action: Option<CardAction> = None;

    let classification: Option<classifier::TextClassification> = if item.kind == ClipKind::Text {
        Some(
            cached_classification
                .cloned()
                .unwrap_or_else(|| {
                    classifier::classify_text(item.text_content.as_deref().unwrap_or(""))
                }),
        )
    } else {
        None
    };
    let is_secret = classification
        .as_ref()
        .is_some_and(|c| c.secret.is_some());
    let is_link = item.is_link_entry();
    let is_file = item.is_file_entry();
    let has_ocr = item
        .ocr_text
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());
    let has_source = item.source_url.is_some() || item.source_file_path.is_some();

    let accent = if just_copied {
        p.accent_green
    } else if is_secret {
        p.accent_red
    } else if order_num.is_some() || is_selected {
        p.accent_blue
    } else if item.pinned {
        p.accent_amber
    } else {
        match item.kind {
            ClipKind::Text => p.accent_blue,
            ClipKind::Image => p.accent_green,
        }
    };

    let card_rect_id = ui.scope_id().with(("clip_rect", item.id));
    let menu_open_id = ui.scope_id().with(("clip_menu_open", item.id));
    let prev_rect = ui.ctx().data(|d| d.get_temp::<egui::Rect>(card_rect_id));
    let was_hovered = prev_rect.is_some_and(|r| ui.rect_contains_pointer(r));
    let was_menu_open = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(menu_open_id))
        .unwrap_or(false);
    let show_actions = is_selected || was_hovered || was_menu_open;

    let inner_w = (card_outer_w - 26.0).max(200.0);
    let card_fill = if order_num.is_some() || is_selected {
        p.bg_card_selected
    } else if was_hovered {
        p.bg_card_hover
    } else {
        p.bg_card
    };
    let card_stroke = if just_copied {
        Stroke::new(1.4, p.accent_green)
    } else if order_num.is_some() || is_selected {
        Stroke::new(1.3, p.accent_blue)
    } else if item.pinned {
        Stroke::new(1.1, p.accent_amber.linear_multiply(0.6))
    } else if was_hovered {
        Stroke::new(1.0, p.accent_blue.linear_multiply(0.45))
    } else {
        Stroke::new(0.85, p.border)
    };

    let frame = Frame::new()
        .fill(card_fill)
        .stroke(card_stroke)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(11, 8));

    let resp = frame.show(ui, |ui| {
        ui.set_width(inner_w);
        ui.set_max_width(inner_w);

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;

            if order_num.is_some() || show_actions {
                let select_label = match order_num {
                    Some(n) => format!("{n}"),
                    None => "+".to_string(),
                };
                let select_btn = egui::Button::new(
                    RichText::new(select_label)
                        .size(10.5)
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
                .corner_radius(CornerRadius::same(5))
                .min_size(Vec2::new(20.0, 18.0));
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
            }

            let (badge_label, kind_color) = if item.kind == ClipKind::Image {
                if is_file {
                    ("FILE", p.accent_amber)
                } else {
                    ("IMG", p.accent_green)
                }
            } else if is_link {
                ("LINK", p.accent_blue)
            } else if is_file {
                ("FILE", p.accent_amber)
            } else {
                ("TEXT", p.accent_blue)
            };
            Frame::new()
                .fill(kind_color.linear_multiply(if p.is_dark { 0.18 } else { 0.12 }))
                .corner_radius(CornerRadius::same(5))
                .inner_margin(Margin::symmetric(5, 1))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(badge_label)
                            .size(9.0)
                            .strong()
                            .color(kind_color),
                    );
                });

            if item.pinned {
                Frame::new()
                    .fill(p.accent_amber.linear_multiply(0.18))
                    .corner_radius(CornerRadius::same(5))
                    .inner_margin(Margin::symmetric(5, 1))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("★ PIN")
                                .size(9.0)
                                .strong()
                                .color(p.accent_amber),
                        );
                    });
            }

            if just_copied {
                Frame::new()
                    .fill(p.accent_green.linear_multiply(0.20))
                    .corner_radius(CornerRadius::same(5))
                    .inner_margin(Margin::symmetric(5, 1))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("✓ COPIED")
                                .size(9.0)
                                .strong()
                                .color(p.accent_green),
                        );
                    });
            } else if !show_actions {
                ui.label(
                    RichText::new(item.formatted_time())
                        .size(10.5)
                        .color(p.text_muted),
                );
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;

                if show_actions {
                    let menu_resp = ui.menu_button(
                        RichText::new("⋯")
                            .size(13.0)
                            .strong()
                            .color(p.text_primary),
                        |ui| {
                            ui.set_min_width(156.0);
                            if ui.button("Preview / Edit  (⌘Y)").clicked() {
                                action = Some(CardAction::Preview(idx));
                                ui.close();
                            }
                            if ui.button("Copy (Keep Open)  (⌘↵)").clicked() {
                                action = Some(CardAction::CopyKeepOpen(idx));
                                ui.close();
                            }
                            let bundle_lbl = if order_num.is_some() {
                                "Remove from Bundle"
                            } else {
                                "Add to Bundle (1,2,3…)"
                            };
                            if ui.button(bundle_lbl).clicked() {
                                action = Some(CardAction::ToggleSelect(item.id));
                                ui.close();
                            }
                            if has_ocr && ui.button("Copy OCR Text").clicked() {
                                action = Some(CardAction::CopyOcr(idx));
                                ui.close();
                            }
                            if has_source && ui.button("Open Original Source").clicked() {
                                action = Some(CardAction::OpenSource(idx));
                                ui.close();
                            }
                            // Contextual Quick Actions tailored strictly to content type.
                            if item.kind == ClipKind::Text {
                                let tag = classification.as_ref().and_then(|c| c.tag);
                                match tag {
                                    Some(AutoTag::Url) => {
                                        if ui.button("Clean URL (Preview)").clicked() {
                                            action = Some(CardAction::QuickTransform(idx, "clean_url"));
                                            ui.close();
                                        }
                                    }
                                    Some(AutoTag::Json) => {
                                        if ui.button("Format JSON (Preview)").clicked() {
                                            action = Some(CardAction::QuickTransform(idx, "format_json"));
                                            ui.close();
                                        }
                                        if ui.button("Minify JSON (Preview)").clicked() {
                                            action = Some(CardAction::QuickTransform(idx, "minify_json"));
                                            ui.close();
                                        }
                                        if ui.button("Validate JSON").clicked() {
                                            action = Some(CardAction::QuickTransform(idx, "validate_json"));
                                            ui.close();
                                        }
                                    }
                                    Some(AutoTag::Code) => {
                                        if ui.button("Trim Whitespace (Preview)").clicked() {
                                            action = Some(CardAction::QuickTransform(idx, "trim"));
                                            ui.close();
                                        }
                                    }
                                    _ => {
                                        if ui.button("Trim Whitespace (Preview)").clicked() {
                                            action = Some(CardAction::QuickTransform(idx, "trim"));
                                            ui.close();
                                        }
                                        if ui.button("Title Case (Preview)").clicked() {
                                            action = Some(CardAction::QuickTransform(idx, "title_case"));
                                            ui.close();
                                        }
                                        if ui.button("Quick Summary (0 MB)").clicked() {
                                            action = Some(CardAction::QuickTransform(idx, "summary"));
                                            ui.close();
                                        }
                                    }
                                }
                                let enabled_wfs: Vec<&Workflow> =
                                    workflows_list.iter().filter(|w| w.enabled).collect();
                                if !enabled_wfs.is_empty() {
                                    ui.menu_button("Run Workflow", |ui| {
                                        for wf in enabled_wfs {
                                            if ui.button(&wf.name).clicked() {
                                                action = Some(CardAction::RunWorkflow(idx, wf.id));
                                                ui.close();
                                            }
                                        }
                                    });
                                }
                            }
                            ui.menu_button("Add to Collection", |ui| {
                                if collections.is_empty() {
                                    if ui.button("+ Create Collection…").clicked() {
                                        action = Some(CardAction::GoToCollections);
                                        ui.close();
                                    }
                                } else {
                                    for col in collections {
                                        let in_col = memberships
                                            .get(&col.id)
                                            .is_some_and(|set| set.contains(&item.id));
                                        let lbl = if in_col {
                                            format!("✓ {}", col.name)
                                        } else {
                                            col.name.clone()
                                        };
                                        if ui.button(lbl).clicked() {
                                            action = Some(CardAction::ToggleCollection(
                                                col.id, item.id,
                                            ));
                                            ui.close();
                                        }
                                    }
                                }
                            });
                            ui.separator();
                            let pin_txt = if item.pinned {
                                "Unpin  (⌘⇧P)"
                            } else {
                                "Pin to Top  (⌘⇧P)"
                            };
                            if ui.button(pin_txt).clicked() {
                                action = Some(CardAction::TogglePin(item.id, !item.pinned));
                                ui.close();
                            }
                            if ui
                                .button(RichText::new("Delete  (⌘⌫)").color(p.accent_red))
                                .clicked()
                            {
                                action = Some(CardAction::Delete(item.id));
                                ui.close();
                            }
                        },
                    );
                    let menu_is_open = menu_resp.inner.is_some();
                    ui.ctx()
                        .data_mut(|d| d.insert_temp(menu_open_id, menu_is_open));

                    let del_btn = egui::Button::new(
                        RichText::new("Delete").size(10.5).color(p.accent_red),
                    )
                    .fill(p.accent_red.linear_multiply(if p.is_dark { 0.14 } else { 0.10 }))
                    .stroke(Stroke::new(1.0, p.accent_red.linear_multiply(0.32)))
                    .corner_radius(CornerRadius::same(6));
                    if ui
                        .add(del_btn)
                        .on_hover_text("Delete item (⌘⌫)")
                        .clicked()
                    {
                        action = Some(CardAction::Delete(item.id));
                    }

                    let pin_label = if item.pinned { "Unpin" } else { "Pin" };
                    let pin_btn = egui::Button::new(
                        RichText::new(pin_label)
                            .size(10.5)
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
                            p.accent_amber.linear_multiply(0.50)
                        } else {
                            p.border
                        },
                    ))
                    .corner_radius(CornerRadius::same(6));
                    if ui
                        .add(pin_btn)
                        .on_hover_text("Pin / Unpin (⌘⇧P)")
                        .clicked()
                    {
                        action = Some(CardAction::TogglePin(item.id, !item.pinned));
                    }

                    let copy_btn = egui::Button::new(
                        RichText::new(if just_copied { "✓" } else { "Copy" })
                            .size(10.5)
                            .strong()
                            .color(p.on_accent),
                    )
                    .fill(if just_copied {
                        p.accent_green
                    } else {
                        p.accent_blue
                    })
                    .corner_radius(CornerRadius::same(6));
                    if ui
                        .add(copy_btn)
                        .on_hover_text("Copy to clipboard (↵)")
                        .clicked()
                    {
                        action = Some(CardAction::Copy(idx));
                    }
                } else {
                    ui.ctx().data_mut(|d| d.insert_temp(menu_open_id, false));
                    ui.label(
                        RichText::new(item.meta_badge())
                            .size(10.5)
                            .color(p.text_muted),
                    );
                }
            });
        });

        ui.add_space(5.0);

        let body_resp = ui
            .scope(|ui| {
                ui.set_width(inner_w);
                ui.set_max_width(inner_w);

                // Source / file / link metadata chip row when available.
                if item.source_app.is_some()
                    || item.source_title.is_some()
                    || item.link_domain().is_some()
                    || item.file_display_name().is_some()
                {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        if let Some(domain) = item.link_domain() {
                            Frame::new()
                                .fill(p.accent_blue.linear_multiply(if p.is_dark { 0.16 } else { 0.10 }))
                                .corner_radius(CornerRadius::same(4))
                                .inner_margin(Margin::symmetric(5, 1))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(format!("↗ {domain}"))
                                            .size(9.5)
                                            .strong()
                                            .color(p.accent_blue_text),
                                    );
                                });
                        } else if let Some(fname) = item.file_display_name() {
                            Frame::new()
                                .fill(p.accent_amber.linear_multiply(if p.is_dark { 0.16 } else { 0.10 }))
                                .corner_radius(CornerRadius::same(4))
                                .inner_margin(Margin::symmetric(5, 1))
                                .show(ui, |ui| {
                                    let short: String = fname.chars().take(34).collect();
                                    ui.label(
                                        RichText::new(short)
                                            .size(9.5)
                                            .strong()
                                            .color(p.accent_amber),
                                    );
                                });
                        }
                        if let Some(app_label) = item.source_app.as_deref() {
                            ui.label(
                                RichText::new(format!("From {app_label}"))
                                    .size(10.0)
                                    .color(p.text_muted),
                            );
                        }
                        if let Some(title) = item.source_title.as_deref() {
                            let short: String = title.chars().take(38).collect();
                            ui.label(
                                RichText::new(format!("• {short}"))
                                    .size(10.0)
                                    .color(p.text_muted),
                            );
                        }
                    });
                    ui.add_space(3.0);
                }

                // Smart auto-tags, live color swatch, OCR badge & secret warning.
                if let Some(cls) = classification.as_ref() {
                    if cls.secret.is_some() || cls.tag.is_some() {
                        ui.horizontal(|ui| {
                            if let Some(sec) = cls.secret {
                                Frame::new()
                                    .fill(p.accent_red.linear_multiply(if p.is_dark { 0.22 } else { 0.14 }))
                                    .stroke(Stroke::new(1.0, p.accent_red.linear_multiply(0.45)))
                                    .corner_radius(CornerRadius::same(4))
                                    .inner_margin(Margin::symmetric(5, 1))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(format!("⚠ {}", sec.label()))
                                                .size(9.0)
                                                .strong()
                                                .color(p.accent_red),
                                        );
                                    });
                            }
                            if let Some(tag) = cls.tag {
                                if tag != AutoTag::Url {
                                    let tag_color = match tag {
                                        AutoTag::Email => p.accent_green,
                                        AutoTag::Json => p.accent_amber,
                                        AutoTag::Code => p.accent_blue_text,
                                        AutoTag::Color => p.accent_green,
                                        AutoTag::Url => p.accent_blue,
                                    };
                                    Frame::new()
                                        .fill(tag_color.linear_multiply(if p.is_dark { 0.18 } else { 0.12 }))
                                        .corner_radius(CornerRadius::same(4))
                                        .inner_margin(Margin::symmetric(5, 1))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                if let Some([r, g, b]) = cls.color_rgb {
                                                    let (sw, _) = ui.allocate_exact_size(
                                                        Vec2::new(11.0, 11.0),
                                                        Sense::hover(),
                                                    );
                                                    ui.painter().rect_filled(
                                                        sw,
                                                        CornerRadius::same(3),
                                                        Color32::from_rgb(r, g, b),
                                                    );
                                                    ui.painter().rect_stroke(
                                                        sw,
                                                        CornerRadius::same(3),
                                                        Stroke::new(1.0, p.border),
                                                        StrokeKind::Inside,
                                                    );
                                                }
                                                ui.label(
                                                    RichText::new(tag.label())
                                                        .size(9.0)
                                                        .strong()
                                                        .color(tag_color),
                                                );
                                            });
                                        });
                                }
                            }
                        });
                        ui.add_space(3.0);
                    }
                } else if item.kind == ClipKind::Image {
                    let cat = screenshot_intel::classify_screenshot(item);
                    let ocr_secret = screenshot_intel::ocr_contains_secret(item);
                    if cat.is_some() || has_ocr {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(4.0, 2.0);
                            if let Some(c) = cat {
                                let cat_color = match c {
                                    ScreenshotCategory::Error => p.accent_red,
                                    ScreenshotCategory::Code => p.accent_blue_text,
                                    ScreenshotCategory::Receipt => p.accent_amber,
                                    ScreenshotCategory::Diagram => p.accent_green,
                                    ScreenshotCategory::Website => p.accent_blue,
                                    ScreenshotCategory::Document | ScreenshotCategory::Ui => {
                                        p.text_secondary
                                    }
                                };
                                Frame::new()
                                    .fill(cat_color.linear_multiply(if p.is_dark {
                                        0.18
                                    } else {
                                        0.12
                                    }))
                                    .corner_radius(CornerRadius::same(4))
                                    .inner_margin(Margin::symmetric(5, 1))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(c.label())
                                                .size(9.0)
                                                .strong()
                                                .color(cat_color),
                                        );
                                    });
                            }
                            if has_ocr {
                                Frame::new()
                                    .fill(p.accent_green.linear_multiply(if p.is_dark {
                                        0.18
                                    } else {
                                        0.12
                                    }))
                                    .corner_radius(CornerRadius::same(4))
                                    .inner_margin(Margin::symmetric(5, 1))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(if ocr_secret && mask_secrets {
                                                "OCR ⚠ MASKED"
                                            } else {
                                                "OCR"
                                            })
                                            .size(9.0)
                                            .strong()
                                            .color(if ocr_secret && mask_secrets {
                                                p.accent_red
                                            } else {
                                                p.accent_green
                                            }),
                                        );
                                    });
                                if let Some(ocr_txt) = item.ocr_text.as_deref() {
                                    let snippet_txt = if ocr_secret && mask_secrets {
                                        classifier::mask_secret(ocr_txt)
                                    } else {
                                        ocr_txt
                                            .lines()
                                            .map(str::trim)
                                            .find(|l| !l.is_empty())
                                            .unwrap_or("")
                                            .chars()
                                            .take(if is_searching { 64 } else { 42 })
                                            .collect()
                                    };
                                    if !snippet_txt.is_empty() {
                                        ui.label(
                                            RichText::new(format!("\"{snippet_txt}\""))
                                                .size(10.5)
                                                .italics()
                                                .color(if ocr_secret && mask_secrets {
                                                    p.accent_red
                                                } else {
                                                    p.text_muted
                                                }),
                                        );
                                    }
                                }
                            }
                        });
                        ui.add_space(3.0);
                    }
                }

                match item.kind {
                    ClipKind::Text => {
                        let raw_text = item.text_content.as_deref().unwrap_or("");
                        let display = if is_secret && mask_secrets {
                            format!(
                                "{}  (masked — ⌘Y to preview)",
                                classifier::mask_secret(raw_text)
                            )
                        } else {
                            item.preview_body().unwrap_or_else(|| item.preview_title())
                        };
                        let use_mono = matches!(
                            classification.as_ref().and_then(|c| c.tag),
                            Some(AutoTag::Code | AutoTag::Json | AutoTag::Color)
                        );
                        let rich = if use_mono {
                            RichText::new(display).font(FontId::monospace(11.5))
                        } else {
                            RichText::new(display).size(12.5)
                        };
                        ui.add(
                            egui::Label::new(rich.color(if is_secret && mask_secrets {
                                p.accent_red
                            } else if is_link {
                                p.accent_blue_text
                            } else {
                                p.text_primary
                            }))
                            .wrap(),
                        );
                        if is_searching && !(is_secret && mask_secrets) {
                            if let Some(snip) = search_snippet {
                                ui.add_space(2.0);
                                render_highlighted_snippet(ui, snip, search_query, p);
                            }
                        }
                    }
                    ClipKind::Image => {
                        ui.horizontal(|ui| {
                            if let Some(tex) = thumb {
                                let size = tex.resolution_vec2();
                                let max_w = 180.0_f32.min((inner_w * 0.45).max(80.0));
                                let max_h = 86.0;
                                let scale = (max_w / size.x.max(1.0))
                                    .min(max_h / size.y.max(1.0))
                                    .min(1.0);
                                let draw_size = size * scale;
                                Frame::new()
                                    .fill(p.bg_input)
                                    .stroke(Stroke::new(0.8, p.border))
                                    .corner_radius(CornerRadius::same(7))
                                    .inner_margin(Margin::same(3))
                                    .show(ui, |ui| {
                                        ui.image((tex.id(), draw_size));
                                    });
                                ui.add_space(6.0);
                            }
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(item.preview_title())
                                        .size(12.0)
                                        .strong()
                                        .color(p.text_primary),
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "{}  •  {}",
                                        item.meta_badge(),
                                        item.formatted_time()
                                    ))
                                    .size(10.5)
                                    .color(p.text_muted),
                                );
                                if is_selected {
                                    ui.add_space(2.0);
                                    ui.label(
                                        RichText::new("↵ Copy  •  ⌘Y Preview & Crop")
                                            .size(10.0)
                                            .color(p.accent_blue_text),
                                    );
                                }
                            });
                        });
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
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if body_click.clicked() && action.is_none() {
            action = Some(CardAction::Copy(idx));
        }
    });

    let rect = resp.response.rect;
    ui.ctx().data_mut(|d| d.insert_temp(card_rect_id, rect));

    // Subtle zero-idle-CPU micro-animation for hover/selection border & left accent bar.
    let anim_t = ui.ctx().animate_bool_with_time(
        ui.scope_id().with(("clip_hl_anim", item.id)),
        is_selected || was_hovered || just_copied,
        0.12,
    );
    if is_selected || item.pinned || is_secret || just_copied || anim_t > 0.02 {
        let base_strength = if is_selected || item.pinned || is_secret || just_copied {
            1.0
        } else {
            anim_t
        };
        let half_h = ((rect.height() - 16.0) * 0.5).max(4.0) * (0.45 + 0.55 * base_strength);
        let cy = rect.center().y;
        let bar = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 1.5, cy - half_h),
            egui::pos2(rect.left() + 4.0, cy + half_h),
        );
        ui.painter()
            .rect_filled(bar, CornerRadius::same(2), accent.linear_multiply(base_strength));
    }

    (rect, action)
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
    let open_full_item = MenuItem::new("Open Full App", true, None);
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
    let _ = menu.append(&open_full_item);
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
        open_full: open_full_item.id().clone(),
        toggle_pause: pause_item.id().clone(),
        settings: settings_item.id().clone(),
        clear: clear_item.id().clone(),
        quit: quit_item.id().clone(),
    };

    (tray, Some(ids), Some(pause_item), Some(show_item))
}

fn item_matches_simple_search(item: &ClipItem, q_lower: &str) -> bool {
    if q_lower.is_empty() {
        return true;
    }
    item.text_content
        .as_deref()
        .is_some_and(|s| s.to_ascii_lowercase().contains(q_lower))
        || item
            .ocr_text
            .as_deref()
            .is_some_and(|s| s.to_ascii_lowercase().contains(q_lower))
        || item
            .source_app
            .as_deref()
            .is_some_and(|s| s.to_ascii_lowercase().contains(q_lower))
        || item
            .source_title
            .as_deref()
            .is_some_and(|s| s.to_ascii_lowercase().contains(q_lower))
        || item
            .source_url
            .as_deref()
            .is_some_and(|s| s.to_ascii_lowercase().contains(q_lower))
}

fn render_highlighted_snippet(ui: &mut egui::Ui, snippet: &str, query: &str, p: &Palette) {
    let mut job = egui::text::LayoutJob::default();
    let lower_snip = snippet.to_ascii_lowercase();
    let terms: Vec<String> = query
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_ascii_lowercase())
        .filter(|w| !w.is_empty())
        .collect();

    let normal_fmt = egui::TextFormat {
        font_id: FontId::proportional(10.5),
        color: p.text_muted,
        ..Default::default()
    };
    let match_fmt = egui::TextFormat {
        font_id: FontId::proportional(10.5),
        color: p.text_primary,
        background: p.accent_blue.linear_multiply(if p.is_dark { 0.36 } else { 0.22 }),
        ..Default::default()
    };

    if terms.is_empty() {
        job.append(snippet, 0.0, normal_fmt);
    } else {
        let mut cursor = 0usize;
        while cursor < snippet.len() {
            let mut best: Option<(usize, usize)> = None;
            for term in &terms {
                if let Some(rel) = lower_snip[cursor..].find(term.as_str()) {
                    let abs = cursor + rel;
                    let end = abs + term.len();
                    if abs <= snippet.len() && end <= snippet.len()
                        && snippet.is_char_boundary(abs)
                        && snippet.is_char_boundary(end)
                    {
                        if best.is_none_or(|(b_start, _)| abs < b_start) {
                            best = Some((abs, end));
                        }
                    }
                }
            }
            if let Some((start, end)) = best {
                if start > cursor {
                    job.append(&snippet[cursor..start], 0.0, normal_fmt.clone());
                }
                job.append(&snippet[start..end], 0.0, match_fmt.clone());
                cursor = end;
            } else {
                job.append(&snippet[cursor..], 0.0, normal_fmt.clone());
                break;
            }
        }
    }
    ui.add(egui::Label::new(job).wrap());
}

/// Loads native macOS SF Pro & SF Mono system fonts at runtime (0 extra binary bytes)
/// while keeping egui's built-in fallback fonts for special symbols and Unicode glyphs.
fn install_sf_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let mut loaded_any = false;

    if let Ok(bytes) = std::fs::read("/System/Library/Fonts/SFNS.ttf") {
        fonts
            .font_data
            .insert("sf_pro".to_owned(), Arc::new(FontData::from_owned(bytes)));
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "sf_pro".to_owned());
        loaded_any = true;
    }

    if let Ok(bytes) = std::fs::read("/System/Library/Fonts/SFNSMono.ttf") {
        fonts
            .font_data
            .insert("sf_mono".to_owned(), Arc::new(FontData::from_owned(bytes)));
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(0, "sf_mono".to_owned());
        loaded_any = true;
    }

    if loaded_any {
        ctx.set_fonts(fonts);
    }

    let mut style = (*ctx.global_style()).clone();
    style
        .text_styles
        .insert(TextStyle::Heading, FontId::proportional(17.0));
    style
        .text_styles
        .insert(TextStyle::Body, FontId::proportional(13.0));
    style
        .text_styles
        .insert(TextStyle::Button, FontId::proportional(12.0));
    style
        .text_styles
        .insert(TextStyle::Small, FontId::proportional(10.5));
    style
        .text_styles
        .insert(TextStyle::Monospace, FontId::monospace(12.0));
    style.spacing.scroll.floating = true;
    style.spacing.scroll.bar_width = 6.0;
    ctx.set_global_style(style);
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
    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.menu_corner_radius = CornerRadius::same(10);
    visuals.popup_shadow = egui::epaint::Shadow {
        offset: [0, 8],
        blur: 20,
        spread: 0,
        color: Color32::from_black_alpha(if p.is_dark { 110 } else { 42 }),
    };
    visuals.widgets.noninteractive.bg_fill = p.bg_card;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text_primary);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(7);
    visuals.widgets.inactive.bg_fill = p.bg_button_subtle;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, p.text_primary);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(7);
    visuals.widgets.hovered.bg_fill = p.bg_card_hover;
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, p.text_primary);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(7);
    visuals.widgets.active.bg_fill = p.bg_card_selected;
    visuals.widgets.active.corner_radius = CornerRadius::same(7);
    visuals.selection.bg_fill = p.accent_blue.linear_multiply(if p.is_dark { 0.35 } else { 0.22 });
    visuals.selection.stroke = Stroke::new(1.0, p.accent_blue);
    ctx.set_visuals(visuals);
}

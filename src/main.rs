#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod edit;
mod pdf_ops;

use edit::{EditState, History};
use eframe::egui;
use egui::{Color32, ColorImage, TextureHandle, TextureOptions, Vec2};
use pdfium_render::prelude::*;
use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

#[cfg(any(unix, windows))]
use std::process::Command;

include!(concat!(env!("OUT_DIR"), "/license_catalog.rs"));

const DEFAULT_RECENT_FILES_LIMIT: usize = 20;
const MAX_RECENT_FILES_LIMIT: usize = 100;
const DEFAULT_REMEMBER_LAST_FOLDER: bool = true;
const MIN_RECENT_FILES_MENU_WIDTH: f32 = 220.0;
const MAX_RECENT_FILES_MENU_WIDTH: f32 = 520.0;
const MAX_RECENT_FILE_LABEL_CHARS: usize = 120;
const WHEEL_PAGE_CHANGE_COOLDOWN: Duration = Duration::from_millis(250);
const SCROLL_TO_BOTTOM_OFFSET: f32 = 1.0e6;
const THUMBNAIL_PANEL_DEFAULT_WIDTH: f32 = 240.0;
const THUMBNAIL_PANEL_MIN_WIDTH: f32 = 220.0;
const THUMBNAIL_PANEL_MAX_WIDTH: f32 = 360.0;
const DEFAULT_THUMBNAIL_ASPECT: f32 = std::f32::consts::FRAC_1_SQRT_2;
const THUMBNAIL_WIDTH: f32 = 180.0;
const THUMBNAIL_MAX_HEIGHT: f32 = 260.0;
const THUMBNAIL_LABEL_SPACE: f32 = 22.0;
const THUMBNAIL_GAP: f32 = 8.0;
const RECENT_FILES_KEY: &str = "recent_files";
const RECENT_FILES_LIMIT_KEY: &str = "recent_files_limit";
const REMEMBER_LAST_FOLDER_KEY: &str = "remember_last_folder";
const LAST_OPENED_FOLDER_KEY: &str = "last_opened_folder";

fn main() -> eframe::Result<()> {
    env_logger::init();
    let initial_path = std::env::args().nth(1).map(PathBuf::from);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("pdf-viewer")
            .with_inner_size([1100.0, 800.0])
            .with_min_inner_size([500.0, 400.0])
            .with_title("PDF Viewer"),
        ..Default::default()
    };

    eframe::run_native(
        "PDF Viewer",
        options,
        Box::new(move |cc| {
            let recent_files_limit = cc
                .storage
                .and_then(|storage| storage.get_string(RECENT_FILES_LIMIT_KEY))
                .and_then(|value| value.parse::<usize>().ok())
                .map(clamp_recent_files_limit)
                .unwrap_or(DEFAULT_RECENT_FILES_LIMIT);
            let recent_files = cc
                .storage
                .and_then(|storage| storage.get_string(RECENT_FILES_KEY))
                .map(|value| decode_recent_files(&value, recent_files_limit))
                .unwrap_or_default();
            let remember_last_folder = cc
                .storage
                .and_then(|storage| storage.get_string(REMEMBER_LAST_FOLDER_KEY))
                .and_then(|value| value.parse::<bool>().ok())
                .unwrap_or(DEFAULT_REMEMBER_LAST_FOLDER);
            let last_opened_folder = cc
                .storage
                .and_then(|storage| storage.get_string(LAST_OPENED_FOLDER_KEY))
                .and_then(|value| decode_path(&value));
            Ok(Box::new(PdfViewerApp::new(
                initial_path,
                recent_files,
                recent_files_limit,
                remember_last_folder,
                last_opened_folder,
            )))
        }),
    )
}

#[derive(Clone, Copy, PartialEq)]
enum FitMode {
    Manual,
    Width,
    Page,
}

#[derive(Clone, Copy, PartialEq)]
enum PageRangeChoice {
    All,
    Current,
    Custom,
}

struct PrintState {
    printer_list: Vec<String>,
    default_printer: Option<String>,
    selected_printer: Option<String>,
    page_range: PageRangeChoice,
    custom_range: String,
    copies: u32,
    error: Option<String>,
}

impl Default for PrintState {
    fn default() -> Self {
        Self {
            printer_list: Vec::new(),
            default_printer: None,
            selected_printer: None,
            page_range: PageRangeChoice::All,
            custom_range: String::new(),
            copies: 1,
            error: None,
        }
    }
}

#[derive(Clone, Default)]
struct ThumbnailState {
    texture: Option<TextureHandle>,
    failed: bool,
}

struct PdfDocumentState {
    /// `None` for a new document that was never saved.
    path: Option<PathBuf>,
    name: String,
    page_count: u16,
    current_page: u16,
    texture: Option<TextureHandle>,
    rendered_page: Option<u16>,
    rendered_zoom: f32,
    rendered_fit: FitMode,
    rendered_width: u32,
    page_aspects: Vec<f32>,
    thumbnails: Vec<ThumbnailState>,
    bytes: Vec<u8>,
    history: History,
    /// Selected pages. Always contains `current_page`.
    selection: BTreeSet<u16>,
    /// Where a Shift+click range starts.
    selection_anchor: u16,
}

struct PdfViewerApp {
    pdfium: Rc<Pdfium>,
    document: Option<PdfDocumentState>,
    status: String,
    recent_files: Vec<PathBuf>,
    recent_files_limit: usize,
    remember_last_folder: bool,
    last_opened_folder: Option<PathBuf>,
    zoom: f32,
    fit_mode: FitMode,
    page_input: String,
    show_about: bool,
    show_settings: bool,
    show_print: bool,
    print_state: PrintState,
    show_license_list: bool,
    selected_license: Option<usize>,
    pending_page_scroll: Option<f32>,
    pending_thumbnail_scroll: Option<f32>,
    last_wheel_page_change: Option<Instant>,
    edit: EditState,
}

impl PdfViewerApp {
    fn new(
        initial_path: Option<PathBuf>,
        recent_files: Vec<PathBuf>,
        recent_files_limit: usize,
        remember_last_folder: bool,
        last_opened_folder: Option<PathBuf>,
    ) -> Self {
        let (pdfium, status) = load_pdfium();
        let mut app = Self {
            pdfium: Rc::new(pdfium),
            document: None,
            status,
            recent_files,
            recent_files_limit,
            remember_last_folder,
            last_opened_folder,
            zoom: 1.0,
            fit_mode: FitMode::Width,
            page_input: "1".to_owned(),
            show_about: false,
            show_settings: false,
            show_print: false,
            print_state: PrintState::default(),
            show_license_list: false,
            selected_license: None,
            pending_page_scroll: None,
            pending_thumbnail_scroll: None,
            last_wheel_page_change: None,
            edit: EditState::default(),
        };
        if let Some(path) = initial_path {
            app.open_path(&path);
        }
        app
    }

    fn set_recent_files_limit(&mut self, limit: usize) {
        self.recent_files_limit = clamp_recent_files_limit(limit);
        self.recent_files.truncate(self.recent_files_limit);
    }

    fn set_remember_last_folder(&mut self, remember: bool) {
        self.remember_last_folder = remember;
        if !remember {
            self.last_opened_folder = None;
        }
    }

    fn note_opened_path(&mut self, path: &Path) {
        if !self.remember_last_folder {
            return;
        }
        let path = absolute_path(path);
        if let Some(folder) = path.parent() {
            self.last_opened_folder = Some(folder.to_path_buf());
        }
    }

    fn add_recent_file(&mut self, path: &Path) {
        if self.recent_files_limit == 0 {
            return;
        }
        let path = absolute_path(path);
        self.recent_files.retain(|existing| existing != &path);
        self.recent_files.insert(0, path);
        self.recent_files.truncate(self.recent_files_limit);
    }

    fn open_dialog(&mut self) {
        let mut dialog = rfd::FileDialog::new().add_filter("PDF", &["pdf"]);
        if self.remember_last_folder {
            if let Some(folder) = &self.last_opened_folder {
                if folder.is_dir() {
                    dialog = dialog.set_directory(folder);
                }
            }
        }
        if let Some(path) = dialog.pick_file() {
            self.request_open(path);
        }
    }

    fn open_path(&mut self, path: &Path) {
        match std::fs::read(path) {
            Ok(bytes) => {
                let page_aspects = match pdf_ops::page_aspects(&self.pdfium, &bytes) {
                    Ok(page_aspects) => page_aspects,
                    Err(e) => {
                        self.status = format!("Failed to open {}: {e}", path.display());
                        self.document = None;
                        self.pending_thumbnail_scroll = None;
                        return;
                    }
                };
                let name = file_display_name(path);
                self.status = format!("Loaded {name} ({} pages)", page_aspects.len());
                self.add_recent_file(path);
                self.note_opened_path(path);
                self.show_document(Some(absolute_path(path)), name, bytes, page_aspects);
            }
            Err(e) => {
                self.status = format!("Failed to read {}: {e}", path.display());
                self.document = None;
                self.pending_thumbnail_scroll = None;
            }
        }
    }

    fn show_document(
        &mut self,
        path: Option<PathBuf>,
        name: String,
        bytes: Vec<u8>,
        page_aspects: Vec<f32>,
    ) {
        self.page_input = "1".to_owned();
        self.pending_page_scroll = None;
        self.pending_thumbnail_scroll = Some(0.0);
        self.document = Some(PdfDocumentState {
            history: History::new(path.is_some()),
            path,
            name,
            page_count: page_aspects.len() as u16,
            current_page: 0,
            texture: None,
            rendered_page: None,
            rendered_zoom: self.zoom,
            rendered_fit: self.fit_mode,
            rendered_width: 0,
            thumbnails: vec![ThumbnailState::default(); page_aspects.len()],
            page_aspects,
            bytes,
            selection: BTreeSet::from([0]),
            selection_anchor: 0,
        });
    }

    fn set_page(&mut self, page: u16) {
        let Some(doc) = &mut self.document else {
            return;
        };
        if doc.page_count == 0 {
            return;
        }
        let max = doc.page_count.saturating_sub(1);
        let page = page.min(max);
        if doc.current_page != page {
            doc.current_page = page;
        }
        doc.selection = BTreeSet::from([page]);
        doc.selection_anchor = page;
        self.page_input = (doc.current_page + 1).to_string();
        self.scroll_previews_to_current_page();
    }

    fn scroll_previews_to_current_page(&mut self) {
        let Some(doc) = &self.document else {
            return;
        };
        let offset: f32 = doc
            .page_aspects
            .iter()
            .take(usize::from(doc.current_page))
            .map(|aspect| thumbnail_row_height(*aspect))
            .sum();
        self.pending_thumbnail_scroll = Some(offset);
    }

    fn render_missing_thumbnail(&mut self, ctx: &egui::Context, page_index: usize) {
        let (bytes, aspect) = {
            let Some(doc) = self.document.as_mut() else {
                return;
            };
            let Some(thumbnail) = doc.thumbnails.get(page_index) else {
                return;
            };
            if thumbnail.texture.is_some() || thumbnail.failed {
                return;
            }
            let aspect = doc
                .page_aspects
                .get(page_index)
                .copied()
                .unwrap_or(DEFAULT_THUMBNAIL_ASPECT);
            (std::mem::take(&mut doc.bytes), aspect)
        };

        let size = thumbnail_size(aspect);
        let rendered = render_page_image(
            &self.pdfium,
            &bytes,
            page_index as u16,
            FitMode::Page,
            self.zoom,
            size.x,
            size.y,
            ctx.pixels_per_point(),
        );
        let texture = rendered.ok().map(|image| {
            ctx.load_texture(
                format!("pdf-thumb-{page_index}"),
                image,
                TextureOptions::LINEAR,
            )
        });

        if let Some(doc) = self.document.as_mut() {
            doc.bytes = bytes;
            if let Some(thumbnail) = doc.thumbnails.get_mut(page_index) {
                if let Some(texture) = texture {
                    thumbnail.texture = Some(texture);
                } else {
                    thumbnail.failed = true;
                }
            }
        }
    }

    fn ensure_texture(&mut self, ctx: &egui::Context, available_width: f32, available_height: f32) {
        let need = {
            let Some(doc) = self.document.as_ref() else {
                return;
            };
            if doc.page_count == 0 {
                return;
            }
            let ppp = ctx.pixels_per_point();
            let target_width = (available_width.max(100.0) * ppp) as u32;
            let need = doc.rendered_page != Some(doc.current_page)
                || (self.fit_mode == FitMode::Manual
                    && (doc.rendered_zoom - self.zoom).abs() > 0.001)
                || doc.rendered_fit != self.fit_mode
                || (self.fit_mode != FitMode::Manual && doc.rendered_width != target_width);
            if need {
                Some((
                    target_width,
                    doc.current_page,
                    doc.page_count,
                    doc.name.clone(),
                ))
            } else {
                None
            }
        };

        let Some((target_width, current_page, page_count, name)) = need else {
            return;
        };

        let bytes = {
            let Some(doc) = self.document.as_mut() else {
                return;
            };
            std::mem::take(&mut doc.bytes)
        };

        let ppp = ctx.pixels_per_point();
        let rendered = render_page_image(
            &self.pdfium,
            &bytes,
            current_page,
            self.fit_mode,
            self.zoom,
            available_width,
            available_height,
            ppp,
        );

        if let Some(doc) = self.document.as_mut() {
            doc.bytes = bytes;
        }

        match rendered {
            Ok(color_image) => {
                let texture = ctx.load_texture(
                    format!("pdf-page-{current_page}"),
                    color_image,
                    TextureOptions::LINEAR,
                );
                if let Some(doc) = self.document.as_mut() {
                    doc.texture = Some(texture);
                    doc.rendered_page = Some(current_page);
                    doc.rendered_zoom = self.zoom;
                    doc.rendered_fit = self.fit_mode;
                    doc.rendered_width = target_width;
                }
                self.status = format!("{name} — page {}/{}", current_page + 1, page_count);
            }
            Err(e) => {
                self.status = e;
            }
        }
    }

    fn show_thumbnail_panel(&mut self, ui: &mut egui::Ui) {
        let Some((page_count, current_page)) = self
            .document
            .as_ref()
            .map(|doc| (doc.page_count, doc.current_page))
        else {
            return;
        };

        egui::Panel::left("page_previews")
            .resizable(true)
            .default_size(THUMBNAIL_PANEL_DEFAULT_WIDTH)
            .min_size(THUMBNAIL_PANEL_MIN_WIDTH)
            .max_size(THUMBNAIL_PANEL_MAX_WIDTH)
            .show(ui, |ui| {
                ui.heading("Pages");
                ui.separator();

                let mut scroll_area = egui::ScrollArea::vertical()
                    .id_salt("pdf_thumbnails")
                    .auto_shrink([false, false]);
                if let Some(offset) = self.pending_thumbnail_scroll.take() {
                    scroll_area = scroll_area.vertical_scroll_offset(offset);
                }

                let mut selected_page = None;
                let mut rendered_one = false;
                let ppp = ui.ctx().pixels_per_point();

                scroll_area.show(ui, |ui| {
                    let mut rows = Vec::new();
                    for page_index in 0..usize::from(page_count) {
                        let aspect = self
                            .document
                            .as_ref()
                            .and_then(|doc| doc.page_aspects.get(page_index).copied())
                            .unwrap_or(DEFAULT_THUMBNAIL_ASPECT);
                        let thumb_size = thumbnail_size(aspect);
                        let row_rect = ui
                            .allocate_exact_size(
                                Vec2::new(ui.available_width(), thumbnail_row_height(aspect)),
                                egui::Sense::hover(),
                            )
                            .0;
                        rows.push(row_rect.y_range());
                        if !ui.is_rect_visible(row_rect) {
                            continue;
                        }

                        let cell_rect = row_rect.shrink(THUMBNAIL_GAP);
                        let response = ui.allocate_rect(
                            cell_rect,
                            if self.edit.enabled {
                                egui::Sense::click_and_drag()
                            } else {
                                egui::Sense::click()
                            },
                        );
                        if response.drag_started_by(egui::PointerButton::Primary) {
                            self.start_page_drag(page_index as u16);
                        }
                        if response.clicked() {
                            selected_page = Some(page_index as u16);
                        }
                        if response.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }

                        let (texture, failed) = self
                            .document
                            .as_ref()
                            .and_then(|doc| doc.thumbnails.get(page_index))
                            .map(|thumbnail| (thumbnail.texture.clone(), thumbnail.failed))
                            .unwrap_or((None, false));
                        let needs_render = texture.is_none() && !failed;
                        let is_current = page_index as u16 == current_page;
                        let selected = self
                            .document
                            .as_ref()
                            .is_some_and(|doc| doc.selection.contains(&(page_index as u16)));
                        let fill = if selected {
                            ui.visuals().selection.bg_fill
                        } else {
                            ui.visuals().faint_bg_color
                        };
                        let stroke = if is_current {
                            egui::Stroke::new(2.5, ui.visuals().selection.stroke.color)
                        } else if selected {
                            ui.visuals().selection.stroke
                        } else {
                            ui.visuals().widgets.noninteractive.bg_stroke
                        };
                        ui.painter().rect_filled(cell_rect, 4.0, fill);
                        ui.painter()
                            .rect_stroke(cell_rect, 4.0, stroke, egui::StrokeKind::Inside);

                        let thumb_box = egui::Rect::from_min_size(
                            egui::pos2(cell_rect.center().x - thumb_size.x / 2.0, cell_rect.min.y),
                            thumb_size,
                        );
                        ui.painter().rect_filled(thumb_box, 2.0, Color32::WHITE);

                        if let Some(texture) = texture {
                            let size = texture.resolution_vec2() / ppp;
                            let scale =
                                (thumb_box.width() / size.x).min(thumb_box.height() / size.y);
                            let display_size = size * scale;
                            let image_rect =
                                egui::Rect::from_center_size(thumb_box.center(), display_size);
                            ui.painter().image(
                                texture.id(),
                                image_rect,
                                egui::Rect::from_min_max(
                                    egui::pos2(0.0, 0.0),
                                    egui::pos2(1.0, 1.0),
                                ),
                                Color32::WHITE,
                            );
                        } else if !failed {
                            ui.painter().text(
                                thumb_box.center(),
                                egui::Align2::CENTER_CENTER,
                                "…",
                                egui::FontId::proportional(18.0),
                                ui.visuals().weak_text_color(),
                            );
                        }

                        ui.painter().text(
                            egui::pos2(cell_rect.center().x, cell_rect.max.y - 9.0),
                            egui::Align2::CENTER_CENTER,
                            (page_index + 1).to_string(),
                            egui::FontId::proportional(11.0),
                            ui.visuals().text_color(),
                        );

                        if !rendered_one && needs_render {
                            self.render_missing_thumbnail(ui.ctx(), page_index);
                            rendered_one = true;
                        }
                    }
                    self.update_page_drag(ui, &rows);
                });

                if let Some(page) = selected_page {
                    let modifiers = ui.input(|i| i.modifiers);
                    self.click_thumbnail(page, modifiers);
                }
            });
    }

    fn open_print_dialog(&mut self) {
        if self.document.is_none() {
            self.status = "Open a PDF before printing.".to_owned();
            return;
        }
        let (printer_list, default_printer) = list_printers();
        self.print_state = PrintState {
            selected_printer: default_printer
                .clone()
                .or_else(|| printer_list.first().cloned()),
            printer_list,
            default_printer,
            ..PrintState::default()
        };
        self.show_print = true;
    }

    fn build_print_bytes(&self, range: Option<&str>) -> Result<Vec<u8>, String> {
        let Some(doc) = &self.document else {
            return Err("Open a PDF before printing.".to_owned());
        };
        let Some(range) = range else {
            return Ok(doc.bytes.clone());
        };
        pdf_ops::extract_pages(&self.pdfium, &doc.bytes, range)
    }

    fn submit_print_job(&mut self) -> Result<String, String> {
        let Some(doc) = &self.document else {
            return Err("Open a PDF before printing.".to_owned());
        };
        let page_count = doc.page_count;
        let current_page = doc.current_page;
        let range = match self.print_state.page_range {
            PageRangeChoice::All => None,
            PageRangeChoice::Current => Some((current_page + 1).to_string()),
            PageRangeChoice::Custom => Some(parse_page_range(
                &self.print_state.custom_range,
                page_count,
            )?),
        };
        let bytes = self.build_print_bytes(range.as_deref())?;
        let copies = self.print_state.copies.max(1);
        let printer = self.print_state.selected_printer.clone();
        submit_print(printer.as_deref(), copies, &bytes)?;
        Ok(match printer {
            Some(printer) => format!("Sent to {printer}"),
            None => "Sent to the default printer".to_owned(),
        })
    }

    fn show_print_dialog(&mut self, ctx: &egui::Context) {
        if !self.show_print {
            return;
        }
        let Some((name, page_count, current_page)) = self
            .document
            .as_ref()
            .map(|doc| (doc.name.clone(), doc.page_count, doc.current_page))
        else {
            self.show_print = false;
            return;
        };

        let mut open = self.show_print;
        let mut state = std::mem::take(&mut self.print_state);
        let mut print_clicked = false;
        let mut cancel_clicked = false;
        let mut refresh_clicked = false;

        egui::Window::new("Print")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_size([440.0, 340.0])
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.heading(&name);
                ui.add_space(8.0);

                ui.horizontal(|ui| {
                    ui.label("Printer:");
                    let selected_text = state
                        .selected_printer
                        .clone()
                        .unwrap_or_else(|| "Default printer".to_owned());
                    egui::ComboBox::from_id_salt("print_printer")
                        .selected_text(selected_text)
                        .width(220.0)
                        .show_ui(ui, |ui| {
                            if state.printer_list.is_empty() {
                                ui.label("No printers found");
                            }
                            for printer in &state.printer_list {
                                let label = match &state.default_printer {
                                    Some(default) if default == printer => {
                                        format!("{printer} (default)")
                                    }
                                    _ => printer.clone(),
                                };
                                ui.selectable_value(
                                    &mut state.selected_printer,
                                    Some(printer.clone()),
                                    label,
                                );
                            }
                        });
                    if ui.button("Refresh").clicked() {
                        refresh_clicked = true;
                    }
                });

                ui.add_space(8.0);
                ui.label("Pages:");
                ui.radio_value(
                    &mut state.page_range,
                    PageRangeChoice::All,
                    format!("All pages ({page_count})"),
                );
                ui.radio_value(
                    &mut state.page_range,
                    PageRangeChoice::Current,
                    format!("Current page ({})", current_page + 1),
                );
                ui.horizontal(|ui| {
                    ui.radio_value(&mut state.page_range, PageRangeChoice::Custom, "Custom:");
                    let edit = egui::TextEdit::singleline(&mut state.custom_range)
                        .hint_text("e.g. 1-3,5")
                        .desired_width(120.0);
                    ui.add_enabled(state.page_range == PageRangeChoice::Custom, edit);
                });

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label("Copies:");
                    ui.add(egui::DragValue::new(&mut state.copies).range(1..=99));
                });

                if let Some(error) = &state.error {
                    ui.add_space(8.0);
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }

                ui.add_space(12.0);
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("Print").clicked() {
                        print_clicked = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel_clicked = true;
                    }
                });
            });

        self.print_state = state;

        if refresh_clicked {
            let (printer_list, default_printer) = list_printers();
            self.print_state.printer_list = printer_list;
            self.print_state.default_printer = default_printer.clone();
            let selection_valid = self
                .print_state
                .selected_printer
                .as_ref()
                .is_some_and(|selected| self.print_state.printer_list.contains(selected));
            if !selection_valid {
                self.print_state.selected_printer =
                    default_printer.or_else(|| self.print_state.printer_list.first().cloned());
            }
        }
        if cancel_clicked {
            open = false;
        }
        if print_clicked {
            match self.submit_print_job() {
                Ok(message) => {
                    self.status = message;
                    open = false;
                }
                Err(error) => {
                    self.print_state.error = Some(error);
                }
            }
        }
        self.show_print = open;
    }

    fn show_license_windows(&mut self, ctx: &egui::Context) {
        let mut list_open = self.show_license_list;
        let mut selected = None;

        if list_open {
            egui::Window::new("Third-Party Library Licenses")
                .open(&mut list_open)
                .collapsible(false)
                .resizable(true)
                .default_size([520.0, 520.0])
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(
                        "Third-party libraries used by this app are listed below.\n\
                         Select a library to read its license.",
                    );
                    ui.add_space(6.0);
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for (index, (name, _)) in LICENSE_ENTRIES.iter().enumerate() {
                                if ui.button(*name).clicked() {
                                    selected = Some(index);
                                }
                            }
                        });
                });

            self.show_license_list = list_open && selected.is_none();
            if let Some(index) = selected {
                self.selected_license = Some(index);
            }
        }

        let mut detail_open = self.selected_license.is_some();
        let mut close_detail = false;

        if let Some(index) = self.selected_license {
            let (name, text_index) = LICENSE_ENTRIES[index];
            let text = LICENSE_TEXTS[text_index];

            egui::Window::new(format!("License for {name}"))
                .open(&mut detail_open)
                .collapsible(false)
                .resizable(true)
                .default_size([760.0, 620.0])
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.heading(name);
                        if ui.button("Close").clicked() {
                            close_detail = true;
                        }
                    });
                    ui.add_space(6.0);
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.monospace(text);
                        });
                });

            if !detail_open || close_detail {
                self.selected_license = None;
                self.show_license_list = true;
            }
        }
    }
}

fn absolute_path(path: &Path) -> PathBuf {
    if let Ok(canonical) = path.canonicalize() {
        return canonical;
    }
    if path.is_absolute() {
        return path.to_path_buf();
    }
    std::env::current_dir()
        .map(|dir| dir.join(path))
        .unwrap_or_else(|_| path.to_path_buf())
}

fn file_display_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn encode_recent_files(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|path| encode_os_string(path.as_os_str()))
        .collect::<Vec<_>>()
        .join("\n")
}

fn decode_recent_files(value: &str, limit: usize) -> Vec<PathBuf> {
    value
        .lines()
        .filter_map(|line| decode_os_string(line).map(PathBuf::from))
        .take(clamp_recent_files_limit(limit))
        .collect()
}

fn decode_path(value: &str) -> Option<PathBuf> {
    decode_os_string(value).map(PathBuf::from)
}

fn clamp_recent_files_limit(limit: usize) -> usize {
    limit.min(MAX_RECENT_FILES_LIMIT)
}

fn recent_file_label(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn recent_files_menu_width(ui: &egui::Ui, labels: &[String]) -> f32 {
    let mut max_width = text_width(ui, "No recent files").max(text_width(ui, "Clear List"));
    for label in labels {
        max_width = max_width.max(text_width(ui, label));
    }
    let padding = ui.spacing().button_padding.x * 2.0 + 16.0;
    (max_width + padding).clamp(MIN_RECENT_FILES_MENU_WIDTH, MAX_RECENT_FILES_MENU_WIDTH)
}

fn text_width(ui: &egui::Ui, text: &str) -> f32 {
    let job = egui::text::LayoutJob::simple_singleline(
        text.to_owned(),
        egui::TextStyle::Button.resolve(ui.style()),
        egui::Color32::WHITE,
    );
    ui.ctx()
        .fonts_mut(|fonts| fonts.layout_job(job))
        .rect
        .width()
}

fn truncate_to_width(ui: &egui::Ui, text: &str, max_width: f32) -> String {
    let text: String = text.chars().take(MAX_RECENT_FILE_LABEL_CHARS).collect();
    if text_width(ui, &text) <= max_width {
        return text;
    }
    let mut truncated = String::new();
    for ch in text.chars() {
        let candidate = format!("{truncated}{ch}…");
        if text_width(ui, &candidate) > max_width {
            break;
        }
        truncated.push(ch);
    }
    format!("{truncated}…")
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        encoded.push(char::from_digit((byte >> 4) as u32, 16).unwrap_or('0'));
        encoded.push(char::from_digit((byte & 0x0f) as u32, 16).unwrap_or('0'));
    }
    encoded
}

fn decode_hex(value: &str) -> Option<Vec<u8>> {
    let bytes = value.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let mut decoded = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let high = (pair[0] as char).to_digit(16)?;
        let low = (pair[1] as char).to_digit(16)?;
        decoded.push(((high << 4) | low) as u8);
    }
    Some(decoded)
}

#[cfg(unix)]
fn encode_os_string(value: &OsStr) -> String {
    use std::os::unix::ffi::OsStrExt;
    encode_hex(value.as_bytes())
}

#[cfg(unix)]
fn decode_os_string(value: &str) -> Option<OsString> {
    use std::os::unix::ffi::OsStringExt;
    let bytes = decode_hex(value)?;
    if bytes.is_empty() {
        None
    } else {
        Some(OsString::from_vec(bytes))
    }
}

#[cfg(windows)]
fn encode_os_string(value: &OsStr) -> String {
    use std::os::windows::ffi::OsStrExt;
    let mut encoded = String::new();
    for unit in value.encode_wide() {
        for shift in [12, 8, 4, 0] {
            encoded.push(char::from_digit(((unit >> shift) & 0x0f) as u32, 16).unwrap_or('0'));
        }
    }
    encoded
}

#[cfg(windows)]
fn decode_os_string(value: &str) -> Option<OsString> {
    use std::os::windows::ffi::OsStringExt;
    if value.len() % 4 != 0 {
        return None;
    }
    let mut units = Vec::with_capacity(value.len() / 4);
    for chunk in value.as_bytes().chunks_exact(4) {
        let mut unit = 0u16;
        for byte in chunk {
            let digit = (*byte as char).to_digit(16)? as u16;
            unit = (unit << 4) | digit;
        }
        units.push(unit);
    }
    if units.is_empty() {
        None
    } else {
        Some(OsString::from_wide(&units))
    }
}

#[cfg(not(any(unix, windows)))]
fn encode_os_string(value: &OsStr) -> String {
    encode_hex(value.to_string_lossy().as_bytes())
}

#[cfg(not(any(unix, windows)))]
fn decode_os_string(value: &str) -> Option<OsString> {
    String::from_utf8(decode_hex(value)?)
        .ok()
        .map(OsString::from)
}

impl eframe::App for PdfViewerApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let mut open = false;
        let mut print = false;
        let mut next = false;
        let mut prev = false;
        let mut zoom_in = false;
        let mut zoom_out = false;
        let mut zoom_reset = false;
        let mut save = false;
        let mut undo = false;
        let mut redo = false;
        let mut delete = false;

        self.guard_close(&ctx);

        let dialog_open = self.edit.dialog.is_some();
        let typing = ctx.text_edit_focused();
        ctx.input(|i| {
            // Shortcuts must not change the document behind a modal dialog.
            if dialog_open {
                return;
            }
            if i.modifiers.command && i.key_pressed(egui::Key::S) {
                save = true;
            }
            if !typing && i.modifiers.command && i.key_pressed(egui::Key::Z) {
                undo = !i.modifiers.shift;
                redo = i.modifiers.shift;
            }
            if !typing && i.modifiers.command && i.key_pressed(egui::Key::Y) {
                redo = true;
            }
            if !typing && i.key_pressed(egui::Key::Delete) {
                delete = true;
            }
            if i.key_pressed(egui::Key::ArrowRight) || i.key_pressed(egui::Key::PageDown) {
                next = true;
            }
            if i.key_pressed(egui::Key::ArrowLeft) || i.key_pressed(egui::Key::PageUp) {
                prev = true;
            }
            if i.modifiers.command && i.key_pressed(egui::Key::O) {
                open = true;
            }
            if i.modifiers.command && i.key_pressed(egui::Key::P) {
                print = true;
            }
            if i.modifiers.command
                && (i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals))
            {
                zoom_in = true;
            }
            if i.modifiers.command && i.key_pressed(egui::Key::Minus) {
                zoom_out = true;
            }
            if i.modifiers.command && i.key_pressed(egui::Key::Num0) {
                zoom_reset = true;
            }
        });

        if open {
            self.open_dialog();
        }
        if print {
            self.open_print_dialog();
        }
        if save {
            self.request_save();
        }
        if undo {
            self.undo();
        }
        if redo {
            self.redo();
        }
        if delete && !self.show_print {
            self.request_delete_pages();
        }
        if next {
            if let Some(doc) = &self.document {
                let p = doc.current_page.saturating_add(1);
                self.set_page(p);
            }
        }
        if prev {
            if let Some(doc) = &self.document {
                let p = doc.current_page.saturating_sub(1);
                self.set_page(p);
            }
        }
        if zoom_in {
            self.zoom = (self.zoom * 1.1).min(8.0);
            self.fit_mode = FitMode::Manual;
        }
        if zoom_out {
            self.zoom = (self.zoom / 1.1).max(0.1);
            self.fit_mode = FitMode::Manual;
        }
        if zoom_reset {
            self.zoom = 1.0;
            self.fit_mode = FitMode::Manual;
        }

        egui::Panel::top("menu_bar").show(ui, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                ui.menu_button("File", |ui| {
                    if ui.button("Open PDF…").clicked() {
                        self.open_dialog();
                        ui.close();
                    }
                    if ui.button("New PDF from images…").clicked() {
                        self.request_new_from_images();
                        ui.close();
                    }
                    let recent_files = self.recent_files.clone();
                    let labels = recent_files
                        .iter()
                        .map(|path| recent_file_label(path))
                        .collect::<Vec<_>>();
                    let mut selected_path = None;
                    let mut clear_recent = false;
                    ui.menu_button("Open Recent", |ui| {
                        let menu_width = recent_files_menu_width(ui, &labels);
                        ui.set_width_range(menu_width..=menu_width);
                        let text_max_width =
                            (menu_width - ui.spacing().button_padding.x * 2.0 - 12.0).max(48.0);
                        if recent_files.is_empty() {
                            ui.label("No recent files");
                        } else {
                            for (index, path) in recent_files.iter().enumerate() {
                                let label = truncate_to_width(ui, &labels[index], text_max_width);
                                if ui
                                    .button(label)
                                    .on_hover_text(path.display().to_string())
                                    .clicked()
                                {
                                    selected_path = Some(path.clone());
                                }
                            }
                            ui.separator();
                            if ui.button("Clear List").clicked() {
                                clear_recent = true;
                            }
                        }
                    });
                    if let Some(path) = selected_path {
                        self.request_open(path);
                        ui.close();
                    }
                    if clear_recent {
                        self.recent_files.clear();
                        ui.close();
                    }
                    ui.separator();
                    if ui
                        .add_enabled(self.has_unsaved_changes(), egui::Button::new("Save…"))
                        .clicked()
                    {
                        self.request_save();
                        ui.close();
                    }
                    if ui.button("Print…").clicked() {
                        self.open_print_dialog();
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Settings").clicked() {
                        self.show_settings = true;
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Exit").clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        ui.close();
                    }
                });

                ui.menu_button("Edit", |ui| {
                    self.show_edit_menu(ui);
                });

                ui.menu_button("Help", |ui| {
                    if ui.button("Third-Party Licenses").clicked() {
                        if self.selected_license.is_some() {
                            self.status =
                                "Close the license details before opening the license list."
                                    .to_owned();
                        } else {
                            self.show_license_list = true;
                        }
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("About").clicked() {
                        self.show_about = true;
                        ui.close();
                    }
                });
            });
        });

        egui::Panel::top("toolbar").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button("Open…").clicked() {
                    self.open_dialog();
                }

                ui.separator();

                let has_doc = self.document.is_some();
                let can_prev = self.document.as_ref().is_some_and(|d| d.current_page > 0);
                let can_next = self
                    .document
                    .as_ref()
                    .is_some_and(|d| d.current_page + 1 < d.page_count);

                if ui
                    .add_enabled(can_prev, egui::Button::new("◀"))
                    .on_hover_text("Previous page (Left/PageUp)")
                    .clicked()
                {
                    if let Some(doc) = &self.document {
                        let p = doc.current_page.saturating_sub(1);
                        self.set_page(p);
                    }
                }

                ui.label("Page");
                let resp = ui.add_enabled(
                    has_doc,
                    egui::TextEdit::singleline(&mut self.page_input).desired_width(50.0),
                );
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if enter {
                    if let Ok(n) = self.page_input.trim().parse::<u16>() {
                        if n > 0 {
                            self.set_page(n - 1);
                        }
                    } else if let Some(doc) = &self.document {
                        self.page_input = (doc.current_page + 1).to_string();
                    }
                }

                let total = self.document.as_ref().map(|d| d.page_count).unwrap_or(0);
                ui.label(format!("/ {total}"));

                if ui
                    .add_enabled(can_next, egui::Button::new("▶"))
                    .on_hover_text("Next page (Right/PageDown)")
                    .clicked()
                {
                    if let Some(doc) = &self.document {
                        let p = doc.current_page.saturating_add(1);
                        self.set_page(p);
                    }
                }

                ui.separator();

                if ui
                    .selectable_label(self.fit_mode == FitMode::Width, "Fit width")
                    .clicked()
                {
                    self.fit_mode = FitMode::Width;
                }
                if ui
                    .selectable_label(self.fit_mode == FitMode::Page, "Fit page")
                    .clicked()
                {
                    self.fit_mode = FitMode::Page;
                }

                ui.separator();

                if ui
                    .add_enabled(has_doc, egui::Button::new("−"))
                    .on_hover_text("Zoom out")
                    .clicked()
                {
                    self.zoom = (self.zoom / 1.1).max(0.1);
                    self.fit_mode = FitMode::Manual;
                }

                let zoom_text = match self.fit_mode {
                    FitMode::Manual => format!("{:.0}%", self.zoom * 100.0),
                    FitMode::Width => "Fit width".to_owned(),
                    FitMode::Page => "Fit page".to_owned(),
                };
                ui.label(zoom_text);

                if ui
                    .add_enabled(has_doc, egui::Button::new("+"))
                    .on_hover_text("Zoom in")
                    .clicked()
                {
                    self.zoom = (self.zoom * 1.1).min(8.0);
                    self.fit_mode = FitMode::Manual;
                }

                self.show_edit_toolbar(ui);
            });
        });

        egui::Panel::bottom("status").show(ui, |ui| {
            ui.label(&self.status);
        });

        self.show_thumbnail_panel(ui);

        egui::CentralPanel::default().show(ui, |ui| {
            let available = ui.available_size();
            if self.document.is_none() {
                ui.centered_and_justified(|ui| {
                    ui.label("Open a PDF file (Open… or Ctrl/Cmd+O), or pass a path as the first argument.");
                });
                return;
            }

            self.ensure_texture(
                &ctx,
                (available.x - 20.0).max(100.0),
                (available.y - 20.0).max(100.0),
            );

            let tex = self
                .document
                .as_ref()
                .and_then(|d| d.texture.as_ref())
                .cloned();
            if let Some(texture) = tex {
                let size = texture.resolution_vec2();
                let ppp = ctx.pixels_per_point();
                let display_size = Vec2::new(size.x / ppp, size.y / ppp);
                let mut scroll_area = egui::ScrollArea::both()
                    .id_salt("pdf_viewer_page")
                    .auto_shrink([false, false]);
                if let Some(offset) = self.pending_page_scroll.take() {
                    scroll_area = scroll_area.vertical_scroll_offset(offset);
                }
                let scroll = scroll_area.show(ui, |ui| {
                    let desired = Vec2::new(
                        display_size.x.max(available.x - 20.0),
                        display_size.y.max(available.y - 20.0),
                    );
                    let (rect, response) = ui.allocate_exact_size(desired, egui::Sense::hover());
                    let image_rect = egui::Rect::from_min_size(
                        rect.min
                            + Vec2::new(
                                ((rect.width() - display_size.x) / 2.0).max(0.0),
                                0.0,
                            ),
                        display_size,
                    );
                    ui.painter().image(
                        texture.id(),
                        image_rect,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        egui::Color32::WHITE,
                    );
                    response
                });

                let wheel_delta = ctx.input(|i| i.smooth_scroll_delta.y);
                let command_held = ctx.input(|i| i.modifiers.command);
                let can_change_page = self
                    .last_wheel_page_change
                    .is_none_or(|last| last.elapsed() >= WHEEL_PAGE_CHANGE_COOLDOWN);
                if can_change_page && wheel_delta != 0.0 && !command_held && scroll.inner.hovered() {
                    let max_offset = scroll.content_size.y - scroll.inner_rect.height();
                    let at_top = scroll.state.clamped_offset().y <= 0.5;
                    let at_bottom = scroll.state.clamped_offset().y >= max_offset - 0.5;
                    if let Some(doc) = &self.document {
                        let current_page = doc.current_page;
                        let page_count = doc.page_count;
                        if wheel_delta < 0.0 && at_bottom {
                            let next_page = current_page.saturating_add(1);
                            if next_page < page_count {
                                self.set_page(next_page);
                                self.pending_page_scroll = Some(0.0);
                                self.last_wheel_page_change = Some(Instant::now());
                            }
                        } else if wheel_delta > 0.0 && at_top {
                            let previous_page = current_page.saturating_sub(1);
                            if previous_page != current_page {
                                self.set_page(previous_page);
                                self.pending_page_scroll = Some(SCROLL_TO_BOTTOM_OFFSET);
                                self.last_wheel_page_change = Some(Instant::now());
                            }
                        }
                    }
                }
            } else {
                ui.centered_and_justified(|ui| {
                    ui.spinner();
                });
            }
        });

        if self.show_about {
            let mut ok_clicked = false;
            egui::Window::new("About")
                .open(&mut self.show_about)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(&ctx, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.heading("PDF Viewer");
                        ui.label(env!("CARGO_PKG_DESCRIPTION"));
                        ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                        ui.add_space(8.0);
                        ui.label("App is written by OpenCode and Claude, driven by Piotr");
                        ui.add_space(12.0);
                    });
                    if ui.button("OK").clicked() {
                        ok_clicked = true;
                    }
                });
            if ok_clicked {
                self.show_about = false;
            }
        }

        if self.show_settings {
            let mut limit = self.recent_files_limit;
            let mut remember_last_folder = self.remember_last_folder;
            let mut close_clicked = false;
            egui::Window::new("Settings")
                .open(&mut self.show_settings)
                .collapsible(false)
                .resizable(false)
                .default_size([420.0, 250.0])
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(&ctx, |ui| {
                    ui.heading("Recent files");
                    ui.add_space(8.0);
                    ui.label("Number of recent files to remember:");
                    ui.add(egui::Slider::new(&mut limit, 0..=MAX_RECENT_FILES_LIMIT));
                    ui.label("Set to 0 to disable the recent files list.");
                    ui.add_space(12.0);
                    ui.separator();
                    ui.heading("File dialog");
                    ui.add_space(8.0);
                    ui.checkbox(&mut remember_last_folder, "Remember last opened folder");
                    ui.label("Start each file dialog in the folder of the last file you opened.");
                    ui.add_space(12.0);
                    ui.separator();
                    if ui.button("Close").clicked() {
                        close_clicked = true;
                    }
                });
            if limit != self.recent_files_limit {
                self.set_recent_files_limit(limit);
            }
            if remember_last_folder != self.remember_last_folder {
                self.set_remember_last_folder(remember_last_folder);
            }
            if close_clicked {
                self.show_settings = false;
            }
        }

        self.show_print_dialog(&ctx);

        self.show_license_windows(&ctx);

        self.show_edit_dialogs(&ctx);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        storage.set_string(RECENT_FILES_KEY, encode_recent_files(&self.recent_files));
        storage.set_string(RECENT_FILES_LIMIT_KEY, self.recent_files_limit.to_string());
        storage.set_string(
            REMEMBER_LAST_FOLDER_KEY,
            self.remember_last_folder.to_string(),
        );
        storage.set_string(
            LAST_OPENED_FOLDER_KEY,
            self.last_opened_folder
                .as_ref()
                .map(|folder| encode_os_string(folder.as_os_str()))
                .unwrap_or_default(),
        );
    }
}

fn parse_page_range(input: &str, page_count: u16) -> Result<String, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("Enter a page range, e.g. 1-3,5".to_owned());
    }
    let mut normalized = Vec::new();
    for part in input.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (start, end) = match part.split_once('-') {
            Some((start, end)) => (start.trim(), end.trim()),
            None => (part, part),
        };
        let start: u16 = start
            .parse()
            .map_err(|_| format!("Invalid page range: {part}"))?;
        let end: u16 = end
            .parse()
            .map_err(|_| format!("Invalid page range: {part}"))?;
        if start == 0 || start > end || end > page_count {
            return Err(format!(
                "Invalid page range: {part} (document has {page_count} pages)"
            ));
        }
        if start == end {
            normalized.push(start.to_string());
        } else {
            normalized.push(format!("{start}-{end}"));
        }
    }
    if normalized.is_empty() {
        return Err("Enter a page range, e.g. 1-3,5".to_owned());
    }
    Ok(normalized.join(","))
}

#[cfg(unix)]
fn list_printers() -> (Vec<String>, Option<String>) {
    let output = Command::new("lpstat").arg("-a").output();
    let Ok(output) = output else {
        return (Vec::new(), None);
    };
    if !output.status.success() {
        return (Vec::new(), None);
    }
    let printers = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .map(str::to_owned)
        .collect();
    let default = Command::new("lpstat")
        .arg("-d")
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| {
            let text = String::from_utf8_lossy(&output.stdout).into_owned();
            text.split_once(':')
                .map(|(_, name)| name.trim().to_owned())
                .filter(|name| !name.is_empty())
        });
    (printers, default)
}

#[cfg(unix)]
fn submit_print(printer: Option<&str>, copies: u32, bytes: &[u8]) -> Result<(), String> {
    let dir = std::env::temp_dir();
    let path = dir.join(format!("pdf-viewer-print-{}.pdf", std::process::id()));
    std::fs::write(&path, bytes)
        .map_err(|e| format!("Failed to write temporary file {}: {e}", path.display()))?;
    let mut command = Command::new("lp");
    command.arg(&path).arg("-n").arg(copies.to_string());
    if let Some(printer) = printer {
        command.arg("-d").arg(printer);
    }
    let output = command.output();
    let _ = std::fs::remove_file(&path);
    let output = output.map_err(|e| format!("Failed to run lp: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(format!("lp failed: {}", stderr.trim()))
    }
}

#[cfg(windows)]
fn list_printers() -> (Vec<String>, Option<String>) {
    let script = "Get-CimInstance Win32_Printer | ForEach-Object { \
                  if ($_.Default) { \"*$($_.Name)\" } else { $_.Name } }";
    let output = Command::new("powershell")
        .args(["-NoProfile", "-Command", script])
        .output();
    let Ok(output) = output else {
        return (Vec::new(), None);
    };
    if !output.status.success() {
        return (Vec::new(), None);
    }
    let mut printers = Vec::new();
    let mut default = None;
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix('*') {
            default = Some(name.to_owned());
            printers.push(name.to_owned());
        } else if !line.is_empty() {
            printers.push(line.to_owned());
        }
    }
    (printers, default)
}

#[cfg(windows)]
fn submit_print(printer: Option<&str>, copies: u32, bytes: &[u8]) -> Result<(), String> {
    let dir = std::env::temp_dir();
    let path = dir.join(format!("pdf-viewer-print-{}.pdf", std::process::id()));
    std::fs::write(&path, bytes)
        .map_err(|e| format!("Failed to write temporary file {}: {e}", path.display()))?;

    let mut commands = Vec::new();
    for _ in 0..copies.max(1) {
        commands.push(format!(
            "Start-Process -Wait -FilePath '{}' -Verb Print{}{}",
            path.display(),
            printer
                .map(|printer| format!("To -ArgumentList '{}'", printer.replace('\'', "''")))
                .unwrap_or_default(),
            ""
        ));
    }
    let output = Command::new("powershell")
        .args(["-NoProfile", "-Command", &commands.join("; ")])
        .output();
    let _ = std::fs::remove_file(&path);
    let output = output.map_err(|e| format!("Failed to run PowerShell: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(format!("Printing failed: {}", stderr.trim()))
    }
}

#[cfg(not(any(unix, windows)))]
fn list_printers() -> (Vec<String>, Option<String>) {
    (Vec::new(), None)
}

#[cfg(not(any(unix, windows)))]
fn submit_print(_printer: Option<&str>, _copies: u32, _bytes: &[u8]) -> Result<(), String> {
    Err("Printing is not supported on this platform.".to_owned())
}

fn thumbnail_size(aspect: f32) -> Vec2 {
    let aspect = if aspect.is_finite() && aspect > 0.0 {
        aspect
    } else {
        DEFAULT_THUMBNAIL_ASPECT
    };
    let mut size = Vec2::new(THUMBNAIL_WIDTH, THUMBNAIL_WIDTH / aspect);
    if size.y > THUMBNAIL_MAX_HEIGHT {
        size = Vec2::new(THUMBNAIL_MAX_HEIGHT * aspect, THUMBNAIL_MAX_HEIGHT);
    }
    size
}

fn thumbnail_row_height(aspect: f32) -> f32 {
    thumbnail_size(aspect).y + THUMBNAIL_LABEL_SPACE + THUMBNAIL_GAP * 2.0
}

#[allow(clippy::too_many_arguments)]
fn render_page_image(
    pdfium: &Pdfium,
    bytes: &[u8],
    page_index: u16,
    fit_mode: FitMode,
    zoom: f32,
    available_width: f32,
    available_height: f32,
    ppp: f32,
) -> Result<ColorImage, String> {
    let pdf = pdfium
        .load_pdf_from_byte_slice(bytes, None)
        .map_err(|e| format!("PDF error: {e}"))?;
    let page = pdf
        .pages()
        .get(page_index)
        .map_err(|e| format!("Page error: {e}"))?;

    let page_width_pts = page.width().value;
    let page_height_pts = page.height().value;

    let (render_width_px, render_height_px) = match fit_mode {
        FitMode::Width => {
            let w = (available_width.max(100.0) * ppp) as i32;
            let scale = w as f32 / page_width_pts;
            let h = (page_height_pts * scale).max(1.0) as i32;
            (w, h)
        }
        FitMode::Page => {
            let aw = available_width.max(100.0) * ppp;
            let ah = available_height.max(100.0) * ppp;
            let scale = (aw / page_width_pts).min(ah / page_height_pts);
            (
                (page_width_pts * scale).max(1.0) as i32,
                (page_height_pts * scale).max(1.0) as i32,
            )
        }
        FitMode::Manual => {
            let scale = zoom * (96.0 / 72.0) * ppp;
            (
                (page_width_pts * scale).max(1.0) as i32,
                (page_height_pts * scale).max(1.0) as i32,
            )
        }
    };

    let render_config = PdfRenderConfig::new()
        .set_target_width(render_width_px)
        .set_target_height(render_height_px)
        .render_form_data(true);

    let bitmap = page
        .render_with_config(&render_config)
        .map_err(|e| format!("Render error: {e}"))?;

    let image = bitmap.as_image();
    let rgba = image.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let pixels = rgba.into_raw();
    Ok(ColorImage::from_rgba_unmultiplied(size, &pixels))
}

fn load_pdfium() -> (Pdfium, String) {
    if let Ok(path) = std::env::var("PDFIUM_DYNAMIC_LIB_PATH") {
        let p = PathBuf::from(&path);
        let bind_result = if p.is_file() {
            Pdfium::bind_to_library(&p)
        } else {
            Pdfium::bind_to_library(Pdfium::pdfium_platform_library_name_at_path(&p))
        };
        match bind_result {
            Ok(bindings) => {
                return (
                    Pdfium::new(bindings),
                    format!("Using Pdfium from PDFIUM_DYNAMIC_LIB_PATH={path}"),
                );
            }
            Err(e) => {
                panic!("PDFIUM_DYNAMIC_LIB_PATH was set but could not be loaded: {e}");
            }
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let name = Pdfium::pdfium_platform_library_name_at_path(dir);
            if let Ok(bindings) = Pdfium::bind_to_library(&name) {
                return (
                    Pdfium::new(bindings),
                    format!("Using Pdfium next to executable ({})", name.display()),
                );
            }
        }
    }

    let local = Pdfium::pdfium_platform_library_name_at_path("./");
    if let Ok(bindings) = Pdfium::bind_to_library(&local) {
        return (
            Pdfium::new(bindings),
            format!("Using Pdfium from current directory ({})", local.display()),
        );
    }

    match Pdfium::bind_to_system_library() {
        Ok(bindings) => (Pdfium::new(bindings), "Using system Pdfium library".to_owned()),
        Err(e) => panic!(
            "Could not load Pdfium.\n{e}\n\nPlace the Pdfium dynamic library next to the executable, in the current directory,\nor set PDFIUM_DYNAMIC_LIB_PATH to its location.\nSee README.md for platform-specific instructions."
        ),
    }
}

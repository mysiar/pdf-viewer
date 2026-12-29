//! Edit mode: page selection, page edits, undo/redo and saving.
//!
//! Edits only touch the in-memory copy of the PDF (`PdfDocumentState::bytes`).
//! Nothing is written to disk until the user saves.

use super::*;
use std::io::Write;

/// Older undo steps are dropped beyond this, but one step is always kept.
const MAX_HISTORY_BYTES: usize = 512 * 1024 * 1024;
const DRAG_SCROLL_MARGIN: f32 = 40.0;
const DRAG_SCROLL_SPEED: f32 = 700.0;

#[derive(Clone)]
pub(crate) enum InsertSource {
    Pdf(PathBuf),
    Images(Vec<PathBuf>),
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum InsertPosition {
    Start,
    AfterSelection,
    End,
}

pub(crate) enum EditDialog {
    ConfirmDelete(Vec<u16>),
    Insert(InsertSource, InsertPosition),
    Save,
    UnsavedChanges,
}

/// What to do once unsaved changes have been saved or discarded.
pub(crate) enum PendingAction {
    Open(PathBuf),
    NewFromImages(Vec<PathBuf>),
    Exit,
}

#[derive(Default)]
pub(crate) struct EditState {
    pub(crate) enabled: bool,
    pub(crate) dialog: Option<EditDialog>,
    pending: Option<PendingAction>,
    error: Option<String>,
    allow_close: bool,
    /// The selected previews are being dragged to a new place.
    dragging: bool,
}

/// A state of the document that undo or redo can return to.
struct Snapshot {
    bytes: Vec<u8>,
    page_aspects: Vec<f32>,
    thumbnails: Vec<ThumbnailState>,
    selection: BTreeSet<u16>,
    current_page: u16,
    revision: u64,
}

pub(crate) struct History {
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// Identifies the current state of the document.
    revision: u64,
    last_revision: u64,
    /// The state that is on disk, if any.
    saved_revision: Option<u64>,
}

impl History {
    pub(crate) fn new(saved: bool) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            revision: 0,
            last_revision: 0,
            saved_revision: saved.then_some(0),
        }
    }

    fn is_dirty(&self) -> bool {
        self.saved_revision != Some(self.revision)
    }

    fn record(&mut self, before: Snapshot) {
        self.redo.clear();
        self.undo.push(before);
        self.last_revision += 1;
        self.revision = self.last_revision;
        self.trim(MAX_HISTORY_BYTES);
    }

    fn trim(&mut self, max_bytes: usize) {
        let mut total: usize = self.undo.iter().map(|step| step.bytes.len()).sum();
        let mut dropped = 0;
        while total > max_bytes && dropped + 1 < self.undo.len() {
            total -= self.undo[dropped].bytes.len();
            dropped += 1;
        }
        self.undo.drain(..dropped);
    }
}

impl PdfDocumentState {
    /// Swaps in another state and returns the one it replaces.
    fn swap_state(&mut self, new: Snapshot) -> Snapshot {
        self.page_count = new.page_aspects.len() as u16;
        self.rendered_page = None;
        self.selection_anchor = new.current_page;
        Snapshot {
            bytes: std::mem::replace(&mut self.bytes, new.bytes),
            page_aspects: std::mem::replace(&mut self.page_aspects, new.page_aspects),
            thumbnails: std::mem::replace(&mut self.thumbnails, new.thumbnails),
            selection: std::mem::replace(&mut self.selection, new.selection),
            current_page: std::mem::replace(&mut self.current_page, new.current_page),
            revision: std::mem::replace(&mut self.history.revision, new.revision),
        }
    }

    fn selected_pages(&self) -> Vec<u16> {
        self.selection.iter().copied().collect()
    }

    /// The index right after the last selected page.
    fn after_selection(&self) -> u16 {
        self.selection
            .last()
            .map_or(self.page_count, |&page| page + 1)
    }
}

impl PdfViewerApp {
    pub(crate) fn has_unsaved_changes(&self) -> bool {
        self.document
            .as_ref()
            .is_some_and(|doc| doc.history.is_dirty())
    }

    pub(crate) fn can_delete_pages(&self) -> bool {
        self.edit.enabled
            && self
                .document
                .as_ref()
                .is_some_and(|doc| doc.selection.len() < usize::from(doc.page_count))
    }

    pub(crate) fn delete_label(&self) -> String {
        match self.document.as_ref().map_or(0, |doc| doc.selection.len()) {
            0 | 1 => "Delete page".to_owned(),
            count => format!("Delete {count} pages"),
        }
    }

    /// Shows the clicked page. In edit mode Shift selects a range and
    /// Ctrl/Cmd adds or removes single pages.
    pub(crate) fn click_thumbnail(&mut self, page: u16, modifiers: egui::Modifiers) {
        if !self.edit.enabled || !(modifiers.shift || modifiers.command) {
            self.set_page(page);
            return;
        }
        let Some(doc) = self.document.as_mut() else {
            return;
        };
        if page >= doc.page_count {
            return;
        }
        if modifiers.shift {
            let anchor = doc.selection_anchor;
            if !modifiers.command {
                doc.selection.clear();
            }
            doc.selection.extend(anchor.min(page)..=anchor.max(page));
            doc.current_page = page;
        } else {
            doc.selection_anchor = page;
            if !doc.selection.remove(&page) {
                doc.selection.insert(page);
                doc.current_page = page;
            } else if doc.selection.is_empty() {
                // Something always stays selected.
                doc.selection.insert(page);
            } else if doc.current_page == page {
                // Show the nearest page that is still selected.
                if let Some(&nearest) = doc.selection.iter().min_by_key(|p| p.abs_diff(page)) {
                    doc.current_page = nearest;
                }
            }
        }
        // Unlike `set_page`, leave the preview list where it is, so it does
        // not jump between clicks.
        self.page_input = (doc.current_page + 1).to_string();
    }

    pub(crate) fn clear_multi_selection(&mut self) {
        if let Some(doc) = self.document.as_mut() {
            doc.selection = BTreeSet::from([doc.current_page]);
            doc.selection_anchor = doc.current_page;
        }
    }

    pub(crate) fn can_undo(&self) -> bool {
        self.document
            .as_ref()
            .is_some_and(|doc| !doc.history.undo.is_empty())
    }

    pub(crate) fn can_redo(&self) -> bool {
        self.document
            .as_ref()
            .is_some_and(|doc| !doc.history.redo.is_empty())
    }

    fn show_edit_dialog(&mut self, dialog: EditDialog) {
        self.edit.error = None;
        self.edit.dialog = Some(dialog);
    }

    pub(crate) fn request_delete_pages(&mut self) {
        if !self.can_delete_pages() {
            return;
        }
        if let Some(doc) = self.document.as_ref() {
            let pages = doc.selected_pages();
            self.show_edit_dialog(EditDialog::ConfirmDelete(pages));
        }
    }

    pub(crate) fn request_save(&mut self) {
        if self.has_unsaved_changes() {
            self.show_edit_dialog(EditDialog::Save);
        }
    }

    /// Opens `path`, asking first if that would lose unsaved changes.
    pub(crate) fn request_open(&mut self, path: PathBuf) {
        if self.has_unsaved_changes() {
            self.edit.pending = Some(PendingAction::Open(path));
            self.show_edit_dialog(EditDialog::UnsavedChanges);
        } else {
            self.open_path(&path);
        }
    }

    /// Holds back a window close while there are unsaved changes.
    pub(crate) fn guard_close(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested())
            && self.has_unsaved_changes()
            && !self.edit.allow_close
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.edit.pending = Some(PendingAction::Exit);
            self.show_edit_dialog(EditDialog::UnsavedChanges);
        }
    }

    fn run_pending_action(&mut self, ctx: &egui::Context) {
        match self.edit.pending.take() {
            Some(PendingAction::Open(path)) => self.open_path(&path),
            Some(PendingAction::NewFromImages(images)) => self.new_from_images(&images),
            Some(PendingAction::Exit) => {
                self.edit.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            None => {}
        }
    }

    /// Makes an edited PDF the current state and records an undo step.
    ///
    /// `kept_previews` has one entry per page of the new PDF: the old page whose
    /// preview is still right, or `None` if it has to be rendered.
    fn apply_edit(
        &mut self,
        bytes: Vec<u8>,
        kept_previews: &[Option<u16>],
        selection: BTreeSet<u16>,
        current_page: u16,
    ) -> Result<(), String> {
        let page_aspects =
            pdf_ops::page_aspects(&self.pdfium, &bytes).map_err(|e| format!("PDF error: {e}"))?;
        // Pdfium does not report every failure, so check the result.
        if page_aspects.len() != kept_previews.len() {
            return Err("Pdfium could not edit the document.".to_owned());
        }
        let Some(doc) = self.document.as_mut() else {
            return Err("No document is open.".to_owned());
        };
        let thumbnails = kept_previews
            .iter()
            .map(|old| {
                old.and_then(|page| doc.thumbnails.get(usize::from(page)).cloned())
                    .unwrap_or_default()
            })
            .collect();
        let before = doc.swap_state(Snapshot {
            bytes,
            page_aspects,
            thumbnails,
            selection,
            current_page,
            revision: 0,
        });
        doc.history.record(before);
        self.after_state_change();
        Ok(())
    }

    fn after_state_change(&mut self) {
        self.pending_page_scroll = Some(0.0);
        if !self.edit.enabled {
            self.clear_multi_selection();
        }
        if let Some(doc) = self.document.as_ref() {
            self.page_input = (doc.current_page + 1).to_string();
        }
    }

    pub(crate) fn undo(&mut self) {
        if let Some(doc) = self.document.as_mut() {
            if let Some(step) = doc.history.undo.pop() {
                let replaced = doc.swap_state(step);
                doc.history.redo.push(replaced);
                self.after_state_change();
                self.scroll_previews_to_current_page();
            }
        }
    }

    pub(crate) fn redo(&mut self) {
        if let Some(doc) = self.document.as_mut() {
            if let Some(step) = doc.history.redo.pop() {
                let replaced = doc.swap_state(step);
                doc.history.undo.push(replaced);
                self.after_state_change();
                self.scroll_previews_to_current_page();
            }
        }
    }

    fn delete_pages(&mut self, pages: &[u16]) -> Result<(), String> {
        let doc = self.document.as_ref().ok_or("No document is open.")?;
        let bytes = pdf_ops::delete_pages(&self.pdfium, &doc.bytes, pages)?;
        let kept: Vec<_> = (0..doc.page_count)
            .filter(|page| !pages.contains(page))
            .map(Some)
            .collect();
        let first = pages.first().copied().unwrap_or(0);
        let current = first.min((kept.len() as u16).saturating_sub(1));
        self.apply_edit(bytes, &kept, BTreeSet::from([current]), current)?;
        self.scroll_previews_to_current_page();
        Ok(())
    }

    fn rotate_selection(&mut self, clockwise: bool) -> Result<(), String> {
        let doc = self.document.as_ref().ok_or("No document is open.")?;
        let pages = doc.selected_pages();
        let bytes = pdf_ops::rotate_pages(&self.pdfium, &doc.bytes, &pages, clockwise)?;
        let kept: Vec<_> = (0..doc.page_count)
            .map(|page| (!doc.selection.contains(&page)).then_some(page))
            .collect();
        let (selection, current) = (doc.selection.clone(), doc.current_page);
        self.apply_edit(bytes, &kept, selection, current)
    }

    /// Applies an edit that added pages before page `at`, and selects them.
    fn apply_insertion(&mut self, bytes: Vec<u8>, at: u16) -> Result<(), String> {
        let doc = self.document.as_ref().ok_or("No document is open.")?;
        let new_count = pdf_ops::page_aspects(&self.pdfium, &bytes)
            .map_err(|e| format!("PDF error: {e}"))?
            .len();
        let added = new_count.saturating_sub(usize::from(doc.page_count));
        if added == 0 {
            return Err("No pages were added.".to_owned());
        }
        let kept: Vec<_> = (0..at)
            .map(Some)
            .chain(std::iter::repeat_n(None, added))
            .chain((at..doc.page_count).map(Some))
            .collect();
        let selection = (at..at + added as u16).collect();
        self.apply_edit(bytes, &kept, selection, at)?;
        self.scroll_previews_to_current_page();
        Ok(())
    }

    fn duplicate_selection(&mut self) -> Result<(), String> {
        let doc = self.document.as_ref().ok_or("No document is open.")?;
        let at = doc.after_selection();
        let bytes = pdf_ops::duplicate_pages(&self.pdfium, &doc.bytes, &doc.selected_pages(), at)?;
        self.apply_insertion(bytes, at)
    }

    fn insert_blank_page(&mut self) -> Result<(), String> {
        let doc = self.document.as_ref().ok_or("No document is open.")?;
        let at = doc.after_selection();
        let bytes = pdf_ops::insert_blank_page(&self.pdfium, &doc.bytes, at - 1, at)?;
        self.apply_insertion(bytes, at)
    }

    fn insert(&mut self, source: &InsertSource, position: InsertPosition) -> Result<(), String> {
        let doc = self.document.as_ref().ok_or("No document is open.")?;
        let at = match position {
            InsertPosition::Start => 0,
            InsertPosition::AfterSelection => doc.after_selection(),
            InsertPosition::End => doc.page_count,
        };
        let bytes = match source {
            InsertSource::Pdf(path) => {
                let inserted = std::fs::read(path)
                    .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
                pdf_ops::insert_pdf(&self.pdfium, &doc.bytes, &inserted, at)?
            }
            InsertSource::Images(images) => {
                pdf_ops::insert_images(&self.pdfium, &doc.bytes, images, at)?
            }
        };
        self.apply_insertion(bytes, at)
    }

    /// Moves the selected pages to the gap before page `gap`.
    fn move_selection(&mut self, gap: u16) -> Result<(), String> {
        let doc = self.document.as_ref().ok_or("No document is open.")?;
        let (order, to) = moved_order(doc.page_count, &doc.selection, gap);
        if order.is_sorted() {
            return Ok(());
        }
        let pages = doc.selected_pages();
        let bytes = pdf_ops::move_pages(&self.pdfium, &doc.bytes, &pages, to)?;
        let current = order
            .iter()
            .position(|&page| page == doc.current_page)
            .unwrap_or(0) as u16;
        let kept: Vec<_> = order.into_iter().map(Some).collect();
        let selection = (to..to + pages.len() as u16).collect();
        self.apply_edit(bytes, &kept, selection, current)
    }

    /// Runs an edit that has no dialog to show an error in.
    fn run_edit(&mut self, edit: impl FnOnce(&mut Self) -> Result<(), String>) {
        if let Err(error) = edit(self) {
            self.status = error;
        }
    }

    fn file_dialog(&self) -> rfd::FileDialog {
        let folder = self
            .document
            .as_ref()
            .and_then(|doc| doc.path.as_deref())
            .and_then(Path::parent)
            .or(self.last_opened_folder.as_deref())
            .filter(|folder| folder.is_dir());
        match folder {
            Some(folder) => rfd::FileDialog::new().set_directory(folder),
            None => rfd::FileDialog::new(),
        }
    }

    fn pick_images(&self) -> Option<Vec<PathBuf>> {
        self.file_dialog()
            .add_filter("Images", &["jpg", "jpeg", "png", "JPG", "JPEG", "PNG"])
            .pick_files()
            .filter(|images| !images.is_empty())
    }

    fn request_insert_pdf(&mut self) {
        let dialog = self.file_dialog().add_filter("PDF", &["pdf"]);
        if let Some(path) = dialog.pick_file() {
            let source = InsertSource::Pdf(path);
            self.show_edit_dialog(EditDialog::Insert(source, InsertPosition::AfterSelection));
        }
    }

    fn request_insert_images(&mut self) {
        if let Some(images) = self.pick_images() {
            let source = InsertSource::Images(images);
            self.show_edit_dialog(EditDialog::Insert(source, InsertPosition::AfterSelection));
        }
    }

    pub(crate) fn request_new_from_images(&mut self) {
        let Some(images) = self.pick_images() else {
            return;
        };
        if self.has_unsaved_changes() {
            self.edit.pending = Some(PendingAction::NewFromImages(images));
            self.show_edit_dialog(EditDialog::UnsavedChanges);
        } else {
            self.new_from_images(&images);
        }
    }

    fn new_from_images(&mut self, images: &[PathBuf]) {
        let result = pdf_ops::pdf_from_images(&self.pdfium, images).and_then(|bytes| {
            let aspects = pdf_ops::page_aspects(&self.pdfium, &bytes)
                .map_err(|e| format!("PDF error: {e}"))?;
            Ok((bytes, aspects))
        });
        match result {
            Ok((bytes, aspects)) => {
                self.show_document(None, "Untitled.pdf".to_owned(), bytes, aspects);
            }
            Err(error) => self.status = error,
        }
    }

    /// Saves the selected pages as a separate PDF. The open document is unchanged.
    fn extract_selection(&mut self) -> Result<(), String> {
        let Some(path) = self.pick_save_path("pages")? else {
            return Ok(());
        };
        self.extract_selection_to(&path)
    }

    fn extract_selection_to(&mut self, path: &Path) -> Result<(), String> {
        let doc = self.document.as_ref().ok_or("No document is open.")?;
        if doc
            .path
            .as_deref()
            .is_some_and(|own| is_same_file(own, path))
        {
            return Err("Extract the pages to a different file than the open one.".to_owned());
        }
        let pages = doc.selected_pages();
        let bytes = pdf_ops::extract_pages(
            &self.pdfium,
            &doc.bytes,
            &pdf_ops::format_page_ranges(&pages),
        )?;
        write_file_atomically(path, &bytes)
            .map_err(|e| format!("Could not save {}: {e}", path.display()))?;
        self.status = format!("Extracted {} page(s) to {}", pages.len(), path.display());
        self.add_recent_file(path);
        Ok(())
    }

    /// Buttons for editing pages, used by both the Edit menu and the toolbar.
    fn show_page_actions(&mut self, ui: &mut egui::Ui) {
        if ui
            .add_enabled(
                self.can_delete_pages(),
                egui::Button::new(self.delete_label()),
            )
            .on_hover_text(
                "Delete the selected pages (Delete). \
                 Ctrl/Cmd+click or Shift+click previews to select more.",
            )
            .on_disabled_hover_text("A PDF must keep at least one page")
            .clicked()
        {
            self.request_delete_pages();
        }
        if ui.button("Rotate left").clicked() {
            self.run_edit(|app| app.rotate_selection(false));
        }
        if ui.button("Rotate right").clicked() {
            self.run_edit(|app| app.rotate_selection(true));
        }
        if ui
            .button("Duplicate")
            .on_hover_text("Insert copies after the selected pages")
            .clicked()
        {
            self.run_edit(Self::duplicate_selection);
        }
        ui.menu_button("Insert", |ui| {
            if ui.button("PDF…").clicked() {
                self.request_insert_pdf();
            }
            if ui.button("Images…").clicked() {
                self.request_insert_images();
            }
            if ui.button("Blank page").clicked() {
                self.run_edit(Self::insert_blank_page);
            }
        });
        if ui
            .button("Extract…")
            .on_hover_text("Save the selected pages as a separate PDF")
            .clicked()
        {
            self.run_edit(Self::extract_selection);
        }
    }

    fn show_undo_redo(&mut self, ui: &mut egui::Ui) {
        if ui
            .add_enabled(self.can_undo(), egui::Button::new("Undo"))
            .on_hover_text("Ctrl/Cmd+Z")
            .clicked()
        {
            self.undo();
        }
        if ui
            .add_enabled(self.can_redo(), egui::Button::new("Redo"))
            .on_hover_text("Ctrl/Cmd+Shift+Z or Ctrl/Cmd+Y")
            .clicked()
        {
            self.redo();
        }
    }

    pub(crate) fn show_edit_menu(&mut self, ui: &mut egui::Ui) {
        if ui.checkbox(&mut self.edit.enabled, "Edit mode").clicked() {
            self.clear_multi_selection();
            self.edit.dragging = false;
        }
        ui.separator();
        self.show_undo_redo(ui);
        ui.separator();
        ui.add_enabled_ui(self.edit.enabled && self.document.is_some(), |ui| {
            self.show_page_actions(ui);
        });
    }

    pub(crate) fn show_edit_toolbar(&mut self, ui: &mut egui::Ui) {
        if self.edit.enabled && self.document.is_some() {
            ui.separator();
            self.show_page_actions(ui);
            ui.separator();
            self.show_undo_redo(ui);
        }
        if self.edit.enabled || self.has_unsaved_changes() {
            if ui
                .add_enabled(self.has_unsaved_changes(), egui::Button::new("Save…"))
                .on_hover_text("Overwrite or save as a new file (Ctrl/Cmd+S)")
                .clicked()
            {
                self.request_save();
            }
            if self.has_unsaved_changes() {
                ui.label("Unsaved changes");
            }
        }
    }

    /// Starts dragging the selection, or just `page` if it is not selected.
    pub(crate) fn start_page_drag(&mut self, page: u16) {
        let Some(doc) = self.document.as_mut() else {
            return;
        };
        if !doc.selection.contains(&page) {
            doc.selection = BTreeSet::from([page]);
            doc.selection_anchor = page;
            doc.current_page = page;
            self.page_input = (page + 1).to_string();
        }
        self.edit.dragging = true;
    }

    /// Shows where dragged pages would go and moves them there on release.
    /// `rows` holds the vertical extent of every preview, top to bottom.
    pub(crate) fn update_page_drag(&mut self, ui: &mut egui::Ui, rows: &[egui::Rangef]) {
        if !self.edit.dragging {
            return;
        }
        let (pointer, down, released, cancelled, dt) = ui.input(|i| {
            (
                i.pointer.interact_pos(),
                i.pointer.primary_down(),
                i.pointer.primary_released(),
                i.key_pressed(egui::Key::Escape),
                i.stable_dt.min(0.1),
            )
        });
        self.edit.dragging = down && !cancelled;
        let visible = ui.clip_rect();
        // Releasing outside the preview panel cancels the move.
        let Some(pointer) = pointer.filter(|pos| visible.x_range().contains(pos.x)) else {
            return;
        };
        if cancelled {
            return;
        }

        let gap = rows
            .iter()
            .take_while(|row| pointer.y > row.center())
            .count();
        if released {
            self.run_edit(|app| app.move_selection(gap as u16));
            return;
        }
        if !down {
            return;
        }

        let line_y = match gap.checked_sub(1).and_then(|above| rows.get(above)) {
            Some(above) => above.max,
            None => rows.first().map_or(visible.top(), |row| row.min),
        };
        let stroke = egui::Stroke::new(3.0, ui.visuals().warn_fg_color);
        ui.painter()
            .hline(visible.x_range().shrink(8.0), line_y, stroke);
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);

        let scroll = if pointer.y < visible.top() + DRAG_SCROLL_MARGIN {
            DRAG_SCROLL_SPEED * dt
        } else if pointer.y > visible.bottom() - DRAG_SCROLL_MARGIN {
            -DRAG_SCROLL_SPEED * dt
        } else {
            return;
        };
        ui.scroll_with_delta_animation(
            Vec2::new(0.0, scroll),
            egui::style::ScrollAnimation::none(),
        );
        ui.ctx().request_repaint();
    }

    fn save_to(&mut self, path: &Path) -> Result<(), String> {
        let Some(doc) = self.document.as_mut() else {
            return Err("No document is open.".to_owned());
        };
        write_file_atomically(path, &doc.bytes)
            .map_err(|e| format!("Could not save {}: {e}", path.display()))?;
        doc.path = Some(absolute_path(path));
        doc.name = file_display_name(path);
        doc.history.saved_revision = Some(doc.history.revision);
        self.status = format!("Saved {}", path.display());
        self.add_recent_file(path);
        self.note_opened_path(path);
        Ok(())
    }

    /// Asks where to save, suggesting the document name with `suffix`.
    /// Returns `Ok(None)` if the user cancelled the file dialog.
    fn pick_save_path(&self, suffix: &str) -> Result<Option<PathBuf>, String> {
        let doc = self.document.as_ref().ok_or("No document is open.")?;
        let stem = Path::new(&doc.name)
            .file_stem()
            .unwrap_or(OsStr::new("document"))
            .to_string_lossy();
        let suggestion = if doc.path.is_none() && suffix == "edited" {
            format!("{stem}.pdf")
        } else {
            format!("{stem}-{suffix}.pdf")
        };
        let Some(chosen) = self
            .file_dialog()
            .add_filter("PDF", &["pdf"])
            .set_file_name(suggestion)
            .save_file()
        else {
            return Ok(None);
        };
        let path = with_pdf_extension(&chosen);
        // The file dialog only confirmed overwriting the name the user typed.
        if path != chosen && path.exists() {
            return Err(format!("{} already exists.", path.display()));
        }
        Ok(Some(path))
    }

    /// Returns `Ok(false)` if the user cancelled the file dialog.
    fn save_as_new_file(&mut self) -> Result<bool, String> {
        match self.pick_save_path("edited")? {
            Some(path) => self.save_to(&path).map(|()| true),
            None => Ok(false),
        }
    }

    pub(crate) fn show_edit_dialogs(&mut self, ctx: &egui::Context) {
        match &self.edit.dialog {
            Some(EditDialog::ConfirmDelete(pages)) => {
                let pages = pages.clone();
                self.show_confirm_delete(ctx, &pages);
            }
            Some(EditDialog::Insert(source, position)) => {
                let (source, position) = (source.clone(), *position);
                self.show_insert_dialog(ctx, &source, position);
            }
            Some(EditDialog::Save) => self.show_save_dialog(ctx),
            Some(EditDialog::UnsavedChanges) => self.show_unsaved_changes(ctx),
            None => {}
        }
    }

    fn close_edit_dialog(&mut self) {
        self.edit.dialog = None;
        self.edit.error = None;
    }

    fn show_confirm_delete(&mut self, ctx: &egui::Context, pages: &[u16]) {
        let page_count = self.document.as_ref().map_or(0, |doc| doc.page_count);
        let message = match pages {
            [page] => format!("Delete page {} of {page_count}?", page + 1),
            _ => format!(
                "Delete {} of {page_count} pages? Selected: {}",
                pages.len(),
                pdf_ops::format_page_ranges(pages)
            ),
        };
        let choice = choice_dialog(
            ctx,
            "Delete pages",
            &message,
            "The file on disk does not change until you save.",
            self.edit.error.as_deref(),
            &["Delete", "Cancel"],
        );
        match choice {
            Some(0) => match self.delete_pages(pages) {
                Ok(()) => self.close_edit_dialog(),
                Err(error) => self.edit.error = Some(error),
            },
            Some(_) => self.close_edit_dialog(),
            None => {}
        }
    }

    fn show_insert_dialog(
        &mut self,
        ctx: &egui::Context,
        source: &InsertSource,
        mut position: InsertPosition,
    ) {
        let Some(after) = self.document.as_ref().map(|doc| doc.after_selection()) else {
            self.close_edit_dialog();
            return;
        };
        let message = match source {
            InsertSource::Pdf(path) => format!("Insert all pages of {}", file_display_name(path)),
            InsertSource::Images(images) if images.len() == 1 => {
                format!("Insert {} as a page", file_display_name(&images[0]))
            }
            InsertSource::Images(images) => format!("Insert {} images as pages", images.len()),
        };
        let choice = choice_dialog_with(
            ctx,
            "Insert pages",
            &message,
            "The file on disk does not change until you save.",
            self.edit.error.as_deref(),
            &["Insert", "Cancel"],
            |ui| {
                ui.radio_value(&mut position, InsertPosition::Start, "At the beginning");
                ui.radio_value(
                    &mut position,
                    InsertPosition::AfterSelection,
                    format!("After page {after}"),
                );
                ui.radio_value(&mut position, InsertPosition::End, "At the end");
            },
        );
        match choice {
            Some(0) => match self.insert(source, position) {
                Ok(()) => self.close_edit_dialog(),
                Err(error) => self.edit.error = Some(error),
            },
            Some(_) => self.close_edit_dialog(),
            None => self.edit.dialog = Some(EditDialog::Insert(source.clone(), position)),
        }
    }

    fn show_save_dialog(&mut self, ctx: &egui::Context) {
        let Some((name, path)) = self
            .document
            .as_ref()
            .map(|doc| (doc.name.clone(), doc.path.clone()))
        else {
            self.close_edit_dialog();
            return;
        };
        let choice = match &path {
            Some(_) => choice_dialog(
                ctx,
                "Save changes",
                &format!("Overwrite {name}, or save the edited PDF under a new name?"),
                "Overwriting replaces the original file.",
                self.edit.error.as_deref(),
                &["Overwrite", "Save as new file…", "Cancel"],
            ),
            // A new document has no file to overwrite.
            None => choice_dialog(
                ctx,
                "Save new PDF",
                &format!("{name} has not been saved yet."),
                "",
                self.edit.error.as_deref(),
                &["Save as new file…", "Cancel"],
            )
            .map(|choice| choice + 1),
        };
        let result = match (choice, &path) {
            (Some(0), Some(path)) => self.save_to(path).map(|()| true),
            (Some(1), _) => self.save_as_new_file(),
            (Some(_), _) => {
                self.edit.pending = None;
                self.close_edit_dialog();
                return;
            }
            (None, _) => return,
        };
        match result {
            Ok(true) => {
                self.close_edit_dialog();
                self.run_pending_action(ctx);
            }
            Ok(false) => {}
            Err(error) => self.edit.error = Some(error),
        }
    }

    fn show_unsaved_changes(&mut self, ctx: &egui::Context) {
        let name = self
            .document
            .as_ref()
            .map(|doc| doc.name.clone())
            .unwrap_or_default();
        let choice = choice_dialog(
            ctx,
            "Unsaved changes",
            &format!("{name} has unsaved changes."),
            "Discarding them cannot be undone.",
            None,
            &["Save…", "Discard changes", "Cancel"],
        );
        match choice {
            Some(0) => self.show_edit_dialog(EditDialog::Save),
            Some(1) => {
                self.close_edit_dialog();
                self.run_pending_action(ctx);
            }
            Some(_) => {
                self.edit.pending = None;
                self.close_edit_dialog();
            }
            None => {}
        }
    }
}

/// Returns the old page numbers in their new order after moving `selection` to
/// the gap before page `gap`, and the new index of the first moved page.
fn moved_order(page_count: u16, selection: &BTreeSet<u16>, gap: u16) -> (Vec<u16>, u16) {
    let is_kept = |page: &u16| !selection.contains(page);
    let mut order: Vec<u16> = (0..gap).filter(is_kept).collect();
    let to = order.len() as u16;
    order.extend(selection);
    order.extend((gap..page_count).filter(is_kept));
    (order, to)
}

fn is_same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn choice_dialog(
    ctx: &egui::Context,
    title: &str,
    message: &str,
    note: &str,
    error: Option<&str>,
    buttons: &[&str],
) -> Option<usize> {
    choice_dialog_with(ctx, title, message, note, error, buttons, |_| {})
}

/// Shows a modal and returns the index of the clicked button. The last button
/// is the cancel button, which Escape and clicking outside also trigger.
fn choice_dialog_with(
    ctx: &egui::Context,
    title: &str,
    message: &str,
    note: &str,
    error: Option<&str>,
    buttons: &[&str],
    content: impl FnOnce(&mut egui::Ui),
) -> Option<usize> {
    let mut choice = None;
    let response = egui::Modal::new(egui::Id::unique(("edit_dialog", title))).show(ctx, |ui| {
        ui.set_width(380.0);
        ui.heading(title);
        ui.add_space(8.0);
        ui.label(message);
        content(ui);
        ui.weak(note);
        if let Some(error) = error {
            ui.add_space(8.0);
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            for (index, label) in buttons.iter().enumerate() {
                if ui.button(*label).clicked() {
                    choice = Some(index);
                }
            }
        });
    });
    if choice.is_none() && response.should_close() {
        choice = buttons.len().checked_sub(1);
    }
    choice
}

fn with_pdf_extension(path: &Path) -> PathBuf {
    if path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
    {
        return path.to_path_buf();
    }
    let mut path = path.as_os_str().to_owned();
    path.push(".pdf");
    PathBuf::from(path)
}

/// Writes to a temporary file next to `path` and renames it into place, so a
/// failed save never leaves a damaged file behind.
fn write_file_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    // Replace the file a symlink points to, not the link itself.
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let permissions = std::fs::metadata(&target)
        .ok()
        .map(|metadata| metadata.permissions());
    if permissions.as_ref().is_some_and(|p| p.readonly()) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "the file is read-only",
        ));
    }

    let temp = target.with_file_name(format!(".pdf-viewer-{}.tmp", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = result
        .and_then(|()| match permissions {
            Some(permissions) => std::fs::set_permissions(&temp, permissions),
            None => Ok(()),
        })
        .and_then(|()| std::fs::rename(&temp, &target));
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("pdf-viewer-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn adds_missing_pdf_extension() {
        for (input, expected) in [
            ("a.pdf", "a.pdf"),
            ("a.PDF", "a.PDF"),
            ("a", "a.pdf"),
            ("report.v2", "report.v2.pdf"),
        ] {
            assert_eq!(with_pdf_extension(Path::new(input)), Path::new(expected));
        }
    }

    #[test]
    fn atomic_write_creates_and_replaces_without_leftovers() {
        let dir = TempDir::new("write");
        let path = dir.0.join("a.pdf");
        write_file_atomically(&path, b"first").unwrap();
        write_file_atomically(&path, b"second").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 1);
    }

    /// Needs the Pdfium library: `PDFIUM_DYNAMIC_LIB_PATH=$PWD/lib cargo test -- --ignored`
    #[test]
    #[ignore = "needs the Pdfium library"]
    fn delete_undo_and_save_round_trip() {
        let dir = TempDir::new("edit");
        let original = dir.0.join("original.pdf");
        let copy = dir.0.join("copy.pdf");
        let mut app = PdfViewerApp::new(None, Vec::new(), 5, false, None);

        // Three pages, told apart by their width.
        let bytes = {
            let mut pdf = app.pdfium.create_new_pdf().unwrap();
            for width in [100.0, 200.0, 300.0] {
                let size = PdfPagePaperSize::Custom(PdfPoints::new(width), PdfPoints::new(100.0));
                pdf.pages_mut().create_page_at_end(size).unwrap();
            }
            pdf.save_to_bytes().unwrap()
        };
        std::fs::write(&original, &bytes).unwrap();

        let aspects = |app: &PdfViewerApp| app.document.as_ref().unwrap().page_aspects.clone();
        app.open_path(&original);
        assert_eq!(aspects(&app), [1.0, 2.0, 3.0]);

        app.delete_pages(&[1]).unwrap();
        assert_eq!(aspects(&app), [1.0, 3.0]);
        assert!(app.has_unsaved_changes());
        assert_eq!(std::fs::read(&original).unwrap(), bytes);

        app.undo();
        assert_eq!(aspects(&app), [1.0, 2.0, 3.0]);
        assert!(!app.has_unsaved_changes());

        // Deleting the last page moves the selection back.
        app.set_page(2);
        app.delete_pages(&[2]).unwrap();
        assert_eq!(app.document.as_ref().unwrap().current_page, 1);

        app.save_to(&copy).unwrap();
        assert!(!app.has_unsaved_changes());
        assert_eq!(std::fs::read(&original).unwrap(), bytes);

        app.undo();
        assert!(app.has_unsaved_changes());

        // The saved file really has the remaining pages.
        app.open_path(&copy);
        assert_eq!(aspects(&app), [1.0, 2.0]);

        app.delete_pages(&[0]).unwrap();
        assert!(app.delete_pages(&[0]).is_err());
        assert_eq!(aspects(&app), [2.0]);
    }

    /// Runs one headless frame with the given keys pressed.
    fn frame(
        app: &mut PdfViewerApp,
        ctx: &egui::Context,
        keys: &[(egui::Key, egui::Modifiers)],
        close: bool,
    ) -> Vec<egui::ViewportCommand> {
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(1100.0, 800.0),
            )),
            ..Default::default()
        };
        for &(key, modifiers) in keys {
            input.events.push(egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            });
        }
        if close {
            let viewport = input.viewports.entry(egui::ViewportId::ROOT).or_default();
            viewport.events.push(egui::ViewportEvent::Close);
        }
        run(app, ctx, input)
    }

    /// Runs one headless frame with the given input events.
    fn events(app: &mut PdfViewerApp, ctx: &egui::Context, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(1100.0, 800.0),
            )),
            events,
            ..Default::default()
        };
        run(app, ctx, input);
    }

    fn run(
        app: &mut PdfViewerApp,
        ctx: &egui::Context,
        input: egui::RawInput,
    ) -> Vec<egui::ViewportCommand> {
        let mut eframe_frame = eframe::Frame::_new_kittest();
        let mut output = ctx.run_ui(input, |ui| {
            eframe::App::ui(app, ui, &mut eframe_frame);
        });
        output.textures_delta.clear();
        output
            .viewport_output
            .remove(&egui::ViewportId::ROOT)
            .map(|viewport| viewport.commands)
            .unwrap_or_default()
    }

    /// Focuses the dialog button at `index` with Tab and presses it.
    fn press_button(
        app: &mut PdfViewerApp,
        ctx: &egui::Context,
        index: usize,
    ) -> Vec<egui::ViewportCommand> {
        let none = egui::Modifiers::NONE;
        frame(app, ctx, &[], false);
        for _ in 0..=index {
            frame(app, ctx, &[(egui::Key::Tab, none)], false);
            frame(app, ctx, &[], false);
        }
        let mut commands = frame(app, ctx, &[(egui::Key::Enter, none)], false);
        commands.extend(frame(app, ctx, &[], false));
        commands
    }

    #[test]
    #[ignore = "needs the Pdfium library"]
    fn keyboard_flow_confirms_delete_overwrites_and_guards_close() {
        let dir = TempDir::new("ui");
        let path = dir.0.join("a.pdf");
        let mut app = PdfViewerApp::new(None, Vec::new(), 5, false, None);
        let bytes = {
            let mut pdf = app.pdfium.create_new_pdf().unwrap();
            for _ in 0..3 {
                let size = PdfPagePaperSize::Custom(PdfPoints::new(100.0), PdfPoints::new(100.0));
                pdf.pages_mut().create_page_at_end(size).unwrap();
            }
            pdf.save_to_bytes().unwrap()
        };
        std::fs::write(&path, &bytes).unwrap();
        app.open_path(&path);

        let ctx = egui::Context::default();
        let none = egui::Modifiers::NONE;
        let pages = |app: &PdfViewerApp| app.document.as_ref().unwrap().page_count;
        let delete = [(egui::Key::Delete, none)];

        // Delete does nothing outside edit mode.
        frame(&mut app, &ctx, &[], false);
        frame(&mut app, &ctx, &delete, false);
        assert!(app.edit.dialog.is_none());

        app.edit.enabled = true;
        frame(&mut app, &ctx, &delete, false);
        assert!(matches!(
            app.edit.dialog,
            Some(EditDialog::ConfirmDelete(ref pages)) if *pages == [0]
        ));
        frame(&mut app, &ctx, &[(egui::Key::Escape, none)], false);
        assert!(app.edit.dialog.is_none());
        assert_eq!(pages(&app), 3);

        frame(&mut app, &ctx, &delete, false);
        press_button(&mut app, &ctx, 0);
        assert!(app.edit.dialog.is_none());
        assert_eq!(pages(&app), 2);

        // Closing is held back; "Save…" then "Overwrite" saves and exits.
        let commands = frame(&mut app, &ctx, &[], true);
        assert!(commands.contains(&egui::ViewportCommand::CancelClose));
        press_button(&mut app, &ctx, 0);
        assert!(matches!(app.edit.dialog, Some(EditDialog::Save)));
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let commands = press_button(&mut app, &ctx, 0);
        assert!(commands.contains(&egui::ViewportCommand::Close));
        assert_ne!(std::fs::read(&path).unwrap(), bytes);

        app.open_path(&path);
        assert_eq!(pages(&app), 2);
        let commands = frame(&mut app, &ctx, &[], true);
        assert!(!commands.contains(&egui::ViewportCommand::CancelClose));
    }

    #[test]
    fn formats_page_ranges() {
        assert_eq!(pdf_ops::format_page_ranges(&[4]), "5");
        assert_eq!(
            pdf_ops::format_page_ranges(&[0, 1, 2, 5, 7, 8]),
            "1-3, 6, 8-9"
        );
    }

    #[test]
    #[ignore = "needs the Pdfium library"]
    fn selects_and_deletes_multiple_pages() {
        let dir = TempDir::new("multi");
        let path = dir.0.join("a.pdf");
        let mut app = PdfViewerApp::new(None, Vec::new(), 5, false, None);
        // Six pages, told apart by their aspect: 1, 2, ... 6.
        let bytes = {
            let mut pdf = app.pdfium.create_new_pdf().unwrap();
            for page in 1..=6 {
                let width = PdfPoints::new(page as f32 * 100.0);
                let size = PdfPagePaperSize::Custom(width, PdfPoints::new(100.0));
                pdf.pages_mut().create_page_at_end(size).unwrap();
            }
            pdf.save_to_bytes().unwrap()
        };
        std::fs::write(&path, &bytes).unwrap();
        app.open_path(&path);

        let none = egui::Modifiers::NONE;
        let shift = egui::Modifiers::SHIFT;
        let ctrl = egui::Modifiers::COMMAND;
        let state = |app: &PdfViewerApp| {
            let doc = app.document.as_ref().unwrap();
            assert!(doc.selection.contains(&doc.current_page));
            (
                doc.selection.iter().copied().collect::<Vec<_>>(),
                doc.current_page,
            )
        };

        // Modifiers do nothing outside edit mode.
        app.click_thumbnail(2, shift);
        assert_eq!(state(&app), (vec![2], 2));
        app.edit.enabled = true;

        // Ranges work both ways from the same anchor.
        app.click_thumbnail(4, shift);
        assert_eq!(state(&app), (vec![2, 3, 4], 4));
        app.click_thumbnail(1, shift);
        assert_eq!(state(&app), (vec![1, 2], 1));

        // Ctrl adds and removes single pages, but never the last one.
        app.click_thumbnail(4, ctrl);
        assert_eq!(state(&app), (vec![1, 2, 4], 4));
        app.click_thumbnail(4, ctrl);
        assert_eq!(state(&app), (vec![1, 2], 2));
        app.click_thumbnail(3, none);
        app.click_thumbnail(3, ctrl);
        assert_eq!(state(&app), (vec![3], 3));

        // Not every page may be deleted.
        app.click_thumbnail(0, none);
        app.click_thumbnail(5, shift);
        assert!(!app.can_delete_pages());

        // Delete pages 2, 3 and 5 through the dialog, then undo.
        app.click_thumbnail(1, none);
        app.click_thumbnail(2, shift);
        app.click_thumbnail(4, ctrl);
        let ctx = egui::Context::default();
        frame(&mut app, &ctx, &[(egui::Key::Delete, none)], false);
        press_button(&mut app, &ctx, 0);
        let aspects = |app: &PdfViewerApp| app.document.as_ref().unwrap().page_aspects.clone();
        assert_eq!(aspects(&app), [1.0, 4.0, 6.0]);
        assert_eq!(state(&app), (vec![1], 1));
        let edited = app.document.as_ref().unwrap().bytes.clone();

        app.undo();
        assert_eq!(aspects(&app), [1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        assert_eq!(state(&app), (vec![1, 2, 4], 4));
        assert!(!app.has_unsaved_changes());

        // The edited PDF itself has the right pages, not just the UI state.
        std::fs::write(&path, &edited).unwrap();
        app.open_path(&path);
        assert_eq!(aspects(&app), [1.0, 4.0, 6.0]);
    }

    #[test]
    fn moved_order_places_block_in_gap() {
        let order =
            |selection: &[u16], gap| moved_order(5, &selection.iter().copied().collect(), gap);
        assert_eq!(order(&[1], 4), (vec![0, 2, 3, 1, 4], 3));
        assert_eq!(order(&[1, 3], 0), (vec![1, 3, 0, 2, 4], 0));
        assert_eq!(order(&[0, 2], 5), (vec![1, 3, 4, 0, 2], 3));
        // Dropping a page next to itself changes nothing.
        assert!(order(&[2], 2).0.is_sorted());
        assert!(order(&[2], 3).0.is_sorted());
    }

    #[test]
    fn history_trims_oldest_steps_but_keeps_one() {
        let mut history = History::new(true);
        for size in [10, 20, 30] {
            history.record(Snapshot {
                bytes: vec![0; size],
                page_aspects: Vec::new(),
                thumbnails: Vec::new(),
                selection: BTreeSet::new(),
                current_page: 0,
                revision: 0,
            });
        }
        history.trim(50);
        assert_eq!(history.undo.len(), 2);
        history.trim(0);
        assert_eq!(history.undo.len(), 1);
        assert_eq!(history.undo[0].bytes.len(), 30);
    }

    /// Opens a PDF whose pages have the aspects 1, 2, ... `count`.
    fn app_with_pages(dir: &TempDir, count: u16) -> PdfViewerApp {
        let mut app = PdfViewerApp::new(None, Vec::new(), 5, false, None);
        let bytes = {
            let mut pdf = app.pdfium.create_new_pdf().unwrap();
            for page in 1..=count {
                let width = PdfPoints::new(f32::from(page) * 100.0);
                let size = PdfPagePaperSize::Custom(width, PdfPoints::new(100.0));
                pdf.pages_mut().create_page_at_end(size).unwrap();
            }
            pdf.save_to_bytes().unwrap()
        };
        let path = dir.0.join("pages.pdf");
        std::fs::write(&path, bytes).unwrap();
        app.open_path(&path);
        app.edit.enabled = true;
        app
    }

    fn aspects(app: &PdfViewerApp) -> Vec<f32> {
        let doc = app.document.as_ref().unwrap();
        assert_eq!(usize::from(doc.page_count), doc.page_aspects.len());
        assert_eq!(doc.thumbnails.len(), doc.page_aspects.len());
        assert!(doc.selection.contains(&doc.current_page));
        doc.page_aspects
            .iter()
            .map(|aspect| (aspect * 100.0).round() / 100.0)
            .collect()
    }

    fn selected(app: &PdfViewerApp) -> Vec<u16> {
        app.document.as_ref().unwrap().selected_pages()
    }

    #[test]
    #[ignore = "needs the Pdfium library"]
    fn page_edits_with_multi_step_undo_and_redo() {
        let dir = TempDir::new("edits");
        let mut app = app_with_pages(&dir, 4);
        let ctrl = egui::Modifiers::COMMAND;
        let original = [1.0, 2.0, 3.0, 4.0];

        // Rotate pages 2 and 4; four quarter turns are a full turn.
        app.click_thumbnail(1, egui::Modifiers::NONE);
        app.click_thumbnail(3, ctrl);
        app.rotate_selection(true).unwrap();
        assert_eq!(aspects(&app), [1.0, 0.5, 3.0, 0.25]);
        assert_eq!(selected(&app), [1, 3]);
        app.rotate_selection(false).unwrap();
        assert_eq!(aspects(&app), original);

        app.duplicate_selection().unwrap();
        assert_eq!(aspects(&app), [1.0, 2.0, 3.0, 4.0, 2.0, 4.0]);
        assert_eq!(selected(&app), [4, 5]);

        // Move the copies to the front.
        app.move_selection(0).unwrap();
        assert_eq!(aspects(&app), [2.0, 4.0, 1.0, 2.0, 3.0, 4.0]);
        assert_eq!(selected(&app), [0, 1]);

        // The blank page has the size of the page before it.
        app.insert_blank_page().unwrap();
        assert_eq!(aspects(&app), [2.0, 4.0, 4.0, 1.0, 2.0, 3.0, 4.0]);

        for _ in 0..5 {
            assert!(app.has_unsaved_changes());
            app.undo();
        }
        assert_eq!(aspects(&app), original);
        assert!(!app.has_unsaved_changes() && !app.can_undo());
        for _ in 0..4 {
            app.redo();
        }
        assert_eq!(aspects(&app), [2.0, 4.0, 1.0, 2.0, 3.0, 4.0]);

        // Saving here makes this the clean state, in both directions.
        app.save_to(&dir.0.join("saved.pdf")).unwrap();
        assert!(!app.has_unsaved_changes());
        app.undo();
        assert!(app.has_unsaved_changes());
        app.redo();
        assert!(!app.has_unsaved_changes());
        // A new edit drops the redo steps.
        app.undo();
        app.insert_blank_page().unwrap();
        assert!(!app.can_redo());
    }

    #[test]
    #[ignore = "needs the Pdfium library"]
    fn inserts_and_extracts_pdf_pages() {
        let dir = TempDir::new("merge");
        let mut app = app_with_pages(&dir, 3);
        let own = dir.0.join("pages.pdf");
        let extracted = dir.0.join("extracted.pdf");

        app.click_thumbnail(0, egui::Modifiers::NONE);
        app.click_thumbnail(2, egui::Modifiers::COMMAND);
        app.extract_selection_to(&extracted).unwrap();
        assert!(!app.has_unsaved_changes());
        let before = std::fs::read(&own).unwrap();
        assert!(app.extract_selection_to(&own).is_err());
        assert_eq!(std::fs::read(&own).unwrap(), before);

        let source = InsertSource::Pdf(extracted.clone());
        app.click_thumbnail(1, egui::Modifiers::NONE);
        app.insert(&source, InsertPosition::AfterSelection).unwrap();
        assert_eq!(aspects(&app), [1.0, 2.0, 1.0, 3.0, 3.0]);
        assert_eq!(selected(&app), [2, 3]);
        app.insert(&source, InsertPosition::Start).unwrap();
        app.insert(&source, InsertPosition::End).unwrap();
        assert_eq!(aspects(&app), [1.0, 3.0, 1.0, 2.0, 1.0, 3.0, 3.0, 1.0, 3.0]);

        let broken = dir.0.join("broken.pdf");
        std::fs::write(&broken, b"not a pdf").unwrap();
        assert!(app
            .insert(&InsertSource::Pdf(broken), InsertPosition::End)
            .is_err());
        assert_eq!(aspects(&app).len(), 9);
    }

    #[test]
    #[ignore = "needs the Pdfium library"]
    fn turns_images_into_upright_pages() {
        use image::ImageEncoder;

        // Left half red, right half blue, twice as wide as high.
        let picture = image::RgbImage::from_fn(200, 100, |x, _| {
            image::Rgb(if x < 100 { [255, 0, 0] } else { [0, 0, 255] })
        });
        let dir = TempDir::new("images");
        let png = dir.0.join("a.png");
        picture.save(&png).unwrap();
        // A sideways JPEG: EXIF orientation 6, "turn clockwise to view".
        let jpeg = dir.0.join("b.jpg");
        let mut exif = b"II*\0\x08\0\0\0\x01\0".to_vec();
        exif.extend(b"\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0");
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(
            std::fs::File::create(&jpeg).unwrap(),
            95,
        );
        encoder.set_exif_metadata(exif).unwrap();
        encoder
            .write_image(&picture, 200, 100, image::ExtendedColorType::Rgb8)
            .unwrap();

        let mut app = PdfViewerApp::new(None, Vec::new(), 5, false, None);
        app.new_from_images(&[png.clone(), jpeg]);
        assert_eq!(aspects(&app), [2.0, 0.5]);
        assert!(app.has_unsaved_changes());

        let check = |app: &PdfViewerApp, page: u16, first: (f32, f32), second: (f32, f32)| {
            let bytes = &app.document.as_ref().unwrap().bytes;
            let image = render_page_image(
                &app.pdfium,
                bytes,
                page,
                FitMode::Page,
                1.0,
                200.0,
                200.0,
                1.0,
            )
            .unwrap();
            let pixel = |(x, y): (f32, f32)| {
                let [width, height] = image.resolution();
                let (x, y) = (x * width as f32, y * height as f32);
                image.pixels()[y as usize * width + x as usize]
            };
            let (red, blue) = (pixel(first), pixel(second));
            assert!(red.r() > 200 && red.b() < 60, "{red:?}");
            assert!(blue.b() > 200 && blue.r() < 60, "{blue:?}");
        };
        check(&app, 0, (0.25, 0.5), (0.75, 0.5));
        // Turned clockwise, the left half is at the top.
        check(&app, 1, (0.5, 0.25), (0.5, 0.75));

        app.edit.enabled = true;
        app.insert(&InsertSource::Images(vec![png]), InsertPosition::End)
            .unwrap();
        assert_eq!(aspects(&app), [2.0, 0.5, 2.0]);
        check(&app, 2, (0.25, 0.5), (0.75, 0.5));

        // It has no file yet, so the save dialog must not offer to overwrite.
        assert!(app.document.as_ref().unwrap().path.is_none());
        app.save_to(&dir.0.join("new.pdf")).unwrap();
        assert!(!app.has_unsaved_changes());
    }

    #[test]
    #[ignore = "needs the Pdfium library"]
    fn dragging_a_preview_moves_the_page() {
        let dir = TempDir::new("drag");
        let mut app = app_with_pages(&dir, 4);
        let ctx = egui::Context::default();
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let drag = |app: &mut PdfViewerApp, to: egui::Pos2, escape: bool| {
            let from = egui::pos2(100.0, 150.0);
            frame(app, &ctx, &[], false);
            frame(app, &ctx, &[], false);
            events(app, &ctx, vec![egui::Event::PointerMoved(from)]);
            events(app, &ctx, vec![button(from, true)]);
            events(
                app,
                &ctx,
                vec![egui::Event::PointerMoved(from + Vec2::new(0.0, 30.0))],
            );
            events(app, &ctx, vec![egui::Event::PointerMoved(to)]);
            assert!(app.edit.dragging);
            if escape {
                frame(
                    app,
                    &ctx,
                    &[(egui::Key::Escape, egui::Modifiers::NONE)],
                    false,
                );
            }
            events(app, &ctx, vec![button(to, false)]);
            assert!(!app.edit.dragging);
        };

        // Escape, and releasing over the main page, both cancel.
        drag(&mut app, egui::pos2(100.0, 600.0), true);
        drag(&mut app, egui::pos2(800.0, 600.0), false);
        assert_eq!(aspects(&app), [1.0, 2.0, 3.0, 4.0]);

        drag(&mut app, egui::pos2(100.0, 700.0), false);
        let order = aspects(&app);
        assert_ne!(order[0], 1.0);
        assert_eq!(selected(&app).len(), 1);
        assert_eq!(order[usize::from(selected(&app)[0])], 1.0);
        app.undo();
        assert_eq!(aspects(&app), [1.0, 2.0, 3.0, 4.0]);
    }
}

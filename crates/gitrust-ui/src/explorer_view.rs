//! The repository's working tree, in the same small sidebar as its branches.
//!
//! This deliberately reads only folders that are open.  A checkout can have a
//! generated `target/` with thousands of files, and looking through it merely
//! to paint a closed row would make the branch view feel slow.

use std::path::{Path, PathBuf};

use chrono::{Local, TimeZone};
use eframe::egui::{self, RichText};
use gitrust_core::{Oid, Story};

use crate::theme;

/// What the explorer asked the window to do.
pub enum Act {
    /// Open a text file from the working tree in the central editor.
    Open(String),
    /// Show the version and change introduced by this commit.
    ShowCommit(Oid),
    /// Use this folder as the destination for new entries.
    SelectFolder(String),
    CreateFile,
    CreateFolder,
    CreateNamed,
    CancelCreate,
    Cut(String),
    Copy(String),
    CopyPath(String),
    CopyRelativePath(String),
    Rename(String),
    Delete(String),
    Duplicate(String),
    Paste(String),
    MoveToFolder { paths: Vec<String>, folder: String },
}

#[derive(Clone)]
struct DraggedEntries {
    paths: Vec<String>,
}

/// The temporary row inserted directly in the tree while naming a new item.
pub struct CreateDraft {
    pub parent: String,
    pub folder: bool,
    pub name: String,
}

#[derive(Default)]
pub struct Selection {
    pub paths: Vec<String>,
    anchor: Option<String>,
    focus: Option<String>,
}

impl Selection {
    fn select(&mut self, path: String, all: &[String], command: bool, extend: bool) {
        if extend {
            let anchor = self.anchor.clone().unwrap_or_else(|| path.clone());
            self.paths = range(all, &anchor, &path);
            self.anchor = Some(anchor);
        } else if command {
            if let Some(at) = self.paths.iter().position(|selected| selected == &path) {
                self.paths.remove(at);
            } else {
                self.paths.push(path.clone());
            }
            self.anchor = Some(path.clone());
        } else {
            self.paths = vec![path.clone()];
            self.anchor = Some(path.clone());
        }
        self.focus = Some(path);
    }

    fn extend_arrow(&mut self, all: &[String], down: bool) {
        let Some(current) = self.focus.as_ref().and_then(|path| all.iter().position(|item| item == path)) else { return };
        let next = if down { current.saturating_add(1).min(all.len().saturating_sub(1)) } else { current.saturating_sub(1) };
        if let Some(path) = all.get(next) { self.select(path.clone(), all, false, true); }
    }
}

fn range(all: &[String], from: &str, to: &str) -> Vec<String> {
    let Some(a) = all.iter().position(|path| path == from) else { return vec![to.to_string()] };
    let Some(b) = all.iter().position(|path| path == to) else { return vec![to.to_string()] };
    all[a.min(b)..=a.max(b)].to_vec()
}

/// Draw a VS Code-like tree for a local checkout.
pub fn show(
    ui: &mut egui::Ui,
    root: &Path,
    history: Option<(&Story, Option<Oid>)>,
    open_file: Option<&str>,
    create: Option<&mut CreateDraft>,
    cut_pending: bool,
    selection: &mut Selection,
) -> Option<Act> {
    let mut act = None;
    let title = root
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::to_owned)
        .unwrap_or_else(|| root.display().to_string());

    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("EXPLORER")
                .font(theme::medium(11.5))
                .color(theme::muted()),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if create_button(ui, true)
                .on_hover_text("Nueva carpeta")
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                act = Some(Act::CreateFolder);
            }
            if create_button(ui, false)
                .on_hover_text("Nuevo fichero")
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                act = Some(Act::CreateFile);
            }
        });
    });
    ui.add_space(6.0);

    let all = tree_paths(root);
    if ui.input(|input| input.modifiers.shift && input.key_pressed(egui::Key::ArrowDown)) {
        selection.extend_arrow(&all, true);
    }
    if ui.input(|input| input.modifiers.shift && input.key_pressed(egui::Key::ArrowUp)) {
        selection.extend_arrow(&all, false);
    }

    egui::ScrollArea::vertical()
        .id_salt("explorer")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            folder(ui, root, root, &title, true, open_file, create, cut_pending, selection, &all, &mut act);
            if let Some((story, selected)) = history {
                ui.add_space(12.0);
                timeline(ui, story, selected, &mut act);
            }
        });

    act
}

/// A compact Explorer action: an outlined file/folder with a small plus.
fn create_button(ui: &mut egui::Ui, folder: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(22.0, 20.0), egui::Sense::click());
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(3), theme::hover());
    }
    let icon = rect.shrink2(egui::vec2(4.0, 3.0));
    theme::glyph_at(
        ui,
        if folder {
            theme::Glyph::Folder
        } else {
            theme::Glyph::Trees
        },
        theme::muted(),
        icon,
    );
    let plus = rect.right_bottom() - egui::vec2(5.0, 5.0);
    let stroke = egui::Stroke::new(1.25, theme::text());
    ui.painter().line_segment([plus - egui::vec2(3.0, 0.0), plus + egui::vec2(3.0, 0.0)], stroke);
    ui.painter().line_segment([plus - egui::vec2(0.0, 3.0), plus + egui::vec2(0.0, 3.0)], stroke);
    response
}

/// The commits that touched the selected file, newest first.
fn timeline(ui: &mut egui::Ui, story: &Story, selected: Option<Oid>, act: &mut Option<Act>) {
    theme::rule(ui);
    ui.label(
        RichText::new("TIMELINE")
            .font(theme::medium(11.5))
            .color(theme::muted()),
    );
    ui.add_space(4.0);

    if story.commits.is_empty() {
        ui.label(
            RichText::new("No committed changes yet")
                .font(theme::body(11.5))
                .color(theme::faint()),
        );
        return;
    }

    for commit in &story.commits {
        let selected = selected == Some(commit.id);
        let response = ui.selectable_label(
            selected,
            RichText::new(format!(
                "{} {} · {} · {}",
                commit.short_id,
                commit.summary,
                commit.author,
                when(commit.time)
            ))
            .font(theme::body(12.0))
            .color(theme::text()),
        );
        response.clone().on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.clicked() {
            *act = Some(Act::ShowCommit(commit.id));
        }
    }

    if story.cut_short {
        ui.label(
            RichText::new("Timeline truncated after 4,000 commits scanned")
                .font(theme::body(10.5))
                .color(theme::faint()),
        );
    }
}

fn when(seconds: i64) -> String {
    Local
        .timestamp_opt(seconds, 0)
        .single()
        .map(|time| time.format("%d/%m/%Y").to_string())
        .unwrap_or_default()
}

fn folder(
    ui: &mut egui::Ui,
    root_path: &Path,
    path: &Path,
    label: &str,
    root: bool,
    open_file: Option<&str>,
    mut create: Option<&mut CreateDraft>,
    cut_pending: bool,
    selection: &mut Selection,
    all: &[String],
    act: &mut Option<Act>,
) {
    let id = ui.make_persistent_id(("explorer-folder", path));
    let mut state =
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, root);
    // A naming row is useful only if its parent is visible. Opening it here
    // also covers creating at the root after that root was folded manually.
    let relative = path.strip_prefix(root_path).unwrap_or(path).to_string_lossy();
    let selected = selection.paths.iter().any(|selected| selected == relative.as_ref());
    if create
        .as_ref()
        .is_some_and(|draft| draft.parent == relative)
    {
        state.set_open(true);
    }
    let open = state.is_open();

    let response = state
        .show_header(ui, |ui| {
            ui.horizontal(|ui| {
                theme::glyph(
                    ui,
                    if open {
                        theme::Glyph::FolderOpen
                    } else {
                        theme::Glyph::Folder
                    },
                    if selected { theme::chosen() } else { theme::muted() },
                );
                ui.add_space(2.0);
                ui.label(
                    RichText::new(label)
                        .font(theme::medium(12.5))
                        .color(if selected { theme::chosen() } else { theme::text() }),
                );
            })
            .response
        })
        .body(|ui| {
            ui.indent(id.with("contents"), |ui| match entries(path) {
                Ok(entries) if entries.is_empty() => {
                    ui.label(
                        RichText::new("Empty folder")
                            .font(theme::body(11.5))
                            .color(theme::faint()),
                    );
                }
                Ok(entries) => {
                    for entry in entries {
                        let name = entry
                            .file_name()
                            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
                        if entry.is_dir() {
                            folder(ui, root_path, &entry, &name, false, open_file, create.as_deref_mut(), cut_pending, selection, all, act);
                        } else if let Some(response) = file(
                            ui,
                            &name,
                            entry.strip_prefix(root_path).ok().is_some_and(|relative| selection.paths.contains(&relative.to_string_lossy().into_owned())),
                        ) {
                            if let Ok(relative) = entry.strip_prefix(root_path) {
                                let relative = relative.to_string_lossy().into_owned();
                                if response.clicked() {
                                    let modifiers = ui.input(|input| input.modifiers);
                                    selection.select(relative.clone(), all, modifiers.command, modifiers.shift);
                                    if !modifiers.command && !modifiers.shift {
                                        *act = Some(Act::Open(relative.clone()));
                                    }
                                }
                                explorer_menu(ui, &response, relative.clone(), cut_pending, act);
                                let draggable = response.interact(egui::Sense::click_and_drag());
                                let paths = if selection.paths.contains(&relative) {
                                    selection.paths.clone()
                                } else {
                                    vec![relative]
                                };
                                draggable.dnd_set_drag_payload(DraggedEntries { paths });
                            }
                        }
                    }
                }
                Err(_) => {
                    ui.label(
                        RichText::new("Could not read this folder")
                            .font(theme::body(11.5))
                            .color(theme::faint()),
                    );
                }
            });
            let relative = path.strip_prefix(root_path).unwrap_or(path).to_string_lossy();
            if let Some(draft) = create.as_deref_mut().filter(|draft| draft.parent == relative) {
                ui.horizontal(|ui| {
                    file_icon(ui);
                    let entry = ui.add(
                        egui::TextEdit::singleline(&mut draft.name)
                            .desired_width(f32::INFINITY)
                            .hint_text(if draft.folder { "Nueva carpeta" } else { "Nuevo fichero" }),
                    );
                    entry.request_focus();
                    if entry.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                        *act = Some(Act::CreateNamed);
                    }
                    if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                        *act = Some(Act::CancelCreate);
                    }
                });
            }
        });

    // Besides the disclosure arrow, the icon and label form one Explorer
    // folder target and toggle the same persistent collapsing state.
    let whole = ui.interact(
        response.1.inner.rect,
        id.with("whole-folder"),
        egui::Sense::click(),
    );
    // The default disclosure arrow already toggles its own state. If its
    // rectangle overlaps this header response, do not toggle a second time.
    if whole.clicked() && !response.0.clicked() {
        let mut state =
            egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, root);
        state.toggle(ui);
    }
    if response.0.clicked() || whole.clicked() {
        let relative = path
            .strip_prefix(root_path)
            .unwrap_or(path)
            .to_string_lossy()
            .into_owned();
        let modifiers = ui.input(|input| input.modifiers);
        selection.select(relative.clone(), all, modifiers.command, modifiers.shift);
        *act = Some(Act::SelectFolder(relative));
    }
    if response.0.hovered() || whole.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if !root {
        let relative = path
            .strip_prefix(root_path)
            .unwrap_or(path)
            .to_string_lossy()
            .into_owned();
        explorer_menu(ui, &whole, relative.clone(), cut_pending, act);
        let draggable = whole.interact(egui::Sense::click_and_drag());
        let paths = if selected { selection.paths.clone() } else { vec![relative.clone()] };
        draggable.dnd_set_drag_payload(DraggedEntries { paths });
        if let Some(dragged) = draggable.dnd_hover_payload::<DraggedEntries>() {
            if !dragged.paths.iter().any(|source| source == &relative) {
                ui.painter().rect_stroke(
                    draggable.rect.expand(2.0),
                    egui::CornerRadius::same(theme::RADIUS),
                    egui::Stroke::new(1.0, theme::head()),
                    egui::StrokeKind::Outside,
                );
            }
        }
        if let Some(dragged) = draggable.dnd_release_payload::<DraggedEntries>() {
            if !dragged.paths.iter().any(|source| source == &relative) {
                *act = Some(Act::MoveToFolder { paths: dragged.paths.clone(), folder: relative });
            }
        }
    }
}

fn entries(path: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut entries = std::fs::read_dir(path)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        // Git's administrative directory is not part of the project tree.
        .filter(|path| path.file_name().map_or(true, |name| name != ".git"))
        .collect::<Vec<_>>();

    entries.sort_by(|left, right| {
        let left_dir = left.is_dir();
        let right_dir = right.is_dir();
        right_dir
            .cmp(&left_dir)
            .then_with(|| left.file_name().cmp(&right.file_name()))
    });
    Ok(entries)
}

fn tree_paths(root: &Path) -> Vec<String> {
    // The Explorer is intentionally lazy: traversing every directory merely
    // to prepare a Shift range makes opening a repository with generated
    // trees (such as target/) appear to hang. Its immediate rows are enough
    // to establish keyboard order; deeper nodes are added on interaction.
    entries(root)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|path| path.strip_prefix(root).ok().map(|path| path.to_string_lossy().into_owned()))
        .collect()
}

fn file(ui: &mut egui::Ui, name: &str, open: bool) -> Option<egui::Response> {
    ui.horizontal(|ui| {
        file_icon(ui);
        ui.add_space(4.0);
        ui.selectable_label(
            open,
            RichText::new(name)
                .font(theme::body(12.5))
                .color(theme::text()),
        )
        .on_hover_text("Open file")
        .on_hover_cursor(egui::CursorIcon::PointingHand)
    })
    .inner
    .into()
}

/// The actions are offered consistently for files and folders. The window
/// owns the filesystem work; this view only identifies the clicked node.
fn explorer_menu(ui: &mut egui::Ui, response: &egui::Response, path: String, cut_pending: bool, act: &mut Option<Act>) {
    response.context_menu(|ui| {
        ui.set_min_width(190.0);
        if ui.button("Cut").clicked() { *act = Some(Act::Cut(path.clone())); ui.close_menu(); }
        if ui.button("Copy").clicked() { *act = Some(Act::Copy(path.clone())); ui.close_menu(); }
        ui.separator();
        if ui.button("Copy Path").clicked() { *act = Some(Act::CopyPath(path.clone())); ui.close_menu(); }
        if ui.button("Copy Relative Path").clicked() { *act = Some(Act::CopyRelativePath(path.clone())); ui.close_menu(); }
        ui.separator();
        if ui.button("Rename").clicked() { *act = Some(Act::Rename(path.clone())); ui.close_menu(); }
        if ui.button("Delete").clicked() { *act = Some(Act::Delete(path.clone())); ui.close_menu(); }
        if ui.button("Duplicate").clicked() { *act = Some(Act::Duplicate(path.clone())); ui.close_menu(); }
        ui.separator();
        if ui.add_enabled(cut_pending, egui::Button::new("Paste")).clicked() {
            *act = Some(Act::Paste(path));
            ui.close_menu();
        }
    });
}

fn file_icon(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(13.0, 13.0), egui::Sense::hover());
    let page = rect.shrink(2.0);
    ui.painter().rect_stroke(page, egui::CornerRadius::same(1), egui::Stroke::new(1.1, theme::faint()), egui::StrokeKind::Inside);
    ui.painter().line_segment([egui::pos2(page.left() + 2.0, page.center().y), egui::pos2(page.right() - 2.0, page.center().y)], egui::Stroke::new(1.0, theme::faint()));
}

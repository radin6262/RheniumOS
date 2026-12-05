#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// ============================================================
// RheniumOS USB Installer
// ============================================================
//
// A graphical front end for building and flashing RheniumOS:
//
//     1. build the UEFI image (cargo build, which runs build.rs and
//        packs files/ into the FAT volume)
//     2. pick a physical USB drive
//     3. write the image and verify the first megabyte
//
// The "Additional User Files" screen lists everything under files/
// and can add new text files or files from the computer with the +
// button. They are packed into the image on the next build.
//
// Command line (mainly for scripts and diagnostics):
//
//     makeusb --list        physical drives
//     makeusb --files       files/ contents
//     makeusb --build       build the image and print its path
//     makeusb --self-test   non-destructive checks
//
// ============================================================

mod drives;
mod project;

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::thread;
use std::time::{Duration, SystemTime};

use eframe::egui::{self, Color32, RichText};

use drives::DriveInfo;

// ============================================================
// Palette
// ============================================================

const ACCENT: Color32 = Color32::from_rgb(130, 205, 130);

const MUTED: Color32 = Color32::from_rgb(160, 160, 170);

const WARNING: Color32 = Color32::from_rgb(235, 190, 100);

const DANGER: Color32 = Color32::from_rgb(235, 120, 120);

const PANEL: Color32 = Color32::from_rgb(32, 32, 40);

/// Read at most this much of a file into the preview pane.
const PREVIEW_LIMIT: usize = 256 * 1024;

// ============================================================
// Entry point
// ============================================================

fn main() -> eframe::Result<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();

    match arguments.first().map(String::as_str) {
        Some("--list") => {
            list_drives_cli();

            return Ok(());
        }

        Some("--files") => {
            list_files_cli();

            return Ok(());
        }

        Some("--build") => {
            build_cli();

            return Ok(());
        }

        Some("--self-test") => {
            std::process::exit(self_test());
        }

        Some("--help") | Some("-h") => {
            print_help();

            return Ok(());
        }

        _ => {}
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("RheniumOS USB Installer")
            .with_inner_size([1000.0, 720.0])
            .with_min_inner_size([860.0, 560.0]),

        ..Default::default()
    };

    eframe::run_native(
        "RheniumOS USB Installer",
        options,
        Box::new(|creation| Ok(Box::new(App::new(creation)))),
    )
}

// ============================================================
// Application state
// ============================================================

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Flash,

    Files,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Job {
    Idle,

    Building,

    Flashing,
}

enum Message {
    Log(String),

    Progress(u64, u64),

    Built(Result<(PathBuf, u64), String>),

    Flashed(Result<u64, String>),
}

struct NewFileDialog {
    name: String,

    body: String,

    error: String,
}

struct ConfirmFlash {
    erase: bool,
}

struct App {
    screen: Screen,

    drives: Vec<DriveInfo>,

    selected_drive: Option<u32>,

    image: Option<(PathBuf, u64, SystemTime)>,

    job: Job,

    receiver: Option<Receiver<Message>>,

    progress: Option<(u64, u64)>,

    log: Vec<String>,

    status: String,

    status_is_error: bool,

    elevation_hint: bool,

    confirm: Option<ConfirmFlash>,

    files: Vec<project::FileEntry>,

    selected_file: Option<usize>,

    preview: String,

    new_file: Option<NewFileDialog>,
}

impl App {
    fn new(creation: &eframe::CreationContext<'_>) -> Self {
        creation.egui_ctx.set_visuals(egui::Visuals::dark());

        let mut app = Self {
            screen: Screen::Flash,

            drives: Vec::new(),

            selected_drive: None,

            image: None,

            job: Job::Idle,

            receiver: None,

            progress: None,

            log: Vec::new(),

            status: String::new(),

            status_is_error: false,

            elevation_hint: false,

            confirm: None,

            files: Vec::new(),

            selected_file: None,

            preview: String::new(),

            new_file: None,
        };

        app.reload_drives();

        app.reload_image();

        app.reload_files();

        app
    }

    // --------------------------------------------------------
    // Data
    // --------------------------------------------------------

    fn reload_drives(&mut self) {
        self.drives = drives::list_drives();

        if let Some(selected) = self.selected_drive {
            if !self.drives.iter().any(|drive| drive.number == selected) {
                self.selected_drive = None;
            }
        }
    }

    fn reload_image(&mut self) {
        self.image = project::find_image();
    }

    fn reload_files(&mut self) {
        match project::list_files() {
            Ok(files) => {
                self.files = files;

                if let Some(selected) = self.selected_file {
                    if selected >= self.files.len() {
                        self.selected_file = None;

                        self.preview.clear();
                    }
                }
            }

            Err(error) => {
                self.files.clear();

                self.set_status(format!("Could not read files/: {error}"), true);
            }
        }
    }

    fn selected(&self) -> Option<&DriveInfo> {
        let number = self.selected_drive?;

        self.drives.iter().find(|drive| drive.number == number)
    }

    fn set_status(&mut self, text: impl Into<String>, is_error: bool) {
        self.status = text.into();

        self.status_is_error = is_error;
    }

    fn push_log(&mut self, line: impl Into<String>) {
        let line = line.into();

        if line.trim().is_empty() {
            return;
        }

        self.log.push(line);

        if self.log.len() > 400 {
            self.log.remove(0);
        }
    }

    // --------------------------------------------------------
    // Jobs
    // --------------------------------------------------------

    fn start_build(&mut self, context: &egui::Context) {
        if self.job != Job::Idle {
            return;
        }

        self.job = Job::Building;

        self.progress = None;

        self.set_status("Building the image…", false);

        self.push_log("$ cargo build");

        let (sender, receiver) = channel();

        self.receiver = Some(receiver);

        let repaint = context.clone();

        thread::spawn(move || {
            match project::build_image() {
                Ok((path, size, log)) => {
                    for line in log.lines() {
                        let _ = sender.send(Message::Log(line.to_string()));
                    }

                    let _ = sender.send(Message::Built(Ok((path, size))));
                }

                Err(error) => {
                    for line in error.lines() {
                        let _ = sender.send(Message::Log(line.to_string()));
                    }

                    let _ = sender.send(Message::Built(Err(error)));
                }
            }

            repaint.request_repaint();
        });
    }

    fn start_flash(&mut self, context: &egui::Context) {
        if self.job != Job::Idle {
            return;
        }

        let Some((image, _, _)) = self.image.clone() else {
            self.set_status("Build the image first.", true);

            return;
        };

        let Some(drive) = self.selected().cloned() else {
            self.set_status("Select a USB drive first.", true);

            return;
        };

        if !drive.is_writable_target() {
            self.set_status("That drive cannot be used.", true);

            return;
        }

        self.job = Job::Flashing;

        self.progress = Some((0, 1));

        self.set_status(
            format!("Writing to drive {}…", drive.number),
            false,
        );

        self.push_log(format!(
            "flash: {} -> drive {} ({})",
            image.display(),
            drive.number,
            drive.model
        ));

        let (sender, receiver) = channel();

        self.receiver = Some(receiver);

        let repaint = context.clone();

        thread::spawn(move || {
            let progress_sender = sender.clone();

            let progress_repaint = repaint.clone();

            let result = drives::flash_image(&image, &drive, &mut |written, total| {
                let _ = progress_sender.send(Message::Progress(written, total));

                progress_repaint.request_repaint();
            });

            let _ = sender.send(Message::Flashed(
                result.map_err(|error| error.to_string()),
            ));

            repaint.request_repaint();
        });
    }

    fn poll_messages(&mut self) {
        let mut messages = Vec::new();

        if let Some(receiver) = &self.receiver {
            while let Ok(message) = receiver.try_recv() {
                messages.push(message);
            }
        }

        for message in messages {
            match message {
                Message::Log(line) => self.push_log(line),

                Message::Progress(written, total) => {
                    self.progress = Some((written, total));
                }

                Message::Built(Ok((path, size))) => {
                    self.job = Job::Idle;

                    self.receiver = None;

                    self.image = Some((path.clone(), size, SystemTime::now()));

                    self.set_status(
                        format!("Image ready: {}", path.display()),
                        false,
                    );

                    self.push_log(format!("image: {} ({})", path.display(), project::human_size(size)));
                }

                Message::Built(Err(error)) => {
                    self.job = Job::Idle;

                    self.receiver = None;

                    self.set_status("The build failed. See the log.", true);

                    self.push_log(error);
                }

                Message::Flashed(Ok(bytes)) => {
                    self.job = Job::Idle;

                    self.receiver = None;

                    self.progress = None;

                    self.set_status(
                        format!(
                            "Done: wrote {} and verified it. Eject the drive and boot it (UEFI).",
                            project::human_size(bytes)
                        ),
                        false,
                    );

                    self.push_log("flash: first megabyte verified");
                }

                Message::Flashed(Err(error)) => {
                    self.job = Job::Idle;

                    self.receiver = None;

                    self.progress = None;

                    if error.contains("administrator") {
                        self.elevation_hint = true;
                    }

                    self.set_status(format!("Flash failed: {error}"), true);

                    self.push_log(format!("flash: {error}"));
                }
            }
        }
    }

    // --------------------------------------------------------
    // Files screen actions
    // --------------------------------------------------------

    fn select_file(&mut self, index: usize) {
        self.selected_file = Some(index);

        let Some(entry) = self.files.get(index) else {
            self.preview.clear();

            return;
        };

        self.preview = preview_of(entry);
    }

    fn add_external_file(&mut self) {
        let Some(source) = rfd::FileDialog::new()
            .set_title("Add a file to the RheniumOS volume")
            .pick_file()
        else {
            return;
        };

        match project::add_existing_file(&source) {
            Ok(path) => {
                self.reload_files();

                let name = path
                    .strip_prefix(project::files_dir())
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");

                if let Some(index) = self.files.iter().position(|entry| entry.relative == name) {
                    self.select_file(index);
                }

                self.set_status(format!("Added {name}. It is included on the next build."), false);
            }

            Err(error) => self.set_status(error, true),
        }
    }

    fn create_text_file(&mut self) {
        let Some(dialog) = self.new_file.as_mut() else {
            return;
        };

        let name = dialog.name.clone();

        let body = dialog.body.clone();

        match project::create_text_file(&name, &body) {
            Ok(path) => {
                self.new_file = None;

                self.reload_files();

                let relative = path
                    .strip_prefix(project::files_dir())
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");

                if let Some(index) = self.files.iter().position(|entry| entry.relative == relative) {
                    self.select_file(index);
                }

                self.set_status(format!("Added {relative}. It is included on the next build."), false);
            }

            Err(error) => {
                if let Some(dialog) = self.new_file.as_mut() {
                    dialog.error = error;
                }
            }
        }
    }

    // --------------------------------------------------------
    // UI
    // --------------------------------------------------------

    fn header(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);

        ui.horizontal(|ui| {
            ui.add_space(8.0);

            ui.label(RichText::new("RheniumOS").size(20.0).strong().color(ACCENT));

            ui.label(RichText::new("USB Installer").size(20.0).strong());

            ui.add_space(18.0);

            if ui
                .selectable_label(self.screen == Screen::Flash, "  Flash  ")
                .clicked()
            {
                self.screen = Screen::Flash;
            }

            if ui
                .selectable_label(self.screen == Screen::Files, "  Additional User Files  ")
                .clicked()
            {
                self.screen = Screen::Files;
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(8.0);

                if ui.button("Refresh drives").clicked() {
                    self.reload_drives();
                }
            });
        });

        ui.add_space(6.0);

        ui.separator();
    }

    fn flash_ui(&mut self, ui: &mut egui::Ui, context: &egui::Context) {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(8.0);

                // ------------------------------------------------
                // Image
                // ------------------------------------------------

                ui.label(RichText::new("1. Build the image").strong());

                ui.add_space(4.0);

                ui.horizontal(|ui| {
                    match &self.image {
                        Some((path, size, modified)) => {
                            ui.label(format!("{}", path.display()));

                            ui.label(
                                RichText::new(format!(
                                    "{} · {}",
                                    project::human_size(*size),
                                    age(*modified)
                                ))
                                .color(MUTED),
                            );
                        }

                        None => {
                            ui.label(RichText::new("No image built yet.").color(WARNING));
                        }
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                self.job == Job::Idle && self.image.is_some(),
                                egui::Button::new("Save image…"),
                            )
                            .clicked()
                        {
                            self.save_image();
                        }

                        if ui
                            .add_enabled(self.job == Job::Idle, egui::Button::new("Build image"))
                            .clicked()
                        {
                            self.start_build(context);
                        }
                    });
                });

                ui.add_space(10.0);

                // ------------------------------------------------
                // Drives
                // ------------------------------------------------

                ui.label(RichText::new("2. Choose a USB drive").strong());

                ui.add_space(4.0);

                egui::Frame::new()
                    .fill(PANEL)
                    .inner_margin(egui::Margin::same(8))
                    .corner_radius(4)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Drive").color(MUTED).monospace());

                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(RichText::new("Model").color(MUTED).monospace());
                                },
                            );
                        });

                        ui.separator();

                        if self.drives.is_empty() {
                            ui.label(
                                RichText::new("No physical drives were found.")
                                    .color(WARNING),
                            );
                        }

                        let drives = self.drives.clone();

                        for drive in &drives {
                            let selected = self.selected_drive == Some(drive.number);

                            let mut flags = Vec::new();

                            if drive.is_system {
                                flags.push("system");
                            }

                            if drive.is_usb() {
                                flags.push("usb");
                            }

                            let suffix = if flags.is_empty() {
                                String::new()
                            } else {
                                format!("  [{}]", flags.join(", "))
                            };

                            let label = format!(
                                "{:>2}   {:<34} {:>7.1} GB   {}{}",
                                drive.number,
                                truncate(&drive.model, 34),
                                drive.size_gb(),
                                drive.bus_name(),
                                suffix
                            );

                            let enabled = drive.is_writable_target();

                            let response = ui.add_enabled(
                                enabled,
                                egui::SelectableLabel::new(selected, RichText::new(label).monospace()),
                            );

                            if response.clicked() {
                                self.selected_drive = Some(drive.number);
                            }

                            if !enabled {
                                response.on_hover_text(
                                    "Only USB drives that do not hold the running system can be written.",
                                );
                            }
                        }
                    });

                ui.add_space(10.0);

                // ------------------------------------------------
                // Write
                // ------------------------------------------------

                ui.label(RichText::new("3. Write the image").strong());

                ui.add_space(4.0);

                let target = self.selected().cloned();

                let can_flash = self.job == Job::Idle
                    && self.image.is_some()
                    && target
                        .as_ref()
                        .map(|drive| drive.is_writable_target())
                        .unwrap_or(false);

                match &target {
                    Some(drive) => {
                        ui.label(format!(
                            "Target: drive {} — {} — {:.1} GB — {}",
                            drive.number,
                            drive.model,
                            drive.size_gb(),
                            drive.bus_name()
                        ));

                        ui.label(
                            RichText::new("Every partition and file on that drive will be erased.")
                                .color(DANGER),
                        );
                    }

                    None => {
                        ui.label(
                            RichText::new("Select a USB drive above.").color(MUTED),
                        );
                    }
                }

                ui.add_space(6.0);

                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            can_flash,
                            egui::Button::new(
                                RichText::new("Flash selected drive")
                                    .strong()
                                    .color(if can_flash { DANGER } else { MUTED }),
                            ),
                        )
                        .clicked()
                    {
                        self.confirm = Some(ConfirmFlash { erase: false });
                    }

                    if self.elevation_hint {
                        if ui
                            .button("Restart as administrator")
                            .on_hover_text("Windows needs an elevated process to write a physical drive.")
                            .clicked()
                        {
                            match drives::relaunch_elevated() {
                                Ok(()) => std::process::exit(0),

                                Err(error) => self.set_status(error, true),
                            }
                        }
                    }
                });

                if let Some((written, total)) = self.progress {
                    ui.add_space(6.0);

                    let fraction = if total == 0 {
                        0.0
                    } else {
                        written as f32 / total as f32
                    };

                    ui.add(
                        egui::ProgressBar::new(fraction)
                            .text(format!(
                                "{} / {}",
                                project::human_size(written),
                                project::human_size(total)
                            ))
                            .desired_width(f32::INFINITY),
                    );
                }

                ui.add_space(10.0);

                // ------------------------------------------------
                // Log
                // ------------------------------------------------

                ui.label(RichText::new("Log").color(MUTED));

                egui::Frame::new()
                    .fill(PANEL)
                    .inner_margin(egui::Margin::same(8))
                    .corner_radius(4)
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(180.0)
                            .stick_to_bottom(true)
                            .show(ui, |ui| {
                                if self.log.is_empty() {
                                    ui.label(
                                        RichText::new("Nothing yet.").color(MUTED).monospace(),
                                    );
                                }

                                for line in &self.log {
                                    ui.label(RichText::new(line).monospace().size(12.0));
                                }
                            });
                    });

                ui.add_space(8.0);
            });
    }

    fn files_ui(&mut self, ui: &mut egui::Ui) {
        // Keep the file manager usable at both the normal window size and
        // when the user narrows the installer window.
        ui.add_space(10.0);

        ui.horizontal_wrapped(|ui| {
            ui.vertical(|ui| {
                ui.label(
                    RichText::new("Additional User Files")
                        .size(18.0)
                        .strong(),
                );
                ui.label(
                    RichText::new("Manage the files that will be included in the next image build.")
                        .color(MUTED),
                );
            });

            ui.add_space(12.0);

            if ui.button("+ New text file").clicked() {
                self.new_file = Some(NewFileDialog {
                    name: String::new(),
                    body: String::new(),
                    error: String::new(),
                });
            }

            if ui.button("Import file…").clicked() {
                self.add_external_file();
            }

            if ui.button("Refresh").clicked() {
                self.reload_files();
            }
        });

        ui.add_space(8.0);

        let total_size = self
            .files
            .iter()
            .fold(0u64, |total, entry| total.saturating_add(entry.size));

        egui::Frame::new()
            .fill(PANEL)
            .inner_margin(egui::Margin::symmetric(10, 7))
            .corner_radius(5)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("{} files", self.files.len()))
                            .strong()
                            .color(ACCENT),
                    );
                    ui.label(RichText::new("·").color(MUTED));
                    ui.label(
                        RichText::new(format!("{} total", project::human_size(total_size)))
                            .color(MUTED),
                    );
                    ui.label(RichText::new("·").color(MUTED));
                    ui.label(
                        RichText::new("Saved under files/ and packed on the next Build image")
                            .color(MUTED),
                    );
                });
            });

        ui.add_space(10.0);

        let available = ui.available_size();
        let compact = available.x < 760.0;
        let panel_height = available.y.max(220.0);

        if compact {
            // In a narrow window, stack the panels so neither becomes cramped.
            let list_height = (panel_height * 0.38).clamp(145.0, 230.0);
            self.file_list_panel(ui, list_height);
            ui.add_space(10.0);
            self.file_preview_panel(ui, (panel_height - list_height - 10.0).max(170.0));
        } else {
            let spacing = ui.spacing().item_spacing.x;
            let column_width = ((available.x - spacing) * 0.5).max(220.0);

            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(column_width, panel_height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| self.file_list_panel(ui, panel_height),
                );

                ui.allocate_ui_with_layout(
                    egui::vec2(column_width, panel_height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| self.file_preview_panel(ui, panel_height),
                );
            });
        }
    }

    fn file_list_panel(&mut self, ui: &mut egui::Ui, panel_height: f32) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("FILES / ").strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new("Select a file to inspect it").color(MUTED).small());
            });
        });

        let body_height = (panel_height - 28.0).max(110.0);
        let files = self.files.clone();
        let selected_file = self.selected_file;
        let mut clicked_file = None;

        egui::Frame::new()
            .fill(PANEL)
            .inner_margin(egui::Margin::same(8))
            .corner_radius(5)
            .show(ui, |ui| {
                ui.set_min_height(body_height);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .max_height(body_height)
                    .show(ui, |ui| {
                        if files.is_empty() {
                            ui.add_space(24.0);
                            ui.vertical_centered(|ui| {
                                ui.label(RichText::new("No files yet").strong());
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new("Use New text file or Import file to add content.")
                                        .color(MUTED),
                                );
                            });
                        } else {
                            for (index, entry) in files.iter().enumerate() {
                                let selected = selected_file == Some(index);
                                let row_height = 30.0;
                                let width = ui.available_width();
                                let size_width = 72.0;
                                let name_width = (width - size_width - 8.0).max(40.0);

                                ui.horizontal(|ui| {
                                    let response = ui.add_sized(
                                        [name_width, row_height],
                                        egui::SelectableLabel::new(
                                            selected,
                                            RichText::new(&entry.relative).monospace(),
                                        ),
                                    );
                                    if response.clicked() {
                                        clicked_file = Some(index);
                                    }
                                    response.on_hover_text(&entry.relative);

                                    ui.allocate_ui_with_layout(
                                        egui::vec2(size_width, row_height),
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.label(
                                                RichText::new(project::human_size(entry.size))
                                                    .color(MUTED)
                                                    .monospace()
                                                    .small(),
                                            );
                                        },
                                    );
                                });
                            }
                        }
                    });
            });

        if let Some(index) = clicked_file {
            self.select_file(index);
        }
    }

    fn file_preview_panel(&mut self, ui: &mut egui::Ui, panel_height: f32) {
        ui.label(RichText::new("PREVIEW").strong());

        let body_height = (panel_height - 28.0).max(110.0);
        let selected_entry = self
            .selected_file
            .and_then(|index| self.files.get(index))
            .cloned();

        egui::Frame::new()
            .fill(PANEL)
            .inner_margin(egui::Margin::same(8))
            .corner_radius(5)
            .show(ui, |ui| {
                ui.set_min_height(body_height);

                if let Some(entry) = selected_entry {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(&entry.relative).strong().monospace());
                        ui.label(
                            RichText::new(format!("· {}", project::human_size(entry.size)))
                                .color(MUTED),
                        );
                    });
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(4.0);

                    let editor_height = (body_height - 58.0).max(80.0);
                    ui.add_sized(
                        [ui.available_width(), editor_height],
                        egui::TextEdit::multiline(&mut self.preview)
                            .font(egui::TextStyle::Monospace)
                            .desired_width(f32::INFINITY)
                            .interactive(false),
                    );

                    if entry.size > PREVIEW_LIMIT as u64 {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!(
                                "Preview limited to {}.",
                                project::human_size(PREVIEW_LIMIT as u64)
                            ))
                            .color(MUTED)
                            .small(),
                        );
                    }
                } else {
                    ui.add_space(28.0);
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new("Nothing selected").strong());
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("Choose a file from the list to preview its contents.")
                                .color(MUTED),
                        );
                    });
                }
            });
    }

    fn dialogs(&mut self, context: &egui::Context) {
        // ----------------------------------------------------
        // New text file
        // ----------------------------------------------------

        if self.new_file.is_some() {
            let mut create = false;

            let mut cancel = false;

            if let Some(dialog) = self.new_file.as_mut() {
                egui::Window::new("New text file")
                    .collapsible(false)
                    .resizable(false)
                    .show(context, |ui| {
                        ui.label(
                            RichText::new(
                                "The file is created in files/ and packed into the image on the next build.",
                            )
                            .color(MUTED),
                        );

                        ui.add_space(6.0);

                        egui::Grid::new("new_file_name")
                            .num_columns(2)
                            .spacing([12.0, 6.0])
                            .show(ui, |ui| {
                                ui.label("File name");

                                ui.add(
                                    egui::TextEdit::singleline(&mut dialog.name)
                                        .hint_text("NOTES.TXT")
                                        .desired_width(280.0),
                                );

                                ui.end_row();
                            });

                        ui.add_space(6.0);

                        ui.label("Contents");

                        ui.add(
                            egui::TextEdit::multiline(&mut dialog.body)
                                .font(egui::TextStyle::Monospace)
                                .desired_rows(12)
                                .desired_width(520.0),
                        );

                        if !dialog.error.is_empty() {
                            ui.add_space(4.0);

                            ui.colored_label(DANGER, &dialog.error);
                        }

                        ui.add_space(8.0);

                        ui.horizontal(|ui| {
                            if ui.button("Create file").clicked() {
                                create = true;
                            }

                            if ui.button("Cancel").clicked() {
                                cancel = true;
                            }
                        });
                    });
            }

            if cancel {
                self.new_file = None;
            }

            if create {
                self.create_text_file();
            }
        }

        // ----------------------------------------------------
        // Confirm erase
        // ----------------------------------------------------

        if self.confirm.is_some() {
            let mut write = false;

            let mut cancel = false;

            let target = self.selected().cloned();

            if let (Some(confirm), Some(drive)) = (self.confirm.as_mut(), target) {
                egui::Window::new("Erase the drive?")
                    .collapsible(false)
                    .resizable(false)
                    .show(context, |ui| {
                        ui.label(format!(
                            "Drive {} — {} — {:.1} GB",
                            drive.number,
                            drive.model,
                            drive.size_gb()
                        ));

                        ui.add_space(6.0);

                        ui.colored_label(
                            DANGER,
                            "This erases every partition and file on that drive. This cannot be undone.",
                        );

                        ui.add_space(8.0);

                        ui.checkbox(
                            &mut confirm.erase,
                            "I understand the drive will be erased",
                        );

                        ui.add_space(8.0);

                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    confirm.erase,
                                    egui::Button::new(
                                        RichText::new("Erase and write").color(DANGER),
                                    ),
                                )
                                .clicked()
                            {
                                write = true;
                            }

                            if ui.button("Cancel").clicked() {
                                cancel = true;
                            }
                        });
                    });
            }

            if write {
                self.confirm = None;

                self.start_flash(context);
            }

            if cancel {
                self.confirm = None;
            }
        }
    }

    fn save_image(&mut self) {
        let Some((image, _, _)) = self.image.clone() else {
            return;
        };

        let Some(destination) = rfd::FileDialog::new()
            .set_title("Save the RheniumOS image")
            .set_file_name("rhenium-usb.img")
            .add_filter("Disk image", &["img", "raw", "bin"])
            .save_file()
        else {
            return;
        };

        match project::save_image(&image, &destination) {
            Ok(()) => self.set_status(format!("Saved {}", destination.display()), false),

            Err(error) => self.set_status(error, true),
        }
    }
}

// ============================================================
// eframe
// ============================================================

impl eframe::App for App {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_messages();

        if self.job != Job::Idle {
            context.request_repaint_after(Duration::from_millis(120));
        }

        egui::TopBottomPanel::top("header").show(context, |ui| self.header(ui));

        egui::TopBottomPanel::bottom("status").show(context, |ui| {
            ui.add_space(2.0);

            ui.horizontal(|ui| {
                ui.add_space(8.0);

                if self.status.is_empty() {
                    ui.label(RichText::new("Ready.").color(MUTED));
                } else if self.status_is_error {
                    ui.colored_label(DANGER, &self.status);
                } else {
                    ui.colored_label(ACCENT, &self.status);
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(8.0);

                    if self.job != Job::Idle {
                        ui.spinner();

                        ui.label(
                            RichText::new(match self.job {
                                Job::Building => "Building…",
                                Job::Flashing => "Writing…",
                                Job::Idle => "",
                            })
                            .color(MUTED),
                        );
                    }
                });
            });

            ui.add_space(2.0);
        });

        egui::CentralPanel::default().show(context, |ui| match self.screen {
            Screen::Flash => self.flash_ui(ui, context),

            Screen::Files => self.files_ui(ui),
        });

        self.dialogs(context);
    }
}

// ============================================================
// Preview helpers
// ============================================================

fn preview_of(entry: &project::FileEntry) -> String {
    match project::read_text(&entry.path, PREVIEW_LIMIT) {
        Ok(text) => {
            let control = text
                .chars()
                .filter(|character| {
                    character.is_control() && !matches!(character, '\n' | '\r' | '\t')
                })
                .count();

            if control > 8 {
                format!(
                    "(binary file — {} — {} bytes)",
                    entry.relative, entry.size
                )
            } else {
                text
            }
        }

        Err(error) => format!("(could not read the file: {error})"),
    }
}

fn truncate(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_string();
    }

    let mut result: String = text.chars().take(width.saturating_sub(1)).collect();

    result.push('…');

    result
}

fn age(modified: SystemTime) -> String {
    let Ok(elapsed) = modified.elapsed() else {
        return "just now".into();
    };

    let seconds = elapsed.as_secs();

    if seconds < 60 {
        format!("{seconds}s ago")
    } else if seconds < 3600 {
        format!("{}m ago", seconds / 60)
    } else if seconds < 86_400 {
        format!("{}h ago", seconds / 3600)
    } else {
        format!("{}d ago", seconds / 86_400)
    }
}

// ============================================================
// Command line modes
// ============================================================

fn print_help() {
    println!("RheniumOS USB Installer");
    println!();
    println!("  makeusb               open the graphical installer");
    println!("  makeusb --list        list physical drives");
    println!("  makeusb --files       list the files packed into the image");
    println!("  makeusb --build       build the image and print its path");
    println!("  makeusb --self-test   run non-destructive checks");
}

fn list_drives_cli() {
    let drives = drives::list_drives();

    if drives.is_empty() {
        println!("No physical drives found.");

        return;
    }

    println!("Physical drives:");

    for drive in drives {
        let mut flags = Vec::new();

        if drive.is_system {
            flags.push("system");
        }

        if drive.is_usb() {
            flags.push("usb");
        }

        let suffix = if flags.is_empty() {
            String::new()
        } else {
            format!(" [{}]", flags.join(", "))
        };

        println!(
            "  {:>2}  {:<40} {:>8.1} GB  {}{}",
            drive.number,
            drive.model,
            drive.size_gb(),
            drive.bus_name(),
            suffix
        );
    }
}

fn list_files_cli() {
    match project::list_files() {
        Ok(files) => {
            for entry in files {
                println!(
                    "{:<40} {}",
                    entry.relative,
                    project::human_size(entry.size)
                );
            }
        }

        Err(error) => {
            eprintln!("Could not read files/: {error}");

            std::process::exit(1);
        }
    }
}

fn build_cli() {
    match project::build_image() {
        Ok((path, size, _)) => println!("{} ({})", path.display(), project::human_size(size)),

        Err(error) => {
            eprintln!("{error}");

            std::process::exit(1);
        }
    }
}

fn self_test() -> i32 {
    let mut failures = 0;

    let mut check = |name: &str, ok: bool, detail: String| {
        println!("  [{}] {name}: {detail}", if ok { "PASS" } else { "FAIL" });

        if !ok {
            failures += 1;
        }
    };

    println!("makeusb self-test");

    let root = project::project_root();

    check(
        "project root",
        root.join("Cargo.toml").is_file() && root.join("files").is_dir(),
        root.display().to_string(),
    );

    match project::list_files() {
        Ok(files) => check(
            "files/ listing",
            files.len() >= 3,
            format!("{} files", files.len()),
        ),

        Err(error) => check("files/ listing", false, error.to_string()),
    }

    let drives = drives::list_drives();

    println!(
        "  [INFO] drives: {} found{}",
        drives.len(),
        drives
            .iter()
            .filter(|drive| drive.is_usb())
            .count()
            .pipe(|count| format!(", {count} USB"))
    );

    // ----------------------------------------------------
    // Adding files, in a throw-away directory so files/ is
    // never touched by the self-test.
    // ----------------------------------------------------

    let temporary = project::project_root()
        .join("target")
        .join("makeusb-self-test");

    let _ = std::fs::remove_dir_all(&temporary);

    let first = project::create_text_file_in(&temporary, "NOTES", "hello from makeusb");

    let second = project::create_text_file_in(&temporary, "NOTES", "second");

    check(
        "add text file",
        matches!((&first, &second),
            (Ok(a), Ok(b)) if a.file_name().is_some_and(|name| name == "NOTES.TXT")
                && b.file_name().is_some_and(|name| name == "NOTES_1.TXT")
                && std::fs::read_to_string(a).map(|text| text == "hello from makeusb").unwrap_or(false)),
        format!("{first:?} / {second:?}"),
    );

    let source = temporary.join("payload.bin");

    let copied = std::fs::write(&source, [0u8, 1, 2, 3]).map_err(|error| error.to_string());

    let copied = copied.and_then(|_| project::add_existing_file_in(&temporary, &source));

    check(
        "add existing file",
        matches!(&copied, Ok(path) if std::fs::read(path).map(|data| data.len() == 4).unwrap_or(false)),
        format!("{copied:?}"),
    );

    let _ = std::fs::remove_dir_all(&temporary);

    let system = DriveInfo {
        number: 0,
        model: "self-test".into(),
        bus: "USB".into(),
        size: 0,
        is_system: true,
    };

    let refused = drives::flash_image(
        &root.join("does-not-exist.img"),
        &system,
        &mut |_, _| {},
    );

    check(
        "system disk is refused",
        matches!(refused, Err(drives::FlashError::SystemDisk)),
        format!("{refused:?}"),
    );

    println!();

    if failures == 0 {
        println!("All self-test checks passed.");

        0
    } else {
        println!("{failures} self-test check(s) failed.");

        1
    }
}

trait Pipe: Sized {
    fn pipe<T>(self, function: impl FnOnce(Self) -> T) -> T {
        function(self)
    }
}

impl<T> Pipe for T {}

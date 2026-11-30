#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod theme;

const THEME_APP: &str = "Basic System Dashboard";

use eframe::egui::{self, Align, Frame, Layout, RichText};
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use sysinfo::{DiskRefreshKind, Disks, Networks, ProcessRefreshKind, ProcessesToUpdate, System};

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
const HISTORY: Duration = Duration::from_secs(60);

struct ResourceWidget {
    system: System,
    last_refresh: Instant,
    cpu: f32,
    ram_percent: f32,
    used_gib: f64,
    total_gib: f64,
    history: VecDeque<(Instant, [f32; 2])>,
    show_cpu: bool,
    show_ram: bool,
    show_disk: bool,
    show_network: bool,
    show_free: bool,
    processes_open: bool,
    process_rows: Vec<(String, f32)>,
    networks: Option<Networks>,
    disks: Option<Disks>,
    network_rate: Option<[f64; 2]>,
    disk_rate: Option<[f64; 2]>,
    free_space: Option<f64>,
    window_height: f32,
}

impl ResourceWidget {
    fn new(context: &eframe::CreationContext<'_>) -> Self {
        theme::load(&context.egui_ctx, THEME_APP);
        let mut system = System::new().expect("Windows system metrics are unavailable");
        system.refresh_cpu_usage();
        system.refresh_memory();
        system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_cpu(),
        );
        Self {
            system,
            last_refresh: Instant::now(),
            cpu: 0.0,
            ram_percent: 0.0,
            used_gib: 0.0,
            total_gib: 0.0,
            history: VecDeque::new(),
            show_cpu: true,
            show_ram: true,
            show_disk: false,
            show_network: false,
            show_free: false,
            processes_open: false,
            process_rows: Vec::new(),
            networks: None,
            disks: None,
            network_rate: None,
            disk_rate: None,
            free_space: None,
            window_height: 176.0,
        }
    }

    fn refresh(&mut self) {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_refresh);
        if elapsed < Duration::from_secs(1) {
            return;
        }
        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        let previous_cpu = self.cpu;
        self.cpu = self.system.global_cpu_usage().clamp(0.0, 100.0);
        let used = self.system.used_memory();
        let total = self.system.total_memory();
        self.ram_percent = if total == 0 {
            0.0
        } else {
            (used as f64 / total as f64 * 100.0) as f32
        };
        self.used_gib = used as f64 / GIB;
        self.total_gib = total as f64 / GIB;
        if !self.history.is_empty() && self.cpu >= 35.0 && self.cpu - previous_cpu >= 25.0 {
            self.processes_open = true;
        }
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_cpu(),
        );
        if self.processes_open {
            let cores = self.system.cpus().len().max(1) as f32;
            self.process_rows = self
                .system
                .processes()
                .values()
                .filter(|process| process.pid().as_u32() != 0 && process.cpu_usage() > 0.0)
                .map(|process| {
                    (
                        process.name().to_string_lossy().into_owned(),
                        (process.cpu_usage() / cores).min(100.0),
                    )
                })
                .collect();
            self.process_rows.sort_by(|a, b| b.1.total_cmp(&a.1));
            self.process_rows.truncate(5);
        }
        self.history.push_back((now, [self.cpu, self.ram_percent]));
        while self
            .history
            .front()
            .is_some_and(|(time, _)| now.duration_since(*time) > HISTORY)
        {
            self.history.pop_front();
        }
        self.sample_optional(elapsed.as_secs_f64());
        self.last_refresh = now;
    }

    fn sample_optional(&mut self, seconds: f64) {
        if self.show_network {
            if let Some(networks) = self.networks.as_mut() {
                networks.refresh(true);
                self.network_rate = (!networks.is_empty()).then(|| {
                    networks.values().fold([0.0, 0.0], |sum, data| {
                        [
                            sum[0] + data.received() as f64 / seconds,
                            sum[1] + data.transmitted() as f64 / seconds,
                        ]
                    })
                });
            } else {
                self.networks = Networks::new_with_refreshed_list().ok();
            }
        } else {
            self.networks = None;
            self.network_rate = None;
        }
        if self.show_disk || self.show_free {
            let refresh = DiskRefreshKind::nothing().with_storage();
            let refresh = if self.show_disk {
                refresh.with_io_usage()
            } else {
                refresh
            };
            let had_disks = self.disks.is_some();
            if let Some(disks) = self.disks.as_mut() {
                disks.refresh_specifics(true, refresh);
            } else {
                self.disks = Disks::new_with_refreshed_list_specifics(refresh).ok();
            }
            let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
            let mount = format!("{drive}\\");
            let disk = self.disks.as_ref().and_then(|disks| {
                disks.iter().find(|disk| {
                    disk.mount_point()
                        .to_string_lossy()
                        .eq_ignore_ascii_case(&mount)
                })
            });
            self.free_space = disk.map(|disk| disk.available_space() as f64 / GIB);
            self.disk_rate = disk
                .filter(|_| self.show_disk && had_disks)
                .and_then(|disk| {
                    let io = disk.usage();
                    (io.total_read_bytes > 0 || io.total_written_bytes > 0).then_some([
                        io.read_bytes as f64 / seconds,
                        io.written_bytes as f64 / seconds,
                    ])
                });
        } else {
            self.disks = None;
            self.free_space = None;
            self.disk_rate = None;
        }
    }
}

fn graph(
    ui: &mut egui::Ui,
    history: &VecDeque<(Instant, [f32; 2])>,
    index: usize,
    color: egui::Color32,
) {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3, ui.visuals().extreme_bg_color);
    if let Some((latest, _)) = history.back() {
        let mut points = Vec::new();
        for (time, values) in history {
            let age = latest.duration_since(*time).as_secs_f32() / HISTORY.as_secs_f32();
            points.push(egui::pos2(
                rect.right() - age * rect.width(),
                rect.bottom() - values[index] / 100.0 * rect.height(),
            ));
        }
        if points.len() > 1 {
            painter.add(egui::Shape::line(points, egui::Stroke::new(1.5, color)));
        }
    }
    response.on_hover_text("Son 60 saniye · %0–100");
}

fn rate(value: Option<[f64; 2]>, left: &str, right: &str) -> String {
    value.map_or_else(
        || "Ölçüm yok".into(),
        |[a, b]| format!("{left} {:.1}  {right} {:.1} KiB/sn", a / 1024.0, b / 1024.0),
    )
}

impl eframe::App for ResourceWidget {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let colors = theme::colors(ui.ctx());
        self.refresh();
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        ui.painter()
            .rect_filled(ui.max_rect(), 0, colors.background);
        Frame::new()
            .fill(colors.background)
            .inner_margin(egui::Margin::symmetric(12, 7))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let title = ui.add(
                        egui::Label::new(
                            RichText::new("SYSTEM MONITOR")
                                .size(13.0)
                                .strong()
                                .color(colors.text),
                        )
                        .sense(egui::Sense::drag()),
                    );
                    if title.drag_started() {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(RichText::new("X").color(colors.muted))
                                    .frame(false),
                            )
                            .clicked()
                        {
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        ui.menu_button("Görünüm", |ui| {
                            egui::ScrollArea::vertical()
                                .id_salt("appearance-options")
                                .max_height((ui.ctx().viewport_rect().height() - 50.0).max(45.0))
                                .show(ui, |ui| {
                                    theme::picker(ui, THEME_APP, "Tema");
                                    ui.separator();
                                    ui.checkbox(&mut self.show_cpu, "CPU");
                                    ui.checkbox(&mut self.show_ram, "RAM");
                                    ui.checkbox(&mut self.show_disk, "Sistem diski etkinliği");
                                    ui.checkbox(&mut self.show_network, "Ağ hızı");
                                    ui.checkbox(&mut self.show_free, "Sistem diskinde boş alan");
                                    ui.checkbox(
                                        &mut self.processes_open,
                                        "En çok CPU kullanan işlemler",
                                    );
                                });
                        });
                    });
                });
                ui.add_space(9.0);
                if self.show_cpu {
                    ui.label(
                        RichText::new(format!("CPU   {:5.1}%", self.cpu))
                            .size(13.0)
                            .color(colors.text),
                    );
                    graph(ui, &self.history, 0, colors.accent);
                    ui.add_space(6.0);
                }
                if self.show_ram {
                    ui.label(
                        RichText::new(format!(
                            "RAM   {:5.1}%   ({:.1} / {:.1} GB)",
                            self.ram_percent, self.used_gib, self.total_gib
                        ))
                        .size(13.0)
                        .color(colors.text),
                    );
                    graph(ui, &self.history, 1, colors.secondary_text);
                }
                if self.show_disk {
                    ui.label(format!("Disk  {}", rate(self.disk_rate, "Oku", "Yaz")));
                }
                if self.show_network {
                    ui.label(format!("Ağ  {}", rate(self.network_rate, "↓", "↑")));
                }
                if self.show_free {
                    ui.label(self.free_space.map_or_else(
                        || "Disk boş alanı  Ölçüm yok".into(),
                        |space| format!("Disk boş alanı  {space:.1} GiB"),
                    ));
                }
                ui.add_space(7.0);
                if ui
                    .selectable_label(self.processes_open, "En çok CPU kullanan işlemler")
                    .clicked()
                {
                    self.processes_open = !self.processes_open;
                }
                if self.processes_open {
                    if self.process_rows.is_empty() {
                        ui.weak("İşlem örneği bekleniyor…");
                    }
                    for (name, percent) in &self.process_rows {
                        ui.add(egui::Label::new(format!("{percent:4.1}%  {name}")).truncate());
                    }
                }
            });
        let height = (ui.min_rect().bottom() - ui.max_rect().top() + 2.0)
            .max(58.0)
            .ceil();
        if (height - self.window_height).abs() > 1.0 {
            self.window_height = height;
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(300.0, height)));
        }
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([300.0, 176.0])
            .with_resizable(false)
            .with_decorations(false)
            .with_always_on_top(),
        ..Default::default()
    };
    eframe::run_native(
        "System Resource Widget",
        options,
        Box::new(|context| Ok(Box::new(ResourceWidget::new(context)))),
    )
}

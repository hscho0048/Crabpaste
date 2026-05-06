use crate::lang::Lang;
use crate::tray::TrayHandle;
use anyhow::Result;
use crabpaste_core::types::{
    DiscoveredPeer, GeneratePairCodeRequest, LocalAgentInfo, PairCodeResponse, PreferenceUpdate,
    TrustedPeer,
};
use crabpaste_core::util::now_epoch_s;
use crabpaste_core::ClipboardNotification;
use crabpaste_core::{AppRuntime, RunningAgent};
use crossbeam_channel::{Receiver, Sender};
use eframe::egui;
use std::collections::VecDeque;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::runtime::{Handle, Runtime};

#[derive(Debug, Clone, Default)]
struct UiSnapshot {
    local_info: Option<LocalAgentInfo>,
    active_pair_code: Option<PairCodeResponse>,
    discovered: Vec<DiscoveredPeer>,
    peers: Vec<TrustedPeer>,
}

enum AppEvent {
    Snapshot(Box<UiSnapshot>),
    Status(String),
}

pub struct CrabpasteGuiApp {
    _runtime_guard: Arc<Runtime>,
    _agent: RunningAgent,
    _tray: Option<TrayHandle>,
    handle: Handle,
    runtime: AppRuntime,
    events_tx: Sender<AppEvent>,
    events_rx: Receiver<AppEvent>,
    snapshot: UiSnapshot,
    pair_target_input: String,
    pair_code_input: String,
    pair_ttl_secs: String,
    settings_initialized: bool,
    settings_device_name: String,
    settings_poll_ms: String,
    settings_allow_images: bool,
    logs: VecDeque<String>,
    exit_requested: Arc<AtomicBool>,
    lang: Lang,
}

fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();

    // Load Malgun Gothic for Korean support on Windows
    #[cfg(target_os = "windows")]
    if let Ok(data) = std::fs::read("C:\\Windows\\Fonts\\malgun.ttf") {
        fonts
            .font_data
            .insert("malgun".to_owned(), egui::FontData::from_owned(data).into());
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .push("malgun".to_owned());
        fonts
            .families
            .entry(egui::FontFamily::Monospace)
            .or_default()
            .push("malgun".to_owned());
    }

    ctx.set_fonts(fonts);
}

impl CrabpasteGuiApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        runtime_guard: Arc<Runtime>,
        agent: RunningAgent,
    ) -> Self {
        setup_fonts(&cc.egui_ctx);

        let handle = runtime_guard.handle().clone();
        let runtime = agent.runtime();
        let (events_tx, events_rx) = crossbeam_channel::unbounded();
        let exit_requested = Arc::new(AtomicBool::new(false));
        let lang = Lang::default();

        spawn_snapshot_loop(
            handle.clone(),
            runtime.clone(),
            events_tx.clone(),
            cc.egui_ctx.clone(),
        );

        spawn_notification_listener(handle.clone(), runtime.subscribe_clipboard_events(), lang);

        let mut logs = VecDeque::new();
        logs.push_back(lang.gui_started().to_string());
        logs.push_back(lang.minimize_to_tray_notice().to_string());

        let tray = match TrayHandle::spawn(
            handle.clone(),
            runtime.clone(),
            cc.egui_ctx.clone(),
            exit_requested.clone(),
        ) {
            Ok(tray) => Some(tray),
            Err(err) => {
                logs.push_back(lang.tray_init_failed(&err.to_string()));
                None
            }
        };

        Self {
            _runtime_guard: runtime_guard,
            _agent: agent,
            _tray: tray,
            handle,
            runtime,
            events_tx,
            events_rx,
            snapshot: UiSnapshot::default(),
            pair_target_input: String::new(),
            pair_code_input: String::new(),
            pair_ttl_secs: "300".to_string(),
            settings_initialized: false,
            settings_device_name: String::new(),
            settings_poll_ms: "600".to_string(),
            settings_allow_images: true,
            logs,
            exit_requested,
            lang,
        }
    }

    fn push_log(&mut self, message: impl Into<String>) {
        self.logs.push_back(message.into());
        while self.logs.len() > 12 {
            self.logs.pop_front();
        }
    }

    fn drain_events(&mut self) {
        while let Ok(event) = self.events_rx.try_recv() {
            match event {
                AppEvent::Snapshot(snapshot) => {
                    if !self.settings_initialized {
                        if let Some(info) = &snapshot.local_info {
                            self.settings_device_name = info.device.device_name.clone();
                            self.settings_poll_ms = info.poll_interval_ms.to_string();
                            self.settings_allow_images = info.device.supports_images;
                            self.settings_initialized = true;
                        }
                    }
                    self.snapshot = *snapshot;
                }
                AppEvent::Status(message) => self.push_log(message),
            }
        }
    }

    fn request_refresh(&self, ctx: &egui::Context) {
        spawn_snapshot_once(
            self.handle.clone(),
            self.runtime.clone(),
            self.events_tx.clone(),
            ctx.clone(),
        );
    }

    fn spawn_result_action<F>(&self, ctx: &egui::Context, fut: F)
    where
        F: Future<Output = Result<String>> + Send + 'static,
    {
        let tx = self.events_tx.clone();
        let ctx = ctx.clone();
        let runtime = self.runtime.clone();
        let lang = self.lang;
        self.handle.spawn(async move {
            let message = match fut.await {
                Ok(message) => message,
                Err(err) => lang.error_prefix(&err.to_string()),
            };
            let _ = tx.send(AppEvent::Status(message));
            let snapshot = collect_snapshot(runtime).await;
            let _ = tx.send(AppEvent::Snapshot(Box::new(snapshot)));
            ctx.request_repaint();
        });
    }

    fn render_toolbar(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui.button(self.lang.btn_generate_pair_code()).clicked() {
                let ttl = self.pair_ttl_secs.trim().parse::<u64>().unwrap_or(300);
                let runtime = self.runtime.clone();
                let lang = self.lang;
                self.spawn_result_action(ctx, async move {
                    let code = runtime
                        .generate_pair_code(GeneratePairCodeRequest {
                            ttl_secs: Some(ttl),
                        })
                        .await;
                    Ok(lang.pair_code_generated(&code.code))
                });
            }

            if ui.button(self.lang.btn_refresh()).clicked() {
                self.request_refresh(ctx);
            }

            if ui.button(self.lang.btn_hide_to_tray()).clicked() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }

            if ui.button(self.lang.btn_exit()).clicked() {
                self.exit_requested.store(true, Ordering::SeqCst);
                ctx.request_repaint();
            }

            ui.separator();
            ui.label(self.lang.ttl_label());
            ui.add(
                egui::TextEdit::singleline(&mut self.pair_ttl_secs)
                    .desired_width(72.0)
                    .hint_text("300"),
            );

            ui.separator();
            if ui.button(self.lang.toggle_label()).clicked() {
                self.lang = match self.lang {
                    Lang::Ko => Lang::En,
                    Lang::En => Lang::Ko,
                };
            }
        });
    }

    fn render_local_card(&self, ui: &mut egui::Ui) {
        ui.group(|ui| {
            ui.heading(self.lang.heading_my_device());
            if let Some(info) = &self.snapshot.local_info {
                ui.horizontal(|ui| {
                    ui.label(self.lang.lbl_name());
                    ui.monospace(&info.device.device_name);
                });
                ui.horizontal(|ui| {
                    ui.label("ID:");
                    ui.monospace(&info.device.device_id);
                });
                ui.horizontal(|ui| {
                    ui.label(self.lang.lbl_local_api());
                    ui.monospace(format!("http://127.0.0.1:{}", info.device.listen_port));
                });
                ui.horizontal(|ui| {
                    ui.label(self.lang.lbl_listening());
                    ui.monospace(&info.bind_addr);
                });
                ui.horizontal(|ui| {
                    ui.label(self.lang.lbl_image_sharing());
                    ui.monospace(if info.device.supports_images {
                        self.lang.on()
                    } else {
                        self.lang.off()
                    });
                });
                ui.horizontal(|ui| {
                    ui.label(self.lang.lbl_poll_interval());
                    ui.monospace(format!("{} ms", info.poll_interval_ms));
                });
                if let Some(code) = &self.snapshot.active_pair_code {
                    let remaining = code.expires_at_epoch_s.saturating_sub(now_epoch_s());
                    ui.separator();
                    ui.label(self.lang.lbl_active_pair_code());
                    ui.monospace(self.lang.pair_code_display(&code.code, remaining));
                }
            } else {
                ui.label(self.lang.loading_status());
            }
        });
    }

    fn render_pairing_section(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        ui.group(|ui| {
            ui.heading(self.lang.heading_pair_new_device());
            ui.label(self.lang.pair_target_hint_label());
            ui.horizontal(|ui| {
                ui.label(self.lang.lbl_target());
                ui.add(
                    egui::TextEdit::singleline(&mut self.pair_target_input)
                        .desired_width(280.0)
                        .hint_text(self.lang.target_placeholder()),
                );
            });
            ui.horizontal(|ui| {
                ui.label(self.lang.lbl_code());
                ui.add(
                    egui::TextEdit::singleline(&mut self.pair_code_input)
                        .desired_width(120.0)
                        .hint_text(self.lang.code_placeholder()),
                );
                if ui.button(self.lang.btn_pair()).clicked() {
                    let target = self.pair_target_input.trim().to_string();
                    let code = self.pair_code_input.trim().to_string();
                    if target.is_empty() || code.is_empty() {
                        let msg = self.lang.enter_target_and_code().to_string();
                        self.push_log(msg);
                    } else {
                        let runtime = self.runtime.clone();
                        let lang = self.lang;
                        self.spawn_result_action(ctx, async move {
                            let response = runtime
                                .pair_outbound(crabpaste_core::types::OutboundPairRequest {
                                    target,
                                    code,
                                })
                                .await?;
                            Ok(lang.paired_with(&response.responder_card.device_name))
                        });
                    }
                }
            });
        });
    }

    fn render_discovered_devices(&mut self, ui: &mut egui::Ui) {
        ui.group(|ui| {
            ui.heading(self.lang.heading_discovered_devices());
            if self.snapshot.discovered.is_empty() {
                ui.label(self.lang.no_devices_discovered());
                return;
            }

            for device in self.snapshot.discovered.clone() {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(&device.device_name);
                    ui.monospace(format!("{}:{}", device.host, device.port));
                    ui.label(if device.supports_images {
                        self.lang.image_support()
                    } else {
                        self.lang.text_only()
                    });
                    if ui.button(self.lang.btn_set_as_target()).clicked() {
                        self.pair_target_input = discovered_endpoint(&device);
                    }
                });
                ui.monospace(format!("id: {}", device.device_id));
                if !device.addresses.is_empty() {
                    ui.label(format!("ips: {}", device.addresses.join(", ")));
                }
                ui.separator();
            }
        });
    }

    fn render_paired_devices(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        ui.group(|ui| {
            ui.heading(self.lang.heading_paired_devices());
            if self.snapshot.peers.is_empty() {
                ui.label(self.lang.no_paired_devices());
                return;
            }

            for peer in self.snapshot.peers.clone() {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(&peer.device_name);
                    ui.monospace(format!("port {}", peer.port));
                    ui.label(if peer.supports_images {
                        self.lang.image_support()
                    } else {
                        self.lang.text_only()
                    });
                    if ui.button(self.lang.btn_delete()).clicked() {
                        let runtime = self.runtime.clone();
                        let device_id = peer.device_id.clone();
                        self.spawn_result_action(ctx, async move {
                            let status = runtime.remove_peer(&device_id).await?;
                            Ok(status.message)
                        });
                    }
                });
                ui.monospace(format!("id: {}", peer.device_id));
                if let Some(host_hint) = &peer.host_hint {
                    ui.label(format!("host hint: {host_hint}"));
                }
                ui.separator();
            }
        });
    }

    fn render_settings(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        ui.group(|ui| {
            ui.heading(self.lang.heading_local_settings());
            ui.label(self.lang.settings_description());
            ui.horizontal(|ui| {
                ui.label(self.lang.lbl_device_name());
                ui.add(
                    egui::TextEdit::singleline(&mut self.settings_device_name).desired_width(240.0),
                );
            });
            ui.horizontal(|ui| {
                ui.label(self.lang.lbl_poll_interval_ms());
                ui.add(egui::TextEdit::singleline(&mut self.settings_poll_ms).desired_width(120.0));
            });
            ui.checkbox(
                &mut self.settings_allow_images,
                self.lang.checkbox_enable_images(),
            );
            if ui.button(self.lang.btn_save_settings()).clicked() {
                let poll_interval_ms = match self.settings_poll_ms.trim().parse::<u64>() {
                    Ok(value) => value,
                    Err(_) => {
                        let msg = self.lang.poll_interval_must_be_number().to_string();
                        self.push_log(msg);
                        return;
                    }
                };

                let device_name = self.settings_device_name.clone();
                let allow_images = self.settings_allow_images;
                let runtime = self.runtime.clone();
                self.spawn_result_action(ctx, async move {
                    let status = runtime
                        .update_local_preferences(PreferenceUpdate {
                            device_name: Some(device_name),
                            poll_interval_ms: Some(poll_interval_ms),
                            allow_images: Some(allow_images),
                            ..PreferenceUpdate::default()
                        })
                        .await?;
                    Ok(status.message)
                });
            }
        });
    }

    fn render_logs(&self, ui: &mut egui::Ui) {
        ui.group(|ui| {
            ui.heading(self.lang.heading_recent_status());
            if self.logs.is_empty() {
                ui.label(self.lang.no_messages_yet());
                return;
            }

            for message in self.logs.iter().rev() {
                ui.label(message);
            }
        });
    }
}

fn discovered_endpoint(device: &DiscoveredPeer) -> String {
    let host = device
        .addresses
        .first()
        .cloned()
        .unwrap_or_else(|| device.host.clone());
    format!("{host}:{}", device.port)
}

impl eframe::App for CrabpasteGuiApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_millis(500));
        self.drain_events();

        // If exit was explicitly requested, send Close every frame until the window actually closes
        if self.exit_requested.load(Ordering::SeqCst) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        egui::TopBottomPanel::top("toolbar").show(ctx, |ui| {
            self.render_toolbar(ctx, ui);
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    self.render_local_card(ui);
                    ui.add_space(8.0);
                    self.render_pairing_section(ctx, ui);
                    ui.add_space(8.0);
                    self.render_discovered_devices(ui);
                    ui.add_space(8.0);
                    self.render_paired_devices(ctx, ui);
                    ui.add_space(8.0);
                    self.render_settings(ctx, ui);
                    ui.add_space(8.0);
                    self.render_logs(ui);
                });
        });
    }
}

impl Drop for CrabpasteGuiApp {
    fn drop(&mut self) {
        self.exit_requested.store(true, Ordering::SeqCst);
    }
}

fn spawn_snapshot_loop(
    handle: Handle,
    runtime: AppRuntime,
    tx: Sender<AppEvent>,
    ctx: egui::Context,
) {
    handle.spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        loop {
            interval.tick().await;
            let snapshot = collect_snapshot(runtime.clone()).await;
            let _ = tx.send(AppEvent::Snapshot(Box::new(snapshot)));
            ctx.request_repaint();
        }
    });
}

fn spawn_snapshot_once(
    handle: Handle,
    runtime: AppRuntime,
    tx: Sender<AppEvent>,
    ctx: egui::Context,
) {
    handle.spawn(async move {
        let snapshot = collect_snapshot(runtime).await;
        let _ = tx.send(AppEvent::Snapshot(Box::new(snapshot)));
        ctx.request_repaint();
    });
}

fn spawn_notification_listener(
    handle: Handle,
    mut rx: tokio::sync::broadcast::Receiver<ClipboardNotification>,
    lang: Lang,
) {
    handle.spawn(async move {
        loop {
            match rx.recv().await {
                Ok(event) => {
                    let body = if event.is_image {
                        lang.notif_image_received(&event.from_device_name)
                    } else {
                        lang.notif_text_received(&event.from_device_name)
                    };
                    let title = lang.notif_title().to_string();
                    tokio::task::spawn_blocking(move || {
                        let _ = notify_rust::Notification::new()
                            .summary(&title)
                            .body(&body)
                            .show();
                    });
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

async fn collect_snapshot(runtime: AppRuntime) -> UiSnapshot {
    UiSnapshot {
        local_info: Some(runtime.local_info().await),
        active_pair_code: runtime.active_pair_code().await,
        discovered: runtime.discovered_list().await,
        peers: runtime.trusted_peers().await,
    }
}

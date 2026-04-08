use crate::icon;
use anyhow::{anyhow, Result};
use crabpaste_core::types::GeneratePairCodeRequest;
use crabpaste_core::AppRuntime;
use crossbeam_channel::{bounded, unbounded, Sender};
use eframe::egui;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use tokio::runtime::Handle;
use tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tray_menu::{PopupMenu, TextEntry};

pub struct TrayHandle {
    shutdown_tx: Sender<()>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl TrayHandle {
    pub fn spawn(
        handle: Handle,
        runtime: AppRuntime,
        ctx: egui::Context,
        exit_requested: Arc<AtomicBool>,
    ) -> Result<Self> {
        let icon = icon::tray_icon()?;
        let (shutdown_tx, shutdown_rx) = unbounded::<()>();
        let (init_tx, init_rx) = bounded::<Result<()>>(1);

        let thread = thread::Builder::new()
            .name("crabpaste-tray".to_string())
            .spawn(move || {
                let tray = match TrayIconBuilder::new()
                    .with_icon(icon)
                    .with_tooltip("Crabpaste")
                    .build()
                {
                    Ok(tray) => {
                        let _ = init_tx.send(Ok(()));
                        tray
                    }
                    Err(err) => {
                        let _ = init_tx.send(Err(anyhow!("failed to create tray icon: {err}")));
                        return;
                    }
                };

                let receiver = TrayIconEvent::receiver();

                loop {
                    if shutdown_rx.try_recv().is_ok() {
                        break;
                    }

                    if let Ok(event) = receiver.try_recv() {
                        if let TrayIconEvent::Click {
                            button,
                            button_state: MouseButtonState::Up,
                            position,
                            ..
                        } = event
                        {
                            match button {
                                MouseButton::Left => {
                                    open_window(&ctx);
                                }
                                MouseButton::Right => {
                                    let mut menu = PopupMenu::new();
                                    menu.add(&TextEntry::of("open", "Open Crabpaste"));
                                    menu.add(&TextEntry::of("pair", "Generate Pairing Code"));
                                    menu.add(&TextEntry::of("quit", "Quit"));

                                    if let Some(item_id) = menu.popup(position) {
                                        match item_id.0.as_str() {
                                            "open" => open_window(&ctx),
                                            "pair" => {
                                                open_window(&ctx);
                                                let runtime = runtime.clone();
                                                let ctx = ctx.clone();
                                                handle.spawn(async move {
                                                    let _ = runtime
                                                        .generate_pair_code(
                                                            GeneratePairCodeRequest {
                                                                ttl_secs: Some(300),
                                                            },
                                                        )
                                                        .await;
                                                    ctx.request_repaint();
                                                });
                                            }
                                            "quit" => {
                                                exit_requested.store(true, Ordering::SeqCst);
                                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                                ctx.request_repaint();
                                            }
                                            _ => {}
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }

                    thread::sleep(Duration::from_millis(25));
                }

                drop(tray);
            })
            .map_err(|err| anyhow!("failed to spawn tray thread: {err}"))?;

        let init_result = init_rx
            .recv_timeout(Duration::from_secs(2))
            .map_err(|_| anyhow!("timed out while waiting for tray initialization"))??;

        let _ = init_result;

        Ok(Self {
            shutdown_tx,
            thread: Some(thread),
        })
    }
}

impl Drop for TrayHandle {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn open_window(ctx: &egui::Context) {
    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    ctx.request_repaint();
}

//! Where the paired machines sit around this one: resolving saved spots,
//! syncing them between both sides, and finding where the cursor crosses.

use super::AppRuntime;
use crate::config::{AppConfig, PersistedState};
use crate::layout::{
    assumed_monitors, default_placement, find_crossing, mirror_placement, opposite, relative_scale,
    sane_monitors, snap_placement, Crossing, PlacedPeer,
};
use crate::types::{
    DeviceCard, LayoutPlacement, MonitorInfo, PlacedDevice, ScreenLayout, ScreenPosition,
    TrustedPeer,
};
use crate::util::{now_epoch_ms, now_epoch_s};
use anyhow::{anyhow, bail, Result};

/// Pushes further apart than this start over against the edge resistance.
const EDGE_PUSH_WINDOW_MS: u64 = 600;

pub(super) struct Arrangement {
    pub(super) local: Vec<MonitorInfo>,
    pub(super) peers: Vec<(PlacedPeer, ScreenPosition)>,
}

impl Arrangement {
    fn new(state: &PersistedState, local: Vec<MonitorInfo>, except: Option<&str>) -> Self {
        let mut placed: Vec<PlacedPeer> = Vec::new();
        let mut positions = Vec::new();
        for layout in &state.config.screen_layouts {
            if layout.position == ScreenPosition::Center
                || except == Some(layout.device_id.as_str())
            {
                continue;
            }
            let Some(peer) = trusted_peer(state, &layout.device_id) else {
                continue;
            };
            let monitors = monitors_of(peer, Some(layout));
            // Displays may have changed on either side since it was placed.
            let spot = match layout.placement {
                Some(placement) => {
                    let placement = LayoutPlacement {
                        scale: relative_scale(&local, &monitors),
                        ..placement
                    };
                    snap_placement(&local, &monitors, placement, &placed, false)
                }
                None => default_placement(&local, &monitors, layout.position, &placed),
            };
            placed.push(PlacedPeer {
                device_id: peer.device_id.clone(),
                monitors,
                placement: spot.placement,
            });
            positions.push(spot.position);
        }
        Self {
            local,
            peers: placed.into_iter().zip(positions).collect(),
        }
    }

    fn others(self) -> (Vec<MonitorInfo>, Vec<PlacedPeer>) {
        let peers = self.peers.into_iter().map(|(peer, _)| peer).collect();
        (self.local, peers)
    }
}

fn trusted_peer<'a>(state: &'a PersistedState, device_id: &str) -> Option<&'a TrustedPeer> {
    state
        .trusted_peers
        .iter()
        .find(|peer| peer.device_id == device_id)
}

pub(super) fn monitors_of(peer: &TrustedPeer, layout: Option<&ScreenLayout>) -> Vec<MonitorInfo> {
    if peer.monitors.is_empty() {
        let (width, height) = layout.map_or((0, 0), |layout| (layout.width, layout.height));
        assumed_monitors(width, height)
    } else {
        peer.monitors.clone()
    }
}

impl AppRuntime {
    pub(super) async fn arrangement(&self) -> Arrangement {
        let local = self.inner.input.monitors();
        let state = self.inner.peers.persisted.read().await;
        Arrangement::new(&state, local, None)
    }

    /// Where a device dropped at `(x, y)` on the canvas would end up.
    pub async fn preview_placement(
        &self,
        device_id: &str,
        x: i32,
        y: i32,
        align: bool,
    ) -> Result<PlacedDevice> {
        let state = self.inner.peers.persisted.read().await;
        let peer = trusted_peer(&state, device_id)
            .ok_or_else(|| anyhow!("peer {device_id} is not paired"))?;
        let monitors = monitors_of(peer, None);
        let (local, others) =
            Arrangement::new(&state, self.inner.input.monitors(), Some(device_id)).others();
        if local.is_empty() {
            bail!("no display found");
        }
        let desired = LayoutPlacement {
            x,
            y,
            scale: relative_scale(&local, &monitors),
        };
        Ok(snap_placement(&local, &monitors, desired, &others, align))
    }

    /// Puts a device at the free spot closest to `(x, y)`.
    pub async fn place_device(
        &self,
        device_id: &str,
        x: i32,
        y: i32,
        align: bool,
    ) -> Result<PlacedDevice> {
        let placed = self.preview_placement(device_id, x, y, align).await?;
        self.save_placement(device_id, Some(placed)).await?;
        Ok(placed)
    }

    /// Takes a device off the canvas; the cursor no longer crosses to it.
    pub async fn unplace_device(&self, device_id: &str) -> Result<()> {
        self.save_placement(device_id, None).await
    }

    /// First free side for a device that was never arranged.
    pub(super) async fn place_new_device(&self, device_id: &str) -> Result<()> {
        let placed = {
            let state = self.inner.peers.persisted.read().await;
            let known = state
                .config
                .screen_layouts
                .iter()
                .any(|layout| layout.device_id == device_id);
            let local = self.inner.input.monitors();
            let Some(peer) = trusted_peer(&state, device_id).filter(|_| !known) else {
                return Ok(());
            };
            let monitors = monitors_of(peer, None);
            let (local, others) = Arrangement::new(&state, local, None).others();
            if local.is_empty() {
                return Ok(());
            }
            default_placement(&local, &monitors, ScreenPosition::Right, &others)
        };
        self.save_placement(device_id, Some(placed)).await
    }

    async fn save_placement(&self, device_id: &str, placed: Option<PlacedDevice>) -> Result<()> {
        {
            let mut state = self.inner.peers.persisted.write().await;
            let peer = trusted_peer(&state, device_id)
                .ok_or_else(|| anyhow!("peer {device_id} is not paired"))?;
            let monitors = monitors_of(peer, None);
            let size = monitors
                .iter()
                .find(|monitor| monitor.is_primary)
                .or_else(|| monitors.first());
            let layout = ScreenLayout {
                device_id: device_id.to_string(),
                device_name: peer.device_name.clone(),
                position: placed.map_or(ScreenPosition::Center, |placed| placed.position),
                width: size.map_or(0, |monitor| monitor.width as u32),
                height: size.map_or(0, |monitor| monitor.height as u32),
                dpi_scale: size.map_or(1.0, |monitor| monitor.scale),
                is_primary: false,
                placement: placed.map(|placed| placed.placement),
                updated_at_ms: 0,
            };
            replace_layout(&mut state.config, layout, None);
            state.updated_at_epoch_s = now_epoch_s();
        }
        self.save_snapshot().await?;
        self.broadcast_local_hello().await;
        Ok(())
    }

    /// The connected peer this motion of our own cursor leads to, if any.
    pub(super) async fn crossing_from_here(
        &self,
        from: (i32, i32),
        to: (i32, i32),
    ) -> Option<Crossing> {
        let arrangement = self.arrangement().await;
        let mut peers = Vec::new();
        for (peer, _) in arrangement.peers {
            if self.has_active_connection(&peer.device_id).await {
                peers.push(peer);
            }
        }
        let ease = self.tuning().await.ease_edges;
        find_crossing(&arrangement.local, &peers, from, to, ease)
    }

    /// Whether `peer_id`'s cursor, visiting this screen, leaves for home with
    /// this motion. `entered_through` is the side of the peer's own screen it
    /// came through, for devices that were never arranged here.
    pub(super) async fn crossing_home(
        &self,
        peer_id: &str,
        entered_through: ScreenPosition,
        from: (i32, i32),
        to: (i32, i32),
    ) -> Option<Crossing> {
        let arrangement = self.arrangement().await;
        let placed = arrangement
            .peers
            .iter()
            .find(|(peer, _)| peer.device_id == peer_id)
            .map(|(peer, _)| peer.clone());
        let home = match placed {
            Some(placed) => placed,
            None if entered_through == ScreenPosition::Center => return None,
            None => {
                let state = self.inner.peers.persisted.read().await;
                let monitors = monitors_of(trusted_peer(&state, peer_id)?, None);
                let side = opposite(entered_through);
                PlacedPeer {
                    device_id: peer_id.to_string(),
                    placement: default_placement(&arrangement.local, &monitors, side, &[])
                        .placement,
                    monitors,
                }
            }
        };
        let ease = self.tuning().await.ease_edges;
        find_crossing(&arrangement.local, &[home], from, to, ease)
    }

    /// Adds up pushes against the edge until they overcome the resistance the
    /// user set, so brushing an edge does not switch screens.
    pub(super) async fn pushes_through_edge(&self, overshoot: i32) -> bool {
        let resistance = self.tuning().await.edge_resistance_px;
        let now = now_epoch_ms();
        let mut routing = self.inner.routing.inner.lock().await;
        let (last_push, pushed) = routing.edge_push;
        let pushed = if now.saturating_sub(last_push) > EDGE_PUSH_WINDOW_MS {
            0
        } else {
            pushed
        }
        .saturating_add(overshoot.unsigned_abs());
        if pushed >= resistance {
            routing.edge_push = (0, 0);
            true
        } else {
            routing.edge_push = (now, pushed);
            false
        }
    }

    /// Peer pixels per pixel of our own mouse motion.
    pub(super) async fn mouse_motion_factor(&self, peer_id: &str) -> f64 {
        let state = self.inner.peers.persisted.read().await;
        let speed = f64::from(state.config.mouse_speed_percent) / 100.0;
        if !state.config.tuning.match_display_scale {
            return speed;
        }
        let Some(peer) = trusted_peer(&state, peer_id).filter(|peer| !peer.monitors.is_empty())
        else {
            return speed;
        };
        speed / f64::from(relative_scale(&self.inner.input.monitors(), &peer.monitors))
    }
}

/// Stores a layout, stamped newer than any earlier one of the same pair
/// unless it came with its own stamp.
fn replace_layout(config: &mut AppConfig, mut layout: ScreenLayout, stamp: Option<u64>) {
    let existing = config
        .screen_layouts
        .iter()
        .position(|existing| existing.device_id == layout.device_id);
    let previous = existing.map_or(0, |index| config.screen_layouts[index].updated_at_ms);
    layout.updated_at_ms = stamp.unwrap_or_else(|| now_epoch_ms().max(previous.saturating_add(1)));
    match existing {
        Some(index) => config.screen_layouts[index] = layout,
        None => config.screen_layouts.push(layout),
    }
    config.screen_layouts_updated_at_epoch_s = now_epoch_s();
}

/// Takes over how the peer arranged the two of us, when that is newer than
/// what we have. Returns whether anything changed.
pub(super) fn adopt_peer_layout(
    config: &mut AppConfig,
    device: &DeviceCard,
    local_monitors: &[MonitorInfo],
) -> bool {
    let theirs = device
        .screen_layouts
        .iter()
        .find(|layout| layout.device_id == config.device_id);
    let ours = config
        .screen_layouts
        .iter()
        .find(|layout| layout.device_id == device.device_id);
    let Some(theirs) = theirs else {
        return false;
    };
    if theirs.updated_at_ms <= ours.map_or(0, |layout| layout.updated_at_ms) {
        return false;
    }
    let placement = theirs.placement.and_then(|placement| {
        mirror_placement(&sane_monitors(&device.monitors), local_monitors, placement)
    });
    let layout = ScreenLayout {
        device_id: device.device_id.clone(),
        device_name: device.device_name.clone(),
        position: opposite(theirs.position),
        placement: placement.filter(|_| theirs.position != ScreenPosition::Center),
        ..theirs.clone()
    };
    replace_layout(config, layout, Some(theirs.updated_at_ms));
    true
}

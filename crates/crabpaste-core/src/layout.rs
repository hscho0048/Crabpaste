//! Screen arrangement geometry: where neighbouring machines sit around this
//! one, when the cursor crosses into them, and where it comes out.
//!
//! Everything is expressed in the local machine's virtual-desktop pixels. A
//! peer's desktop is placed as one block (its own monitors keep their relative
//! arrangement) with a scale that evens out different display scaling.

use crate::types::{CursorPoint, LayoutPlacement, MonitorInfo, PlacedDevice, ScreenPosition};

/// How far inside the new screen the cursor lands. Enough that hand jitter
/// along the edge does not bounce it straight back.
const ENTRY_INSET_PX: i32 = 6;
/// Slack for rounding when deciding whether two edges touch.
const TOUCH_TOLERANCE: f64 = 2.0;
/// Minimum shared edge a snapped device keeps with the monitor it sits on.
const MIN_SHARED_EDGE: f64 = 80.0;
/// Distance at which edges and centers line up by themselves while placing.
const ALIGN_MAGNET: f64 = 36.0;
const DEFAULT_MONITOR: (i32, i32) = (1920, 1080);

#[derive(Debug, Clone, Copy, PartialEq)]
struct Rect {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Rect {
    fn at(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        }
    }

    fn of(monitor: &MonitorInfo) -> Self {
        Self::at(
            f64::from(monitor.x),
            f64::from(monitor.y),
            f64::from(monitor.width),
            f64::from(monitor.height),
        )
    }

    fn overlaps(&self, other: &Self) -> bool {
        self.left < other.right - TOUCH_TOLERANCE
            && other.left < self.right - TOUCH_TOLERANCE
            && self.top < other.bottom - TOUCH_TOLERANCE
            && other.top < self.bottom - TOUCH_TOLERANCE
    }

    fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.left - TOUCH_TOLERANCE
            && x <= self.right + TOUCH_TOLERANCE
            && y >= self.top - TOUCH_TOLERANCE
            && y <= self.bottom + TOUCH_TOLERANCE
    }
}

fn bounds(monitors: &[MonitorInfo]) -> Option<Rect> {
    let mut rects = monitors.iter().map(Rect::of);
    let first = rects.next()?;
    Some(rects.fold(first, |acc, rect| Rect {
        left: acc.left.min(rect.left),
        top: acc.top.min(rect.top),
        right: acc.right.max(rect.right),
        bottom: acc.bottom.max(rect.bottom),
    }))
}

/// Displays to assume for a peer that never told us about its own.
pub fn assumed_monitors(width: u32, height: u32) -> Vec<MonitorInfo> {
    let usable = |value: u32, fallback: i32| {
        i32::try_from(value)
            .ok()
            .filter(|value| *value >= 320)
            .unwrap_or(fallback)
    };
    vec![MonitorInfo {
        x: 0,
        y: 0,
        width: usable(width, DEFAULT_MONITOR.0),
        height: usable(height, DEFAULT_MONITOR.1),
        scale: 1.0,
        is_primary: true,
    }]
}

/// Drops displays with impossible geometry; a peer's message must not be able
/// to poison the math.
pub fn sane_monitors(monitors: &[MonitorInfo]) -> Vec<MonitorInfo> {
    const LIMIT: i32 = 1 << 20;
    monitors
        .iter()
        .filter(|monitor| {
            (1..=LIMIT).contains(&monitor.width)
                && (1..=LIMIT).contains(&monitor.height)
                && (-LIMIT..=LIMIT).contains(&monitor.x)
                && (-LIMIT..=LIMIT).contains(&monitor.y)
                && monitor.scale.is_finite()
        })
        .map(|monitor| MonitorInfo {
            scale: monitor.scale.clamp(0.5, 8.0),
            ..*monitor
        })
        .take(16)
        .collect()
}

fn primary_scale(monitors: &[MonitorInfo]) -> f32 {
    monitors
        .iter()
        .find(|monitor| monitor.is_primary)
        .or_else(|| monitors.first())
        .map_or(1.0, |monitor| monitor.scale)
}

/// Local pixels per peer pixel at which both show things equally large.
pub fn relative_scale(local: &[MonitorInfo], peer: &[MonitorInfo]) -> f32 {
    (primary_scale(local) / primary_scale(peer)).clamp(0.1, 10.0)
}

#[derive(Debug, Clone)]
pub struct PlacedPeer {
    pub device_id: String,
    pub monitors: Vec<MonitorInfo>,
    pub placement: LayoutPlacement,
}

impl PlacedPeer {
    fn origin(&self) -> (f64, f64) {
        bounds(&self.monitors).map_or((0.0, 0.0), |rect| (rect.left, rect.top))
    }

    fn scale(&self) -> f64 {
        f64::from(self.placement.scale)
    }

    fn local_rect(&self, monitor: &MonitorInfo) -> Rect {
        let (origin_x, origin_y) = self.origin();
        let scale = self.scale();
        Rect::at(
            f64::from(self.placement.x) + (f64::from(monitor.x) - origin_x) * scale,
            f64::from(self.placement.y) + (f64::from(monitor.y) - origin_y) * scale,
            f64::from(monitor.width) * scale,
            f64::from(monitor.height) * scale,
        )
    }

    fn block(&self) -> Rect {
        let (width, height) = block_size(&self.monitors, self.placement.scale);
        Rect::at(
            f64::from(self.placement.x),
            f64::from(self.placement.y),
            width,
            height,
        )
    }

    fn to_peer(&self, x: f64, y: f64) -> (f64, f64) {
        let (origin_x, origin_y) = self.origin();
        let scale = self.scale();
        (
            origin_x + (x - f64::from(self.placement.x)) / scale,
            origin_y + (y - f64::from(self.placement.y)) / scale,
        )
    }
}

fn block_size(monitors: &[MonitorInfo], scale: f32) -> (f64, f64) {
    let scale = f64::from(scale);
    bounds(monitors).map_or((0.0, 0.0), |rect| {
        (
            (rect.right - rect.left) * scale,
            (rect.bottom - rect.top) * scale,
        )
    })
}

fn nearest_monitor(monitors: &[MonitorInfo], x: f64, y: f64) -> Option<&MonitorInfo> {
    let distance = |monitor: &MonitorInfo| {
        let dx = (f64::from(monitor.x) - x)
            .max(x - f64::from(monitor.right() - 1))
            .max(0.0);
        let dy = (f64::from(monitor.y) - y)
            .max(y - f64::from(monitor.bottom() - 1))
            .max(0.0);
        dx * dx + dy * dy
    };
    monitors
        .iter()
        .min_by(|a, b| distance(a).total_cmp(&distance(b)))
}

/// Keeps a cursor position on a real display, like Windows does.
pub fn clamp_to_monitors(monitors: &[MonitorInfo], x: i32, y: i32) -> (i32, i32) {
    match nearest_monitor(monitors, f64::from(x), f64::from(y)) {
        Some(monitor) => (
            x.clamp(monitor.x, monitor.right() - 1),
            y.clamp(monitor.y, monitor.bottom() - 1),
        ),
        None => (x, y),
    }
}

/// An attempt to push the cursor off this machine's desktop.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Exit {
    direction: ScreenPosition,
    /// First point past the edge.
    probe: (f64, f64),
    overshoot: i32,
    /// The monitor being left; `None` past the edge of any other display.
    monitor: MonitorInfo,
}

/// Outer edges the motion `from -> to` pushes through, strongest push first.
fn exits(local: &[MonitorInfo], from: (i32, i32), to: (i32, i32)) -> Vec<Exit> {
    if local.iter().any(|monitor| monitor.contains(to.0, to.1)) {
        return Vec::new();
    }
    let Some(&monitor) = nearest_monitor(local, f64::from(from.0), f64::from(from.1)) else {
        return Vec::new();
    };
    let along_x = to.0.clamp(monitor.x, monitor.right() - 1);
    let along_y = to.1.clamp(monitor.y, monitor.bottom() - 1);
    let mut exits = [
        (
            ScreenPosition::Left,
            monitor.x - to.0,
            (monitor.x - 1, along_y),
        ),
        (
            ScreenPosition::Right,
            to.0 - (monitor.right() - 1),
            (monitor.right(), along_y),
        ),
        (
            ScreenPosition::Top,
            monitor.y - to.1,
            (along_x, monitor.y - 1),
        ),
        (
            ScreenPosition::Bottom,
            to.1 - (monitor.bottom() - 1),
            (along_x, monitor.bottom()),
        ),
    ]
    .into_iter()
    .filter(|(_, overshoot, probe)| {
        *overshoot > 0 && !local.iter().any(|other| other.contains(probe.0, probe.1))
    })
    .map(|(direction, overshoot, probe)| Exit {
        direction,
        probe: (f64::from(probe.0), f64::from(probe.1)),
        overshoot,
        monitor,
    })
    .collect::<Vec<_>>();
    exits.sort_by_key(|exit| -exit.overshoot);
    exits
}

/// The outer edge `from -> to` pushes against, ignoring what lies beyond.
pub fn exit_direction(
    local: &[MonitorInfo],
    from: (i32, i32),
    to: (i32, i32),
) -> Option<ScreenPosition> {
    exits(local, from, to).first().map(|exit| exit.direction)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Crossing {
    pub device_id: String,
    pub direction: ScreenPosition,
    /// Landing point in the peer's own desktop pixels.
    pub entry: CursorPoint,
    /// How far past the edge this motion pushed.
    pub overshoot: i32,
}

/// Finds the peer the cursor moves into when it travels from `from` to the
/// unclamped position `to`.
///
/// `ease` also accepts edges that do not line up: the cursor then enters at
/// the closest point of the neighbour on that side.
pub fn find_crossing(
    local: &[MonitorInfo],
    peers: &[PlacedPeer],
    from: (i32, i32),
    to: (i32, i32),
    ease: bool,
) -> Option<Crossing> {
    let exits = exits(local, from, to);
    let aligned = exits.iter().find_map(|exit| {
        peers
            .iter()
            .find(|peer| {
                peer.monitors.iter().any(|monitor| {
                    peer.local_rect(monitor)
                        .contains(exit.probe.0, exit.probe.1)
                })
            })
            .map(|peer| (exit, peer, exit.probe))
    });
    let (exit, peer, point) = aligned.or_else(|| {
        // Windows slides the cursor to another of our own displays here;
        // that wins over reaching for a neighbour that is not right there.
        let stays = nearest_monitor(local, f64::from(to.0), f64::from(to.1))
            == exits.first().map(|exit| &exit.monitor);
        if !ease || !stays {
            return None;
        }
        exits.iter().find_map(|exit| {
            peers
                .iter()
                .filter_map(|peer| {
                    eased_entry(exit, &peer.block())
                        .map(|(distance, point)| (distance, (exit, peer, point)))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, found)| found)
        })
    })?;

    let (x, y) = peer.to_peer(point.0, point.1);
    let monitor = nearest_monitor(&peer.monitors, x, y)?;
    Some(Crossing {
        device_id: peer.device_id.clone(),
        direction: exit.direction,
        entry: entry_point(monitor, exit.direction, x, y),
        overshoot: exit.overshoot,
    })
}

/// Closest point of a neighbour that sits on the edge being left, with its
/// distance along that edge.
fn eased_entry(exit: &Exit, block: &Rect) -> Option<(f64, (f64, f64))> {
    let edge = Rect::of(&exit.monitor);
    let (x, y) = exit.probe;
    let touches = |a: f64, b: f64| (a - b).abs() <= TOUCH_TOLERANCE;
    let shares_rows = block.top < edge.bottom && edge.top < block.bottom;
    let shares_columns = block.left < edge.right && edge.left < block.right;
    let adjacent = match exit.direction {
        ScreenPosition::Left => touches(block.right, edge.left) && shares_rows,
        ScreenPosition::Right => touches(block.left, edge.right) && shares_rows,
        ScreenPosition::Top => touches(block.bottom, edge.top) && shares_columns,
        ScreenPosition::Bottom => touches(block.top, edge.bottom) && shares_columns,
        ScreenPosition::Center => false,
    };
    if !adjacent {
        return None;
    }
    let point = match exit.direction {
        ScreenPosition::Left | ScreenPosition::Right => (x, y.clamp(block.top, block.bottom - 1.0)),
        _ => (x.clamp(block.left, block.right - 1.0), y),
    };
    Some(((point.0 - x).abs() + (point.1 - y).abs(), point))
}

fn entry_point(monitor: &MonitorInfo, direction: ScreenPosition, x: f64, y: f64) -> CursorPoint {
    let inset_x = ENTRY_INSET_PX.min(monitor.width / 2);
    let inset_y = ENTRY_INSET_PX.min(monitor.height / 2);
    let along_x = (x.round() as i32).clamp(monitor.x, monitor.right() - 1);
    let along_y = (y.round() as i32).clamp(monitor.y, monitor.bottom() - 1);
    let (x, y) = match direction {
        ScreenPosition::Right => (monitor.x + inset_x, along_y),
        ScreenPosition::Left => (monitor.right() - 1 - inset_x, along_y),
        ScreenPosition::Bottom => (along_x, monitor.y + inset_y),
        ScreenPosition::Top => (along_x, monitor.bottom() - 1 - inset_y),
        ScreenPosition::Center => (along_x, along_y),
    };
    CursorPoint { x, y }
}

/// Landing point when all that is known is the side the cursor came through
/// (older peers): the middle of the opposite edge of the primary display.
pub fn entry_for_boundary(
    monitors: &[MonitorInfo],
    source_boundary: ScreenPosition,
) -> Option<CursorPoint> {
    if source_boundary == ScreenPosition::Center {
        return None;
    }
    let monitor = monitors
        .iter()
        .find(|monitor| monitor.is_primary)
        .or_else(|| monitors.first())?;
    Some(entry_point(
        monitor,
        source_boundary,
        f64::from(monitor.x + monitor.width / 2),
        f64::from(monitor.y + monitor.height / 2),
    ))
}

/// Moves a device to the closest spot where it touches one of our displays
/// without covering a display or another device; a spot that already fits is
/// left alone. With `align`, edges and centers that nearly line up are aligned.
pub fn snap_placement(
    local: &[MonitorInfo],
    peer_monitors: &[MonitorInfo],
    desired: LayoutPlacement,
    others: &[PlacedPeer],
    align: bool,
) -> PlacedDevice {
    let magnet = if align { ALIGN_MAGNET } else { 0.0 };
    let (width, height) = block_size(peer_monitors, desired.scale);
    let (x, y) = (f64::from(desired.x), f64::from(desired.y));
    let displays = local.iter().map(Rect::of).collect::<Vec<_>>();
    let taken = others.iter().map(PlacedPeer::block).collect::<Vec<_>>();

    let mut best: Option<(f64, f64, f64, ScreenPosition)> = None;
    for avoid_others in [true, false] {
        for display in &displays {
            let rows = along_edge(
                (y, height),
                (display.top, display.bottom),
                &taken,
                magnet,
                |rect| (rect.top, rect.bottom),
            );
            let columns = along_edge(
                (x, width),
                (display.left, display.right),
                &taken,
                magnet,
                |rect| (rect.left, rect.right),
            );
            let candidates = rows
                .iter()
                .flat_map(|&row| {
                    [
                        (display.left - width, row, ScreenPosition::Left),
                        (display.right, row, ScreenPosition::Right),
                    ]
                })
                .chain(columns.iter().flat_map(|&column| {
                    [
                        (column, display.top - height, ScreenPosition::Top),
                        (column, display.bottom, ScreenPosition::Bottom),
                    ]
                }));
            for (left, top, position) in candidates {
                let rect = Rect::at(left, top, width, height);
                if displays.iter().any(|display| display.overlaps(&rect))
                    || (avoid_others && taken.iter().any(|other| other.overlaps(&rect)))
                {
                    continue;
                }
                let distance = (left - x).powi(2) + (top - y).powi(2);
                if best.is_none_or(|(best, ..)| distance < best) {
                    best = Some((distance, left, top, position));
                }
            }
        }
        if best.is_some() {
            break;
        }
    }

    let (left, top, position) = best
        .map_or((x, y, ScreenPosition::Right), |(_, left, top, position)| {
            (left, top, position)
        });
    PlacedDevice {
        placement: LayoutPlacement {
            x: left.round() as i32,
            y: top.round() as i32,
            scale: desired.scale,
        },
        position,
    }
}

/// Offsets along one display edge worth trying: the wanted one (pulled into
/// alignment when close) and the slots right next to devices already there.
fn along_edge(
    (wanted, size): (f64, f64),
    (start, end): (f64, f64),
    taken: &[Rect],
    magnet: f64,
    span: impl Fn(&Rect) -> (f64, f64),
) -> Vec<f64> {
    let shared = MIN_SHARED_EDGE.min(size).min(end - start);
    let (lowest, highest) = (start - size + shared, end - shared);
    let wanted = wanted.clamp(lowest, highest);
    let aligned = [start, end - size, (start + end - size) / 2.0]
        .into_iter()
        .filter(|offset| (offset - wanted).abs() <= magnet)
        .min_by(|a, b| (a - wanted).abs().total_cmp(&(b - wanted).abs()));
    let mut offsets = vec![aligned.unwrap_or(wanted)];
    for rect in taken {
        let (taken_start, taken_end) = span(rect);
        for offset in [taken_start - size, taken_end] {
            if (lowest..=highest).contains(&offset) {
                offsets.push(offset);
            }
        }
    }
    offsets
}

/// Centers a device on one side of our desktop.
pub fn default_placement(
    local: &[MonitorInfo],
    peer_monitors: &[MonitorInfo],
    position: ScreenPosition,
    others: &[PlacedPeer],
) -> PlacedDevice {
    let scale = relative_scale(local, peer_monitors);
    let (width, height) = block_size(peer_monitors, scale);
    let desktop = bounds(local).unwrap_or(Rect::at(0.0, 0.0, 1.0, 1.0));
    let center_x = (desktop.left + desktop.right - width) / 2.0;
    let center_y = (desktop.top + desktop.bottom - height) / 2.0;
    let (x, y) = match position {
        ScreenPosition::Left => (desktop.left - width, center_y),
        ScreenPosition::Top => (center_x, desktop.top - height),
        ScreenPosition::Bottom => (center_x, desktop.bottom),
        ScreenPosition::Right | ScreenPosition::Center => (desktop.right, center_y),
    };
    snap_placement(
        local,
        peer_monitors,
        LayoutPlacement {
            x: x.round() as i32,
            y: y.round() as i32,
            scale,
        },
        others,
        true,
    )
}

/// The same arrangement seen from the other machine: given where `owner`
/// placed `device`, returns where `device` must place `owner`.
pub fn mirror_placement(
    owner_monitors: &[MonitorInfo],
    device_monitors: &[MonitorInfo],
    placement: LayoutPlacement,
) -> Option<LayoutPlacement> {
    let owner = bounds(owner_monitors)?;
    let device = bounds(device_monitors)?;
    let scale = f64::from(placement.scale);
    if !scale.is_finite() || !(0.05..=20.0).contains(&scale) {
        return None;
    }
    Some(LayoutPlacement {
        x: (device.left + (owner.left - f64::from(placement.x)) / scale).round() as i32,
        y: (device.top + (owner.top - f64::from(placement.y)) / scale).round() as i32,
        scale: (1.0 / scale) as f32,
    })
}

pub fn opposite(position: ScreenPosition) -> ScreenPosition {
    match position {
        ScreenPosition::Left => ScreenPosition::Right,
        ScreenPosition::Right => ScreenPosition::Left,
        ScreenPosition::Top => ScreenPosition::Bottom,
        ScreenPosition::Bottom => ScreenPosition::Top,
        ScreenPosition::Center => ScreenPosition::Center,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(x: i32, y: i32, width: i32, height: i32, scale: f32) -> MonitorInfo {
        MonitorInfo {
            x,
            y,
            width,
            height,
            scale,
            is_primary: x == 0 && y == 0,
        }
    }

    fn placed(id: &str, monitors: Vec<MonitorInfo>, x: i32, y: i32, scale: f32) -> PlacedPeer {
        PlacedPeer {
            device_id: id.to_string(),
            monitors,
            placement: LayoutPlacement { x, y, scale },
        }
    }

    fn full_hd() -> Vec<MonitorInfo> {
        vec![monitor(0, 0, 1920, 1080, 1.0)]
    }

    /// Three displays that do not form a rectangle.
    fn staggered() -> Vec<MonitorInfo> {
        vec![
            monitor(0, 0, 1920, 1080, 1.0),
            monitor(1920, -378, 1920, 1080, 1.0),
            monitor(1920, 702, 2560, 1600, 1.5),
        ]
    }

    #[test]
    fn cursor_keeps_its_height_when_it_crosses() {
        let peers = [placed("b", full_hd(), 1920, 0, 1.0)];
        for y in [10, 300, 1070] {
            let crossing =
                find_crossing(&full_hd(), &peers, (1915, y), (1925, y), false).expect("crosses");
            assert_eq!(crossing.direction, ScreenPosition::Right);
            assert_eq!(
                crossing.entry,
                CursorPoint {
                    x: ENTRY_INSET_PX,
                    y
                }
            );
        }
    }

    #[test]
    fn moving_along_or_onto_an_edge_does_not_cross() {
        let peers = [placed("b", full_hd(), 1920, 0, 1.0)];
        assert_eq!(
            find_crossing(&full_hd(), &peers, (1919, 200), (1919, 260), true),
            None
        );
        assert_eq!(
            find_crossing(&full_hd(), &peers, (1900, 200), (1919, 200), true),
            None
        );
    }

    #[test]
    fn two_devices_can_share_one_side() {
        let half = vec![monitor(0, 0, 1366, 768, 1.0)];
        let peers = [
            placed("upper", half.clone(), 1920, -228, 1.0),
            placed("lower", half, 1920, 540, 1.0),
        ];
        let at = |y| {
            find_crossing(&full_hd(), &peers, (1918, y), (1930, y), true)
                .unwrap()
                .device_id
        };
        assert_eq!(at(100), "upper");
        assert_eq!(at(900), "lower");
    }

    #[test]
    fn misaligned_edge_blocks_unless_eased() {
        // The peer only covers the lower part of our right edge.
        let peers = [placed("b", full_hd(), 1920, 600, 1.0)];
        assert_eq!(
            find_crossing(&full_hd(), &peers, (1918, 100), (1930, 100), false),
            None
        );
        let eased = find_crossing(&full_hd(), &peers, (1918, 100), (1930, 100), true).unwrap();
        assert_eq!(eased.entry.y, 0);
    }

    #[test]
    fn inner_display_edges_count_even_inside_the_bounding_box() {
        // The first display's bottom edge is far above the desktop's overall
        // bottom, so a bounding-box check never sees the cursor leave there.
        let peers = [placed("b", full_hd(), 0, 1080, 1.0)];
        let crossing = find_crossing(&staggered(), &peers, (500, 1078), (500, 1085), false)
            .expect("crosses below the first display");
        assert_eq!(crossing.direction, ScreenPosition::Bottom);
        assert_eq!(
            crossing.entry,
            CursorPoint {
                x: 500,
                y: ENTRY_INSET_PX
            }
        );
    }

    #[test]
    fn own_displays_are_never_mistaken_for_an_exit() {
        let peers = [placed("b", full_hd(), 3840, -378, 1.0)];
        // Into our own second display.
        assert_eq!(
            find_crossing(&staggered(), &peers, (1918, 300), (1925, 300), true),
            None
        );
        // Off its top corner, where Windows slides onto that display anyway.
        assert_eq!(
            find_crossing(&staggered(), &peers, (1925, 600), (1915, 1100), true),
            None
        );
    }

    #[test]
    fn scaling_maps_between_different_displays() {
        // A 4K display at 200% looks as large as our 1080p at 100%.
        let peer = vec![monitor(0, 0, 3840, 2160, 2.0)];
        let scale = relative_scale(&full_hd(), &peer);
        assert_eq!(scale, 0.5);
        let peers = [placed("b", peer, 1920, 0, scale)];
        let crossing = find_crossing(&full_hd(), &peers, (1918, 540), (1922, 540), false).unwrap();
        assert_eq!(crossing.entry.y, 1080);
    }

    #[test]
    fn mirrored_arrangement_leads_back_to_the_same_spot() {
        let local = staggered();
        let peer = vec![
            monitor(0, 0, 2560, 1440, 1.25),
            monitor(-1080, 0, 1080, 1920, 1.0),
        ];
        let forward = snap_placement(
            &local,
            &peer,
            LayoutPlacement {
                x: 4600,
                y: 900,
                scale: relative_scale(&local, &peer),
            },
            &[],
            true,
        );
        let there = placed("b", peer.clone(), 0, 0, 1.0);
        let there = PlacedPeer {
            placement: forward.placement,
            ..there
        };
        let back = PlacedPeer {
            device_id: "a".to_string(),
            monitors: local.clone(),
            placement: mirror_placement(&local, &peer, forward.placement).unwrap(),
        };

        let out = find_crossing(&local, &[there], (4478, 1500), (4490, 1500), false).unwrap();
        assert_eq!(out.direction, ScreenPosition::Right);
        let start = (out.entry.x, out.entry.y);
        let home = find_crossing(&peer, &[back], start, (start.0 - 20, start.1), false).unwrap();
        assert_eq!(home.direction, ScreenPosition::Left);
        assert!((home.entry.y - 1500).abs() <= 2, "{home:?}");
        assert_eq!(home.entry.x, 4479 - ENTRY_INSET_PX);
    }

    #[test]
    fn snapping_always_touches_a_display_and_covers_nothing() {
        let local = staggered();
        let other = placed("b", full_hd(), 0, -1080, 1.0);
        for (x, y) in [
            (0, 0),
            (-5000, 300),
            (900, -900),
            (2500, 5000),
            (9000, 9000),
        ] {
            let snapped = snap_placement(
                &local,
                &full_hd(),
                LayoutPlacement { x, y, scale: 1.0 },
                std::slice::from_ref(&other),
                true,
            );
            let rect = placed(
                "c",
                full_hd(),
                snapped.placement.x,
                snapped.placement.y,
                1.0,
            )
            .block();
            assert!(!rect.overlaps(&other.block()), "{snapped:?}");
            assert!(local.iter().all(|m| !Rect::of(m).overlaps(&rect)));
            // Snapping a snapped device must not move it.
            let again = snap_placement(
                &local,
                &full_hd(),
                snapped.placement,
                std::slice::from_ref(&other),
                false,
            );
            assert_eq!(again.placement, snapped.placement);
        }
    }

    #[test]
    fn nearly_aligned_edges_line_up() {
        let snapped = snap_placement(
            &full_hd(),
            &full_hd(),
            LayoutPlacement {
                x: 1950,
                y: 21,
                scale: 1.0,
            },
            &[],
            true,
        );
        assert_eq!((snapped.placement.x, snapped.placement.y), (1920, 0));
        assert_eq!(snapped.position, ScreenPosition::Right);
    }

    #[test]
    fn hostile_monitor_lists_are_filtered() {
        let mut bad = full_hd();
        bad.push(monitor(i32::MAX - 1, 0, i32::MAX, 10, f32::NAN));
        bad.push(monitor(0, 0, 0, -5, 1.0));
        assert_eq!(sane_monitors(&bad).len(), 1);
    }
}

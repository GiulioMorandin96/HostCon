//! What the interface needs from a session drawn inside the main window, whatever draws it:
//! the `EmbeddedSession` trait, the events a session reports and the size its remote desktop
//! should take. Pure: no Windows API here; the RDP control itself is in `rdp_embedded`.

/// A rectangle in physical pixels, relative to the client area of the main window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl PixelRect {
    /// From a rectangle in egui points. Before the first frame the area is not known yet
    /// (infinite): that gives a 1×1 rectangle at the origin.
    pub fn from_points(min: (f32, f32), max: (f32, f32), pixels_per_point: f32) -> Self {
        let px = |v: f32| {
            let v = v * pixels_per_point;
            if v.is_finite() { v.round() as i32 } else { 0 }
        };
        Self {
            x: px(min.0),
            y: px(min.1),
            width: px(max.0).saturating_sub(px(min.0)).max(1),
            height: px(max.1).saturating_sub(px(min.1)).max(1),
        }
    }
}

/// Something the RDP control reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RdpEvent {
    Connecting,
    Connected,
    /// Signed in: the remote desktop can now change size.
    LoginComplete,
    Disconnected {
        reason: i32,
        /// The control's `ExtendedDisconnectReason`: why the server ended it.
        extended: i32,
    },
    FatalError {
        code: i32,
    },
    /// The session went to the whole screen (`true`) or came back into the tab.
    FullScreen(bool),
    /// Anything else: nothing to do, but the interface takes a look.
    Other,
}

/// Whether the user ended the session: closing it from the control (reason 1, local),
/// disconnecting from the remote side (reason 2), or signing out or disconnecting from the
/// remote Start menu (extended reasons 1, 2, 11, 12). The tab then closes; any other reason
/// keeps it open with the explanation. [DA VERIFICARE] which codes a real sign-out gives.
pub fn ended_by_user(reason: i32, extended: i32) -> bool {
    matches!(reason, 1 | 2) || matches!(extended, 1 | 2 | 11 | 12)
}

/// Size and scale asked of the remote desktop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DesktopSize {
    pub width: u32,
    pub height: u32,
    /// Percent, as Windows display settings: 100, 125, 150…
    pub scale: u32,
}

/// Limits of the RDP protocol for the remote desktop size.
const MIN_SIDE: i32 = 200;
const MAX_SIDE: i32 = 8192;
const SCALES: [u32; 9] = [100, 125, 150, 175, 200, 250, 300, 400, 500];

/// The remote desktop that fills `area`, at the scale of this screen. The width must be even.
pub fn desktop_size(area: PixelRect, pixels_per_point: f32) -> DesktopSize {
    let width = area.width.clamp(MIN_SIDE, MAX_SIDE) & !1;
    let height = area.height.clamp(MIN_SIDE, MAX_SIDE);
    let wanted = (pixels_per_point * 100.0).round() as i64;
    let scale = SCALES
        .iter()
        .copied()
        .min_by_key(|s| (i64::from(*s) - wanted).abs())
        .unwrap_or(100);
    DesktopSize {
        width: width as u32,
        height: height as u32,
        scale,
    }
}

/// The device scale RDP accepts (100, 140 or 180) that goes with a desktop scale.
pub fn device_scale(scale: u32) -> u32 {
    match scale {
        0..140 => 100,
        140..180 => 140,
        _ => 180,
    }
}

/// A session shown inside the main window.
pub trait EmbeddedSession {
    /// Events since the last call.
    fn take_events(&mut self) -> Vec<RdpEvent>;
    /// Shows the session over `bounds`, or hides it with `None`.
    fn place(&mut self, bounds: Option<PixelRect>);
    /// Asks the remote desktop to take this size; only after sign-in. False if refused.
    fn resize_desktop(&mut self, size: DesktopSize) -> bool;
    /// Detaches the session to the whole screen; the control's bar brings it back.
    fn full_screen(&mut self);
    /// The monitor the session is on, in pixels: its size when on the whole screen.
    fn screen(&self) -> Option<PixelRect>;
    /// Readable explanation of a disconnection reason.
    fn disconnect_text(&self, reason: i32) -> String;
    /// A small picture of the remote desktop as shown now; only while it is on screen.
    /// `None` when it cannot be taken or shows nothing yet.
    fn snapshot(&self) -> Option<crate::preview::Thumbnail> {
        None
    }
}

/// A session that draws nothing and reports nothing: what tests get.
pub struct Idle;

impl EmbeddedSession for Idle {
    fn take_events(&mut self) -> Vec<RdpEvent> {
        Vec::new()
    }
    fn place(&mut self, _bounds: Option<PixelRect>) {}
    fn resize_desktop(&mut self, _size: DesktopSize) -> bool {
        true
    }
    fn full_screen(&mut self) {}
    fn screen(&self) -> Option<PixelRect> {
        None
    }
    fn disconnect_text(&self, reason: i32) -> String {
        format!("reason {reason}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(width: i32, height: i32) -> PixelRect {
        PixelRect {
            x: 0,
            y: 0,
            width,
            height,
        }
    }

    #[test]
    fn points_become_pixels() {
        let rect = PixelRect::from_points((0.0, 30.5), (800.0, 600.0), 1.5);
        assert_eq!(
            rect,
            PixelRect {
                x: 0,
                y: 46,
                width: 1200,
                height: 854
            }
        );
        let unknown = PixelRect::from_points((f32::INFINITY, 0.0), (f32::NEG_INFINITY, 0.0), 1.0);
        assert_eq!((unknown.x, unknown.width), (0, 1));
    }

    #[test]
    fn the_desktop_fills_the_area_within_rdp_limits() {
        assert_eq!(
            desktop_size(area(1601, 900), 1.0),
            DesktopSize {
                width: 1600,
                height: 900,
                scale: 100
            }
        );
        let tiny = desktop_size(area(10, 10), 1.0);
        assert_eq!((tiny.width, tiny.height), (200, 200));
        let huge = desktop_size(area(20_000, 9000), 1.0);
        assert_eq!((huge.width, huge.height), (8192, 8192));
    }

    #[test]
    fn the_scale_follows_the_screen() {
        assert_eq!(desktop_size(area(800, 600), 1.25).scale, 125);
        assert_eq!(desktop_size(area(800, 600), 1.5).scale, 150);
        assert_eq!(desktop_size(area(800, 600), 2.2).scale, 200);
        assert_eq!(device_scale(100), 100);
        assert_eq!(device_scale(150), 140);
        assert_eq!(device_scale(200), 180);
    }

    #[test]
    fn only_the_user_ending_the_session_closes_the_tab() {
        assert!(ended_by_user(1, 0) && ended_by_user(2, 0));
        // Signed out from the remote Start menu: the server ends it, for that reason.
        assert!(ended_by_user(3, 12));
        // Network lost, taken over by another connection, server idle timeout.
        assert!(!ended_by_user(264, 0) && !ended_by_user(3, 5) && !ended_by_user(3, 3));
    }
}

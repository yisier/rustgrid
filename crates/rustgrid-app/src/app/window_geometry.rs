//! Persistence for the main window's size, position and maximized state.
//!
//! The geometry is stored in `settings.json` (`window_geometry`) and read before the main window
//! opens, so the first frame already has the right bounds. It belongs to 启动时恢复
//! (`restore_session`): with that off the app always opens the default centered window and does
//! not keep new geometry. Saved bounds are checked against the currently attached displays: when
//! the monitor they were captured on is gone or the resolution shrank so the window would no
//! longer be visible, startup falls back to the default centered window.

use gpui::{App, Bounds, DisplayId, Pixels, Window, WindowBounds, point, px, size};
use rustgrid_config::WindowGeometry;

use super::AppView;

/// The default main-window size, used on first launch and whenever saved geometry cannot be used.
pub(super) const DEFAULT_WINDOW_WIDTH: f32 = 1100.0;
pub(super) const DEFAULT_WINDOW_HEIGHT: f32 = 720.0;

/// The minimum part of a saved window that must lie on one display for it to be restored there.
const MIN_VISIBLE_WIDTH: f32 = 120.0;
const MIN_VISIBLE_HEIGHT: f32 = 48.0;

/// The default main-window bounds, centered on the primary display.
pub(super) fn default_window_bounds(cx: &App) -> Bounds<Pixels> {
    Bounds::centered(
        None,
        size(px(DEFAULT_WINDOW_WIDTH), px(DEFAULT_WINDOW_HEIGHT)),
        cx,
    )
}

/// Resolve the initial main-window bounds and its target display from the saved settings.
///
/// The returned display id is the display containing the restored window; passing it through
/// `WindowOptions::display_id` keeps a window remembered on a secondary monitor there instead of
/// letting the platform drop its bounds for the primary display's default.
pub(super) fn startup_window_location(
    restore_session: bool,
    saved: Option<WindowGeometry>,
    cx: &App,
) -> (WindowBounds, Option<DisplayId>) {
    if restore_session && let Some(geometry) = saved {
        let displays: Vec<(DisplayId, Bounds<Pixels>)> = cx
            .displays()
            .into_iter()
            .map(|display| (display.id(), display.visible_bounds()))
            .collect();
        if let Some((window_bounds, display_id)) = restored_window_bounds(geometry, &displays) {
            return (window_bounds, Some(display_id));
        }
    }
    (WindowBounds::Windowed(default_window_bounds(cx)), None)
}

/// Validate saved geometry against the attached displays and turn it into `WindowBounds`.
///
/// A geometry is usable when its values are finite and positive, enough of the window lies inside
/// one display's visible area to be seen and grabbed, and the window's center is on that display
/// (the platform window backends place a window by its center). Among displays that qualify, the
/// one with the largest visible overlap wins. `None` means startup should fall back to the default
/// centered window.
fn restored_window_bounds(
    geometry: WindowGeometry,
    displays: &[(DisplayId, Bounds<Pixels>)],
) -> Option<(WindowBounds, DisplayId)> {
    if !geometry.x.is_finite()
        || !geometry.y.is_finite()
        || !geometry.width.is_finite()
        || !geometry.height.is_finite()
        || geometry.width <= 0.0
        || geometry.height <= 0.0
    {
        return None;
    }
    let bounds = Bounds {
        origin: point(px(geometry.x), px(geometry.y)),
        size: size(px(geometry.width), px(geometry.height)),
    };
    let center = bounds.center();
    let mut best: Option<(DisplayId, f32)> = None;
    for (display_id, display_bounds) in displays {
        let visible = bounds.intersect(display_bounds);
        let width = visible.size.width.as_f32();
        let height = visible.size.height.as_f32();
        if width < MIN_VISIBLE_WIDTH || height < MIN_VISIBLE_HEIGHT {
            continue;
        }
        if !display_bounds.contains(&center) {
            continue;
        }
        let area = width * height;
        if best.is_none_or(|(_, best_area)| area > best_area) {
            best = Some((*display_id, area));
        }
    }
    let (display_id, _) = best?;
    let window_bounds = if geometry.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    };
    Some((window_bounds, display_id))
}

/// The geometry to persist for a window: its restore bounds and whether it is maximized.
///
/// `Window::window_bounds` already carries the restore size while maximized (and unfullscreens a
/// fullscreen window), which is exactly the bounds `WindowBounds::Maximized` expects next launch.
pub(super) fn window_geometry_from_window(window: &Window) -> Option<WindowGeometry> {
    let window_bounds = window.window_bounds();
    let maximized = matches!(window_bounds, WindowBounds::Maximized(_));
    let bounds = window_bounds.get_bounds();
    let geometry = WindowGeometry {
        x: bounds.origin.x.as_f32(),
        y: bounds.origin.y.as_f32(),
        width: bounds.size.width.as_f32(),
        height: bounds.size.height.as_f32(),
        maximized,
    };
    (geometry.x.is_finite()
        && geometry.y.is_finite()
        && geometry.width.is_finite()
        && geometry.height.is_finite()
        && geometry.width > 0.0
        && geometry.height > 0.0)
        .then_some(geometry)
}

impl AppView {
    /// Remember the live main-window geometry so the close path and settings writes have the
    /// latest bounds/maximized state.
    pub(super) fn capture_window_geometry(&mut self, window: &Window) {
        if let Some(geometry) = window_geometry_from_window(window) {
            self.window_geometry = Some(geometry);
        }
    }

    /// Record the final main-window geometry (when a window is available) and write settings.
    /// Called on every path that closes the main window, after the unsaved-work guard allows it.
    pub(crate) fn persist_main_window_close(&mut self, window: Option<&Window>) {
        if let Some(window) = window {
            self.capture_window_geometry(window);
        }
        self.persist_settings();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(width), px(height)),
        }
    }

    fn geometry(x: f32, y: f32, width: f32, height: f32, maximized: bool) -> WindowGeometry {
        WindowGeometry {
            x,
            y,
            width,
            height,
            maximized,
        }
    }

    #[test]
    fn restores_windowed_geometry_on_its_display() {
        let primary = DisplayId::new(1);
        let displays = [(primary, display(0.0, 0.0, 1920.0, 1080.0))];
        let saved = geometry(120.0, 80.0, 1000.0, 700.0, false);
        let (window_bounds, display_id) =
            restored_window_bounds(saved, &displays).expect("geometry is visible");
        assert_eq!(display_id, primary);
        assert!(
            matches!(window_bounds, WindowBounds::Windowed(bounds) if bounds == Bounds {
                origin: point(px(120.0), px(80.0)),
                size: size(px(1000.0), px(700.0)),
            })
        );
    }

    #[test]
    fn restores_maximized_state_with_the_restore_bounds() {
        let primary = DisplayId::new(1);
        let displays = [(primary, display(0.0, 0.0, 1920.0, 1080.0))];
        let saved = geometry(-40.0, 20.0, 1280.0, 800.0, true);
        let (window_bounds, display_id) =
            restored_window_bounds(saved, &displays).expect("geometry is visible");
        assert_eq!(display_id, primary);
        assert!(
            matches!(window_bounds, WindowBounds::Maximized(bounds) if bounds == Bounds {
                origin: point(px(-40.0), px(20.0)),
                size: size(px(1280.0), px(800.0)),
            })
        );
    }

    #[test]
    fn restores_on_a_secondary_display_with_negative_coordinates() {
        let primary = DisplayId::new(1);
        let secondary = DisplayId::new(2);
        let displays = [
            (primary, display(0.0, 0.0, 1920.0, 1080.0)),
            (secondary, display(-2560.0, 0.0, 2560.0, 1440.0)),
        ];
        let saved = geometry(-2400.0, 100.0, 1600.0, 900.0, false);
        let (_, display_id) =
            restored_window_bounds(saved, &displays).expect("geometry is visible");
        assert_eq!(display_id, secondary);
    }

    #[test]
    fn falls_back_when_saved_position_is_off_every_display() {
        let displays = [(DisplayId::new(1), display(0.0, 0.0, 1920.0, 1080.0))];
        // The remembered monitor was disconnected; its old position is far to the right.
        let saved = geometry(3000.0, 100.0, 1200.0, 800.0, true);
        assert!(restored_window_bounds(saved, &displays).is_none());
    }

    #[test]
    fn falls_back_when_too_little_of_the_window_is_visible() {
        let displays = [(DisplayId::new(1), display(0.0, 0.0, 1920.0, 1080.0))];
        // Only 100px of width remains on screen, below the 120px visibility threshold.
        let saved = geometry(-1100.0, 100.0, 1200.0, 800.0, false);
        assert!(restored_window_bounds(saved, &displays).is_none());
        // Only 40px of height remains visible, below the 48px threshold.
        let saved = geometry(100.0, -760.0, 1200.0, 800.0, false);
        assert!(restored_window_bounds(saved, &displays).is_none());
    }

    #[test]
    fn rejects_invalid_saved_dimensions() {
        let displays = [(DisplayId::new(1), display(0.0, 0.0, 1920.0, 1080.0))];
        for saved in [
            geometry(0.0, 0.0, 0.0, 700.0, false),
            geometry(0.0, 0.0, 1000.0, -10.0, false),
            geometry(f32::NAN, 0.0, 1000.0, 700.0, false),
            geometry(0.0, f32::INFINITY, 1000.0, 700.0, false),
        ] {
            assert!(restored_window_bounds(saved, &displays).is_none());
        }
    }
}

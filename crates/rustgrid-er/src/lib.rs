//! Engine-agnostic ER diagram geometry for RustGrid.
//!
//! [`rustgrid_core::ErGraph`] says *what* the diagram shows; this crate decides *where*:
//! box metrics ([`geometry`]), the automatic layout ([`layout`]), relationship lines with
//! crow's-foot ends ([`route`]), a drawable [`scene::Scene`] with hit testing and culling, and
//! the SVG export ([`svg`]). It has no UI or database dependency, so everything is unit-tested
//! here and the app only paints what a `Scene` describes.

pub mod geometry;
pub mod layout;
pub mod route;
pub mod scene;
pub mod svg;

pub use geometry::{BoxLayout, BoxMetrics, ColumnMarker, Point, Rect, Size};
pub use layout::{LayoutOptions, append_below, auto_layout};
pub use route::{EdgePath, Glyph, route_edge};
pub use scene::{Scene, fit_view, zoom_about};
pub use svg::{SvgPalette, to_svg};

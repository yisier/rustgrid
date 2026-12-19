#![allow(non_camel_case_types)]

//! Build-time stub for `moxcms` 0.8 used by RustGrid's vendored `image` crate.
//!
//! RustGrid only decodes ordinary sRGB PNG/JPEG/GIF/BMP/WebP/TIFF/ICO data through `image`.
//! The real `moxcms` (and its `pxfm` math dependency) exists solely for `image`'s CICP /
//! colour-space conversion API, which the application never calls. Keeping the type surface
//! below lets `image` compile while the real implementation is not linked. `create_transform_*`
//! returns `Err(())`, so `CicpTransform::new` reports unsupported instead of silently doing a
//! no-op conversion.

use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CicpColorPrimaries {
    Bt709,
    Unspecified,
    Bt470M,
    Bt470Bg,
    Bt601,
    Smpte240,
    GenericFilm,
    Bt2020,
    Xyz,
    Smpte431,
    Smpte432,
    Ebu3213,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferCharacteristics {
    Bt709,
    Unspecified,
    Bt470M,
    Bt470Bg,
    Bt601,
    Smpte240,
    Linear,
    Log100,
    Log100sqrt10,
    Iec61966,
    Bt1361,
    Srgb,
    Bt202010bit,
    Bt202012bit,
    Smpte2084,
    Smpte428,
    Hlg,
}

impl TransferCharacteristics {
    pub fn linearize(self, value: f32) -> f32 {
        value
    }

    pub fn gamma(self, value: f32) -> f32 {
        value
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatrixCoefficients {
    Identity,
    Unspecified,
    Bt709,
    Fcc,
    Bt470Bg,
    Smpte170m,
    Smpte240m,
    YCgCo,
    Bt2020Ncl,
    Bt2020Cl,
    Smpte2085,
    ChromaticityDerivedNCL,
    ChromaticityDerivedCL,
    ICtCp,
}

#[derive(Clone, Copy, Debug)]
pub struct CicpProfile {
    pub color_primaries: CicpColorPrimaries,
    pub transfer_characteristics: TransferCharacteristics,
    pub matrix_coefficients: MatrixCoefficients,
    pub full_range: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TransformOptions;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    Rgb,
    Rgba,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorPrimaries {
    BT_709,
    BT_470M,
    BT_470BG,
    BT_601,
    SMPTE_240,
    GENERIC_FILM,
    BT_2020,
    XYZ,
    DISPLAY_P3,
    EBU_3213,
}

#[derive(Clone, Copy, Debug)]
pub struct Chromaticity {
    pub x: f32,
    pub y: f32,
}

impl Chromaticity {
    pub const D65: Self = Self { x: 0.3127, y: 0.3290 };

    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Matrix3f {
    pub v: [[f32; 3]; 3],
}

impl ColorPrimaries {
    pub fn transform_to_xyz(self, _whitepoint: Chromaticity) -> Matrix3f {
        // Only `derived_luminance` reads row 1 of this matrix; the standard Rec. 709
        // luminance coefficients keep grayscale -> RGB conversions neutral.
        Matrix3f {
            v: [
                [1.0, 0.0, 0.0],
                [0.2126, 0.7152, 0.0722],
                [0.0, 0.0, 1.0],
            ],
        }
    }
}

pub trait TransformExecutor<T> {
    fn transform(&self, _input: &[T], _output: &mut [T]) -> Result<(), ()>;
}

#[derive(Clone, Debug)]
pub struct ColorProfile;

impl ColorProfile {
    pub fn new_srgb() -> Self {
        Self
    }

    pub fn update_rgb_colorimetry_from_cicp(&mut self, _profile: CicpProfile) {}

    pub fn map_layout(&self, layout: Layout) -> (&ColorProfile, Layout) {
        (self, layout)
    }

    fn unsupported<P: 'static>(
        &self,
    ) -> Result<Arc<dyn TransformExecutor<P> + Send + Sync>, ()> {
        Err(())
    }

    pub fn create_transform_f32(
        &self,
        _from_layout: Layout,
        _into: &ColorProfile,
        _into_layout: Layout,
        _options: TransformOptions,
    ) -> Result<Arc<dyn TransformExecutor<f32> + Send + Sync>, ()> {
        self.unsupported()
    }

    pub fn create_transform_8bit<P: 'static>(
        &self,
        _from_layout: Layout,
        _into: &ColorProfile,
        _into_layout: Layout,
        _options: TransformOptions,
    ) -> Result<Arc<dyn TransformExecutor<P> + Send + Sync>, ()> {
        self.unsupported()
    }

    pub fn create_transform_16bit<P: 'static>(
        &self,
        _from_layout: Layout,
        _into: &ColorProfile,
        _into_layout: Layout,
        _options: TransformOptions,
    ) -> Result<Arc<dyn TransformExecutor<P> + Send + Sync>, ()> {
        self.unsupported()
    }
}

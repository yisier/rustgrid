//! Engine-agnostic spatial value decoding.
//!
//! Drivers hand geometry values to the app as readable WKT plus their SRID, instead of raw
//! binary. This module owns the shared pieces:
//!
//! - WKB / EWKB / ISO WKB decoding (PostGIS, MySQL, GeoPackage, ...),
//! - MySQL's internal geometry format (a 4-byte little-endian SRID followed by WKB),
//! - hex-encoded EWKB and EWKT text (PostGIS text projections),
//! - SQL Server's CLR `geometry` / `geography` serialization ([MS-SSCLRT]),
//! - WKT parsing for previews and validation.
//!
//! The parsed [`Geometry`] keeps enough structure for the UI to draw a preview; coordinates
//! always carry X/Y plus optional Z/M. Formatting outputs canonical WKT.

/// Which extra ordinates a geometry carries.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Dimensions {
    pub has_z: bool,
    pub has_m: bool,
}

impl Dimensions {
    pub fn new(has_z: bool, has_m: bool) -> Self {
        Self { has_z, has_m }
    }

    /// WKT keyword suffix (`""`, `" Z"`, `" M"`, `" ZM"`).
    pub fn suffix(self) -> &'static str {
        match (self.has_z, self.has_m) {
            (false, false) => "",
            (true, false) => " Z",
            (false, true) => " M",
            (true, true) => " ZM",
        }
    }

    /// How many numbers one coordinate tuple carries.
    pub fn arity(self) -> usize {
        2 + usize::from(self.has_z) + usize::from(self.has_m)
    }

    pub fn any(self) -> bool {
        self.has_z || self.has_m
    }
}

/// One coordinate tuple. Z/M are `None` for 2D geometries.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Coord {
    pub x: f64,
    pub y: f64,
    pub z: Option<f64>,
    pub m: Option<f64>,
}

impl Coord {
    pub fn new(x: f64, y: f64) -> Self {
        Self {
            x,
            y,
            z: None,
            m: None,
        }
    }
}

/// A decoded geometry: structure plus the SRID when the source carried one.
#[derive(Debug, Clone, PartialEq)]
pub struct Geometry {
    pub srid: Option<u32>,
    pub dims: Dimensions,
    pub kind: GeometryKind,
}

/// The geometry family. `None` coordinates are empty points.
#[derive(Debug, Clone, PartialEq)]
pub enum GeometryKind {
    Point(Option<Coord>),
    LineString(Vec<Coord>),
    Polygon(Vec<Vec<Coord>>),
    MultiPoint(Vec<Option<Coord>>),
    MultiLineString(Vec<Vec<Coord>>),
    MultiPolygon(Vec<Vec<Vec<Coord>>>),
    GeometryCollection(Vec<Geometry>),
}

impl Geometry {
    pub fn new(kind: GeometryKind, dims: Dimensions, srid: Option<u32>) -> Self {
        Self { srid, dims, kind }
    }

    /// The WKT keyword without the dimension suffix (`POINT`, `MULTIPOLYGON`, ...).
    pub fn type_name(&self) -> &'static str {
        match self.kind {
            GeometryKind::Point(_) => "POINT",
            GeometryKind::LineString(_) => "LINESTRING",
            GeometryKind::Polygon(_) => "POLYGON",
            GeometryKind::MultiPoint(_) => "MULTIPOINT",
            GeometryKind::MultiLineString(_) => "MULTILINESTRING",
            GeometryKind::MultiPolygon(_) => "MULTIPOLYGON",
            GeometryKind::GeometryCollection(_) => "GEOMETRYCOLLECTION",
        }
    }

    /// Canonical WKT (no SRID prefix).
    pub fn to_wkt(&self) -> String {
        let mut out = String::new();
        self.write_wkt(&mut out);
        out
    }

    /// EWKT: `SRID=n;WKT` when the geometry carries a non-zero SRID.
    pub fn to_ewkt(&self) -> String {
        match self.srid {
            Some(srid) if srid != 0 => format!("SRID={srid};{}", self.to_wkt()),
            _ => self.to_wkt(),
        }
    }

    fn write_wkt(&self, out: &mut String) {
        out.push_str(self.type_name());
        out.push_str(self.dims.suffix());
        let paren = if self.dims.any() { " (" } else { "(" };
        match &self.kind {
            GeometryKind::Point(point) => match point {
                Some(coord) => {
                    out.push_str(paren);
                    write_coord(out, coord, self.dims);
                    out.push(')');
                }
                None => out.push_str(" EMPTY"),
            },
            GeometryKind::LineString(points) => {
                if points.is_empty() {
                    out.push_str(" EMPTY");
                } else {
                    out.push_str(paren);
                    write_coord_list(out, points, self.dims);
                    out.push(')');
                }
            }
            GeometryKind::Polygon(rings) => {
                if rings.is_empty() {
                    out.push_str(" EMPTY");
                } else {
                    out.push_str(paren);
                    write_rings(out, rings, self.dims);
                    out.push(')');
                }
            }
            GeometryKind::MultiPoint(points) => {
                if points.is_empty() {
                    out.push_str(" EMPTY");
                } else {
                    out.push_str(paren);
                    for (index, point) in points.iter().enumerate() {
                        if index > 0 {
                            out.push(',');
                        }
                        match point {
                            Some(coord) => {
                                out.push('(');
                                write_coord(out, coord, self.dims);
                                out.push(')');
                            }
                            None => out.push_str("EMPTY"),
                        }
                    }
                    out.push(')');
                }
            }
            GeometryKind::MultiLineString(lines) => {
                if lines.is_empty() {
                    out.push_str(" EMPTY");
                } else {
                    out.push_str(paren);
                    for (index, line) in lines.iter().enumerate() {
                        if index > 0 {
                            out.push(',');
                        }
                        if line.is_empty() {
                            out.push_str("EMPTY");
                        } else {
                            out.push('(');
                            write_coord_list(out, line, self.dims);
                            out.push(')');
                        }
                    }
                    out.push(')');
                }
            }
            GeometryKind::MultiPolygon(polygons) => {
                if polygons.is_empty() {
                    out.push_str(" EMPTY");
                } else {
                    out.push_str(paren);
                    for (index, polygon) in polygons.iter().enumerate() {
                        if index > 0 {
                            out.push(',');
                        }
                        if polygon.is_empty() {
                            out.push_str("EMPTY");
                        } else {
                            out.push('(');
                            write_rings(out, polygon, self.dims);
                            out.push(')');
                        }
                    }
                    out.push(')');
                }
            }
            GeometryKind::GeometryCollection(geometries) => {
                if geometries.is_empty() {
                    out.push_str(" EMPTY");
                } else {
                    out.push_str(paren);
                    for (index, geometry) in geometries.iter().enumerate() {
                        if index > 0 {
                            out.push(',');
                        }
                        geometry.write_wkt(out);
                    }
                    out.push(')');
                }
            }
        }
    }

    /// Total number of coordinate tuples, for preview summaries.
    pub fn coordinate_count(&self) -> usize {
        match &self.kind {
            GeometryKind::Point(point) => usize::from(point.is_some()),
            GeometryKind::LineString(points) => points.len(),
            GeometryKind::Polygon(rings) => rings.iter().map(Vec::len).sum(),
            GeometryKind::MultiPoint(points) => {
                points.iter().filter(|point| point.is_some()).count()
            }
            GeometryKind::MultiLineString(lines) => lines.iter().map(Vec::len).sum(),
            GeometryKind::MultiPolygon(polygons) => polygons
                .iter()
                .flat_map(|rings| rings.iter())
                .map(Vec::len)
                .sum(),
            GeometryKind::GeometryCollection(geometries) => {
                geometries.iter().map(Geometry::coordinate_count).sum()
            }
        }
    }
}

fn write_rings(out: &mut String, rings: &[Vec<Coord>], dims: Dimensions) {
    for (index, ring) in rings.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push('(');
        write_coord_list(out, ring, dims);
        out.push(')');
    }
}

fn write_coord_list(out: &mut String, points: &[Coord], dims: Dimensions) {
    for (index, coord) in points.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        write_coord(out, coord, dims);
    }
}

fn write_coord(out: &mut String, coord: &Coord, dims: Dimensions) {
    write_number(out, coord.x);
    out.push(' ');
    write_number(out, coord.y);
    if dims.has_z {
        out.push(' ');
        write_number(out, coord.z.unwrap_or(0.0));
    }
    if dims.has_m {
        out.push(' ');
        write_number(out, coord.m.unwrap_or(0.0));
    }
}

fn write_number(out: &mut String, value: f64) {
    // WKT has no `NaN`/`infinity`; a missing Z/M value is written as 0.
    let value = if value.is_finite() { value } else { 0.0 };
    // Avoid `-0` while keeping integral values compact (`1`, not `1.0`).
    let value = if value == 0.0 { 0.0 } else { value };
    use std::fmt::Write as _;
    let _ = write!(out, "{value}");
}

// ── WKB / EWKB decoding ────────────────────────────────────────────────────────────────────────

struct WkbReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> WkbReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn read_u8(&mut self) -> Option<u8> {
        let byte = *self.data.get(self.pos)?;
        self.pos += 1;
        Some(byte)
    }

    fn read_u32(&mut self, little: bool) -> Option<u32> {
        let bytes: [u8; 4] = self.data.get(self.pos..self.pos + 4)?.try_into().ok()?;
        self.pos += 4;
        Some(if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    }

    fn read_f64(&mut self, little: bool) -> Option<f64> {
        let bytes: [u8; 8] = self.data.get(self.pos..self.pos + 8)?.try_into().ok()?;
        self.pos += 8;
        Some(if little {
            f64::from_le_bytes(bytes)
        } else {
            f64::from_be_bytes(bytes)
        })
    }

    fn read_coord(&mut self, little: bool, dims: Dimensions) -> Option<Coord> {
        let x = self.read_f64(little)?;
        let y = self.read_f64(little)?;
        let z = if dims.has_z {
            Some(self.read_f64(little)?)
        } else {
            None
        };
        let m = if dims.has_m {
            Some(self.read_f64(little)?)
        } else {
            None
        };
        Some(Coord { x, y, z, m })
    }

    fn read_coord_list(&mut self, little: bool, dims: Dimensions) -> Option<Vec<Coord>> {
        let count = self.read_u32(little)? as usize;
        // Every coordinate needs at least 16 bytes; reject absurd counts before allocating.
        if count.saturating_mul(16) > self.remaining() {
            return None;
        }
        let mut points = Vec::with_capacity(count);
        for _ in 0..count {
            points.push(self.read_coord(little, dims)?);
        }
        Some(points)
    }

    fn read_geometry(&mut self) -> Option<Geometry> {
        let order = self.read_u8()?;
        let little = match order {
            0 => false,
            1 => true,
            _ => return None,
        };
        let raw_type = self.read_u32(little)?;
        let mut type_word = raw_type;
        let mut dims = Dimensions::default();
        if type_word & 0x8000_0000 != 0 {
            dims.has_z = true;
            type_word &= !0x8000_0000;
        }
        if type_word & 0x4000_0000 != 0 {
            dims.has_m = true;
            type_word &= !0x4000_0000;
        }
        let has_srid = type_word & 0x2000_0000 != 0;
        type_word &= !0x2000_0000;
        // ISO WKB encodes dimensions as +1000/+2000/+3000 on the geometry type.
        if type_word >= 1000 {
            match type_word / 1000 {
                1 => dims.has_z = true,
                2 => dims.has_m = true,
                3 => {
                    dims.has_z = true;
                    dims.has_m = true;
                }
                _ => return None,
            }
            type_word %= 1000;
        }
        let srid = if has_srid {
            let value = self.read_u32(little)?;
            (value != 0).then_some(value)
        } else {
            None
        };

        let kind = match type_word {
            1 => {
                let coord = self.read_coord(little, dims)?;
                if coord.x.is_nan() || coord.y.is_nan() {
                    GeometryKind::Point(None)
                } else {
                    GeometryKind::Point(Some(coord))
                }
            }
            2 => GeometryKind::LineString(self.read_coord_list(little, dims)?),
            3 => {
                let count = self.read_u32(little)? as usize;
                if count.saturating_mul(4) > self.remaining() {
                    return None;
                }
                let mut rings = Vec::with_capacity(count);
                for _ in 0..count {
                    rings.push(self.read_coord_list(little, dims)?);
                }
                GeometryKind::Polygon(rings)
            }
            4 => {
                let count = self.read_u32(little)? as usize;
                if count.saturating_mul(5) > self.remaining() {
                    return None;
                }
                let mut points = Vec::with_capacity(count);
                for _ in 0..count {
                    let child = self.read_geometry()?;
                    match child.kind {
                        GeometryKind::Point(point) => points.push(point),
                        _ => return None,
                    }
                }
                GeometryKind::MultiPoint(points)
            }
            5 => {
                let count = self.read_u32(little)? as usize;
                if count.saturating_mul(5) > self.remaining() {
                    return None;
                }
                let mut lines = Vec::with_capacity(count);
                for _ in 0..count {
                    let child = self.read_geometry()?;
                    match child.kind {
                        GeometryKind::LineString(points) => lines.push(points),
                        _ => return None,
                    }
                }
                GeometryKind::MultiLineString(lines)
            }
            6 => {
                let count = self.read_u32(little)? as usize;
                if count.saturating_mul(5) > self.remaining() {
                    return None;
                }
                let mut polygons = Vec::with_capacity(count);
                for _ in 0..count {
                    let child = self.read_geometry()?;
                    match child.kind {
                        GeometryKind::Polygon(rings) => polygons.push(rings),
                        _ => return None,
                    }
                }
                GeometryKind::MultiPolygon(polygons)
            }
            7 => {
                let count = self.read_u32(little)? as usize;
                if count.saturating_mul(5) > self.remaining() {
                    return None;
                }
                let mut geometries = Vec::with_capacity(count);
                for _ in 0..count {
                    geometries.push(self.read_geometry()?);
                }
                GeometryKind::GeometryCollection(geometries)
            }
            _ => return None,
        };
        Some(Geometry { srid, dims, kind })
    }
}

/// Parse WKB or EWKB (also ISO WKB with +1000 dimension offsets) into a [`Geometry`].
/// Returns `None` when the bytes are malformed or the geometry type is unsupported.
pub fn parse_wkb(bytes: &[u8]) -> Option<Geometry> {
    if bytes.len() < 5 {
        return None;
    }
    let mut reader = WkbReader::new(bytes);
    reader.read_geometry()
}

/// Decode MySQL's internal geometry value: a 4-byte little-endian SRID followed by WKB.
/// Some servers/proxies also emit bare WKB without the SRID prefix; both are accepted.
pub fn decode_mysql_geometry(bytes: &[u8]) -> Option<Geometry> {
    if bytes.len() > 4 {
        let prefix_srid = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        if let Some(mut geometry) = parse_wkb(&bytes[4..]) {
            if geometry.srid.is_none() {
                geometry.srid = (prefix_srid != 0).then_some(prefix_srid);
            }
            return Some(geometry);
        }
    }
    parse_wkb(bytes)
}

/// Decode a PostgreSQL `geometry::text` value: hex EWKB (optionally `0x` / `\x` prefixed)
/// or EWKT (`SRID=4326;POINT(...)`). Plain WKT text is accepted as well when it parses.
pub fn decode_geometry_text(text: &str) -> Option<Geometry> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = strip_srid_prefix(trimmed) {
        let mut geometry = parse_wkt(rest)?;
        geometry.srid = parse_srid_number(trimmed).or(geometry.srid);
        return Some(geometry);
    }
    if let Some(hex) = hex_body(trimmed) {
        let bytes = decode_hex(hex)?;
        if let Some(geometry) = parse_wkb(&bytes) {
            return Some(geometry);
        }
    }
    // Some drivers/servers hand back WKT in a spatial column; accept it when it is valid.
    parse_wkt(trimmed)
}

fn strip_srid_prefix(text: &str) -> Option<&str> {
    let (head, rest) = text.split_once(';')?;
    let (key, value) = head.split_once('=')?;
    if !key.trim().eq_ignore_ascii_case("SRID") || value.trim().parse::<u32>().is_err() {
        return None;
    }
    Some(rest.trim())
}

fn parse_srid_number(text: &str) -> Option<u32> {
    let (head, _) = text.split_once(';')?;
    let (key, value) = head.split_once('=')?;
    if !key.trim().eq_ignore_ascii_case("SRID") {
        return None;
    }
    value.trim().parse::<u32>().ok().filter(|srid| *srid != 0)
}

fn hex_body(text: &str) -> Option<&str> {
    if let Some(rest) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        return Some(rest);
    }
    if let Some(rest) = text
        .strip_prefix("\\x")
        .or_else(|| text.strip_prefix("\\X"))
    {
        return Some(rest);
    }
    // Raw hex has an even length and only hex digits; anything else is not hex.
    if text.len() >= 10
        && text.len().is_multiple_of(2)
        && text.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Some(text);
    }
    None
}

fn decode_hex(hex: &str) -> Option<Vec<u8>> {
    let bytes = hex.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let high = (pair[0] as char).to_digit(16)?;
        let low = (pair[1] as char).to_digit(16)?;
        out.push(((high << 4) | low) as u8);
    }
    Some(out)
}

// ── SQL Server CLR UDT serialization ([MS-SSCLRT]) ────────────────────────────────────────────

struct LeReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> LeReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn read_u8(&mut self) -> Option<u8> {
        let byte = *self.data.get(self.pos)?;
        self.pos += 1;
        Some(byte)
    }

    fn read_u32(&mut self) -> Option<u32> {
        if self.remaining() < 4 {
            return None;
        }
        let value = u32::from_le_bytes(self.data[self.pos..self.pos + 4].try_into().ok()?);
        self.pos += 4;
        Some(value)
    }

    fn read_i32(&mut self) -> Option<i32> {
        self.read_u32().map(|value| value as i32)
    }

    fn read_f64(&mut self) -> Option<f64> {
        if self.remaining() < 8 {
            return None;
        }
        let value = f64::from_le_bytes(self.data[self.pos..self.pos + 8].try_into().ok()?);
        self.pos += 8;
        Some(value)
    }
}

#[derive(Debug, Clone, Copy)]
struct SqlShape {
    parent: i32,
    figure_offset: i32,
    kind: u8,
}

#[derive(Debug, Clone, Copy)]
struct SqlFigure {
    point_offset: i32,
}

/// Decode SQL Server's CLR `geometry` / `geography` binary serialization (version 1 and 2).
/// `geography` values are stored latitude-longitude; the result swaps them to the conventional
/// longitude-latitude WKT order.
pub fn decode_sqlserver_spatial(bytes: &[u8], is_geography: bool) -> Option<Geometry> {
    if bytes.len() < 6 {
        return None;
    }
    let mut reader = LeReader::new(bytes);
    let srid_raw = reader.read_i32()?;
    if srid_raw == -1 {
        return None;
    }
    let version = reader.read_u8()?;
    if version != 1 && version != 2 {
        return None;
    }
    let props = reader.read_u8()?;
    let dims = Dimensions::new(props & 0x01 != 0, props & 0x02 != 0);
    let single_point = props & 0x08 != 0;
    let single_line = props & 0x10 != 0;

    let point_count = if single_point {
        1
    } else if single_line {
        2
    } else {
        let count = reader.read_u32()? as usize;
        if count.saturating_mul(16) > reader.remaining() {
            return None;
        }
        count
    };
    let mut raw_points = Vec::with_capacity(point_count);
    for _ in 0..point_count {
        let first = reader.read_f64()?;
        let second = reader.read_f64()?;
        raw_points.push((first, second));
    }
    let mut zs = Vec::new();
    if dims.has_z {
        if point_count.saturating_mul(8) > reader.remaining() {
            return None;
        }
        for _ in 0..point_count {
            zs.push(reader.read_f64()?);
        }
    }
    let mut ms = Vec::new();
    if dims.has_m {
        if point_count.saturating_mul(8) > reader.remaining() {
            return None;
        }
        for _ in 0..point_count {
            ms.push(reader.read_f64()?);
        }
    }

    let mut shapes = Vec::new();
    let figures;
    if single_point || single_line {
        figures = vec![SqlFigure { point_offset: 0 }];
        shapes.push(SqlShape {
            parent: -1,
            figure_offset: 0,
            kind: if single_point { 1 } else { 2 },
        });
    } else {
        let figure_count = reader.read_u32()? as usize;
        if figure_count.saturating_mul(5) > reader.remaining() {
            return None;
        }
        let mut parsed_figures = Vec::with_capacity(figure_count);
        let mut has_curves = false;
        for _ in 0..figure_count {
            let attribute = reader.read_u8()?;
            let point_offset = reader.read_i32()?;
            if version == 2 && attribute == 2 {
                // Arc figures (attribute 2 in v2) cannot be represented as straight WKT;
                // composite curves (3) are treated as their constituent points.
                has_curves = true;
            }
            parsed_figures.push(SqlFigure { point_offset });
        }
        let shape_count = reader.read_u32()? as usize;
        if shape_count.saturating_mul(9) > reader.remaining() {
            return None;
        }
        for _ in 0..shape_count {
            let parent = reader.read_i32()?;
            let figure_offset = reader.read_i32()?;
            let kind = reader.read_u8()?;
            shapes.push(SqlShape {
                parent,
                figure_offset,
                kind,
            });
        }
        // Version 2 appends segment types only when curves are present; ignore them for straight
        // geometries. Curved shapes (8..=11) are left to the raw-byte fallback.
        if version == 2 && shapes.iter().any(|shape| shape.kind >= 8) {
            return None;
        }
        if has_curves {
            // A v2 figure attribute of 2 marks an arc whose interior points are not on the
            // straight chord; refuse rather than draw a wrong shape. (Normal line/point figures
            // use 0/1 in v2.)
            let has_segments = reader.remaining() >= 4;
            if has_segments {
                return None;
            }
        }
        figures = parsed_figures;
    }

    let coords: Vec<Coord> = raw_points
        .into_iter()
        .enumerate()
        .map(|(index, (first, second))| {
            let (x, y) = if is_geography {
                (second, first)
            } else {
                (first, second)
            };
            Coord {
                x,
                y,
                z: zs.get(index).copied(),
                m: ms.get(index).copied(),
            }
        })
        .collect();

    // Each figure's point range runs from its point offset to the next larger offset.
    let mut sorted_offsets: Vec<i32> = figures
        .iter()
        .map(|figure| figure.point_offset)
        .filter(|offset| *offset >= 0)
        .collect();
    sorted_offsets.sort_unstable();
    sorted_offsets.dedup();
    let figure_ranges: Vec<(usize, usize)> = figures
        .iter()
        .map(|figure| {
            let offset = figure.point_offset;
            if offset < 0 {
                return (0, 0);
            }
            let start = offset as usize;
            if start >= coords.len() {
                return (0, 0);
            }
            let next = sorted_offsets
                .iter()
                .copied()
                .find(|candidate| *candidate > offset)
                .map(|value| value as usize)
                .unwrap_or(coords.len())
                .min(coords.len());
            (start, next.max(start))
        })
        .collect();

    // Figures belonging to a shape run from its figure offset up to the next shape's offset.
    let figure_end = |start: i32| -> usize {
        let next = shapes
            .iter()
            .map(|shape| shape.figure_offset)
            .filter(|offset| *offset > start)
            .min()
            .map(|value| value as usize)
            .unwrap_or(figures.len());
        next.min(figures.len())
    };
    let shape_figures = |shape: &SqlShape| -> Vec<(usize, usize)> {
        if shape.figure_offset < 0 {
            return Vec::new();
        }
        let start = shape.figure_offset as usize;
        let end = figure_end(shape.figure_offset).max(start);
        figure_ranges
            .get(start..end)
            .map(<[(usize, usize)]>::to_vec)
            .unwrap_or_default()
    };

    fn build(
        index: usize,
        shapes: &[SqlShape],
        shape_figures: &dyn Fn(&SqlShape) -> Vec<(usize, usize)>,
        coords: &[Coord],
        is_geography: bool,
        dims: Dimensions,
        srid: Option<u32>,
    ) -> Option<Geometry> {
        let shape = *shapes.get(index)?;
        let slices = |shape: &SqlShape| -> Vec<Vec<Coord>> {
            shape_figures(shape)
                .into_iter()
                .map(|(start, end)| coords[start..end].to_vec())
                .collect()
        };
        let kind = match shape.kind {
            1 => {
                let rings = slices(&shape);
                GeometryKind::Point(rings.first().and_then(|points| points.first()).copied())
            }
            2 => {
                let rings = slices(&shape);
                let points = rings.into_iter().next().unwrap_or_default();
                GeometryKind::LineString(points)
            }
            3 => {
                let rings = slices(&shape);
                let ordered = order_polygon_rings(rings, is_geography);
                GeometryKind::Polygon(ordered)
            }
            4..=7 => {
                let mut children = Vec::new();
                for (child_index, child) in shapes.iter().enumerate() {
                    if child.parent == index as i32 {
                        children.push(build(
                            child_index,
                            shapes,
                            shape_figures,
                            coords,
                            is_geography,
                            dims,
                            None,
                        )?);
                    }
                }
                match shape.kind {
                    4 => {
                        let mut points = Vec::new();
                        for child in children {
                            match child.kind {
                                GeometryKind::Point(point) => points.push(point),
                                _ => return None,
                            }
                        }
                        GeometryKind::MultiPoint(points)
                    }
                    5 => {
                        let mut lines = Vec::new();
                        for child in children {
                            match child.kind {
                                GeometryKind::LineString(points) => lines.push(points),
                                _ => return None,
                            }
                        }
                        GeometryKind::MultiLineString(lines)
                    }
                    6 => {
                        let mut polygons = Vec::new();
                        for child in children {
                            match child.kind {
                                GeometryKind::Polygon(rings) => polygons.push(rings),
                                _ => return None,
                            }
                        }
                        GeometryKind::MultiPolygon(polygons)
                    }
                    _ => GeometryKind::GeometryCollection(children),
                }
            }
            _ => return None,
        };
        Some(Geometry { srid, dims, kind })
    }

    let top = shapes
        .iter()
        .position(|shape| shape.parent == -1)
        .unwrap_or(0);
    if shapes.is_empty() {
        return None;
    }
    // Only a single top-level shape is a valid SQL Server spatial value.
    if shapes.iter().filter(|shape| shape.parent == -1).count() != 1 {
        return None;
    }
    build(
        top,
        &shapes,
        &shape_figures,
        &coords,
        is_geography,
        dims,
        (srid_raw > 0).then_some(srid_raw as u32),
    )
}

/// Put a polygon's exterior ring first. `geography` rings follow the OGC counter-clockwise shell
/// rule; `geometry` values already store the exterior ring first.
fn order_polygon_rings(rings: Vec<Vec<Coord>>, is_geography: bool) -> Vec<Vec<Coord>> {
    if !is_geography || rings.len() <= 1 {
        return rings;
    }
    let shell_index = rings
        .iter()
        .position(|ring| ring_signed_area(ring) > 0.0)
        .unwrap_or(0);
    let mut ordered = Vec::with_capacity(rings.len());
    ordered.push(rings[shell_index].clone());
    for (index, ring) in rings.into_iter().enumerate() {
        if index != shell_index {
            ordered.push(ring);
        }
    }
    ordered
}

/// Signed area of a ring (positive = counter-clockwise in a y-up coordinate system).
pub fn ring_signed_area(ring: &[Coord]) -> f64 {
    if ring.len() < 3 {
        return 0.0;
    }
    let mut area = 0.0;
    for index in 0..ring.len() {
        let current = ring[index];
        let next = ring[(index + 1) % ring.len()];
        area += current.x * next.y - next.x * current.y;
    }
    area / 2.0
}

// ── WKT parsing ───────────────────────────────────────────────────────────────────────────────

struct WktParser<'a> {
    text: &'a str,
    pos: usize,
}

impl<'a> WktParser<'a> {
    fn new(text: &'a str) -> Self {
        Self { text, pos: 0 }
    }

    fn rest(&self) -> &'a str {
        &self.text[self.pos..]
    }

    fn skip_ws(&mut self) {
        while let Some(ch) = self.rest().chars().next() {
            if ch.is_whitespace() {
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
    }

    fn peek(&mut self) -> Option<char> {
        self.skip_ws();
        self.rest().chars().next()
    }

    fn eat(&mut self, expected: char) -> bool {
        self.skip_ws();
        if self.rest().starts_with(expected) {
            self.pos += expected.len_utf8();
            true
        } else {
            false
        }
    }

    fn parse_word(&mut self) -> Option<String> {
        self.skip_ws();
        let start = self.pos;
        while let Some(ch) = self.rest().chars().next() {
            if ch.is_ascii_alphabetic() || ch == '_' {
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
        (self.pos > start).then(|| self.text[start..self.pos].to_ascii_uppercase())
    }

    fn peek_keyword(&mut self, keyword: &str) -> bool {
        self.skip_ws();
        let rest = self.rest();
        // `rest` may be arbitrary user text (including multi-byte characters), so slice by
        // `get` to avoid panicking when `keyword.len()` lands inside a UTF-8 character.
        let Some(prefix) = rest.get(..keyword.len()) else {
            return false;
        };
        if !prefix.eq_ignore_ascii_case(keyword) {
            return false;
        }
        !matches!(
            rest.get(keyword.len()..)
                .and_then(|tail| tail.chars().next()),
            Some(ch) if ch.is_ascii_alphabetic() || ch == '_'
        )
    }

    fn parse_number(&mut self) -> Option<f64> {
        self.skip_ws();
        let rest = self.rest();
        let mut end = 0;
        let mut seen_digit = false;
        let bytes = rest.as_bytes();
        if matches!(bytes.first(), Some(b'+') | Some(b'-')) {
            end += 1;
        }
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
            seen_digit = true;
        }
        if end < bytes.len() && bytes[end] == b'.' {
            end += 1;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
                seen_digit = true;
            }
        }
        if !seen_digit {
            return None;
        }
        if end < bytes.len() && (bytes[end] == b'e' || bytes[end] == b'E') {
            let exponent_start = end;
            end += 1;
            if end < bytes.len() && (bytes[end] == b'+' || bytes[end] == b'-') {
                end += 1;
            }
            let digits_start = end;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            if end == digits_start {
                end = exponent_start;
            }
        }
        let value = rest[..end].parse::<f64>().ok()?;
        self.pos += end;
        Some(value)
    }

    fn peek_number_start(&mut self) -> bool {
        self.skip_ws();
        matches!(
            self.rest().as_bytes().first(),
            Some(b'0'..=b'9' | b'+' | b'-' | b'.')
        )
    }

    fn parse_coord(&mut self, dims: &mut Dimensions) -> Option<Coord> {
        let x = self.parse_number()?;
        let y = self.parse_number()?;
        let mut extra = Vec::new();
        while self.peek_number_start() {
            let Some(value) = self.parse_number() else {
                break;
            };
            extra.push(value);
            if extra.len() == 2 {
                break;
            }
        }
        if !dims.any() {
            match extra.len() {
                1 => dims.has_z = true,
                n if n >= 2 => {
                    dims.has_z = true;
                    dims.has_m = true;
                }
                _ => {}
            }
        }
        let z = if dims.has_z {
            extra.first().copied()
        } else {
            None
        };
        let m = if dims.has_m {
            if dims.has_z {
                extra.get(1).copied()
            } else {
                extra.first().copied()
            }
        } else {
            None
        };
        Some(Coord { x, y, z, m })
    }

    fn parse_coord_sequence(&mut self, dims: &mut Dimensions) -> Option<Vec<Coord>> {
        if !self.eat('(') {
            return None;
        }
        let mut points = Vec::new();
        loop {
            points.push(self.parse_coord(dims)?);
            match self.peek()? {
                ',' => {
                    self.eat(',');
                }
                ')' => {
                    self.eat(')');
                    break;
                }
                _ => return None,
            }
        }
        Some(points)
    }

    fn parse_rings(&mut self, dims: &mut Dimensions) -> Option<Vec<Vec<Coord>>> {
        let mut rings = Vec::new();
        loop {
            rings.push(self.parse_coord_sequence(dims)?);
            match self.peek()? {
                ',' => {
                    self.eat(',');
                }
                ')' => {
                    self.eat(')');
                    break;
                }
                _ => return None,
            }
        }
        Some(rings)
    }

    fn parse_polygon_body(&mut self, dims: &mut Dimensions) -> Option<Vec<Vec<Coord>>> {
        if !self.eat('(') {
            return None;
        }
        self.parse_rings(dims)
    }

    fn parse_geometry(&mut self, allow_srid: bool) -> Option<Geometry> {
        let mut srid = None;
        if allow_srid && self.peek_keyword("SRID") {
            let saved = self.pos;
            if self.parse_word().as_deref() == Some("SRID") {
                let ok = self.eat('=');
                let value = if ok { self.parse_number() } else { None };
                let separated = self.eat(';');
                match (ok, value, separated) {
                    (true, Some(value), true) if value >= 0.0 && value.fract() == 0.0 => {
                        srid = (value != 0.0).then_some(value as u32);
                    }
                    _ => {
                        self.pos = saved;
                    }
                }
            } else {
                self.pos = saved;
            }
        }
        let word = self.parse_word()?;
        let types = [
            "GEOMETRYCOLLECTION",
            "MULTILINESTRING",
            "MULTIPOLYGON",
            "MULTIPOINT",
            "LINESTRING",
            "POLYGON",
            "POINT",
        ];
        let mut base = None;
        let mut dims = Dimensions::default();
        for candidate in types {
            if let Some(rest) = word.strip_prefix(candidate) {
                match rest {
                    "" => {
                        base = Some(candidate);
                        break;
                    }
                    "Z" => {
                        base = Some(candidate);
                        dims.has_z = true;
                        break;
                    }
                    "M" => {
                        base = Some(candidate);
                        dims.has_m = true;
                        break;
                    }
                    "ZM" => {
                        base = Some(candidate);
                        dims.has_z = true;
                        dims.has_m = true;
                        break;
                    }
                    _ => {}
                }
            }
        }
        let base = base?;

        if self.peek_keyword("Z") {
            self.parse_word();
            dims.has_z = true;
        } else if self.peek_keyword("M") {
            self.parse_word();
            dims.has_m = true;
        } else if self.peek_keyword("ZM") {
            self.parse_word();
            dims.has_z = true;
            dims.has_m = true;
        }

        if self.peek_keyword("EMPTY") {
            self.parse_word();
            let kind = match base {
                "POINT" => GeometryKind::Point(None),
                "LINESTRING" => GeometryKind::LineString(Vec::new()),
                "POLYGON" => GeometryKind::Polygon(Vec::new()),
                "MULTIPOINT" => GeometryKind::MultiPoint(Vec::new()),
                "MULTILINESTRING" => GeometryKind::MultiLineString(Vec::new()),
                "MULTIPOLYGON" => GeometryKind::MultiPolygon(Vec::new()),
                _ => GeometryKind::GeometryCollection(Vec::new()),
            };
            return Some(Geometry { srid, dims, kind });
        }

        let kind = match base {
            "POINT" => {
                if !self.eat('(') {
                    return None;
                }
                let coord = self.parse_coord(&mut dims)?;
                if !self.eat(')') {
                    return None;
                }
                GeometryKind::Point(Some(coord))
            }
            "LINESTRING" => GeometryKind::LineString(self.parse_coord_sequence(&mut dims)?),
            "POLYGON" => GeometryKind::Polygon(self.parse_polygon_body(&mut dims)?),
            "MULTIPOINT" => {
                if !self.eat('(') {
                    return None;
                }
                let mut points = Vec::new();
                loop {
                    if self.peek_keyword("EMPTY") {
                        self.parse_word();
                        points.push(None);
                    } else if self.eat('(') {
                        let coord = self.parse_coord(&mut dims)?;
                        if !self.eat(')') {
                            return None;
                        }
                        points.push(Some(coord));
                    } else {
                        points.push(Some(self.parse_coord(&mut dims)?));
                    }
                    match self.peek()? {
                        ',' => {
                            self.eat(',');
                        }
                        ')' => {
                            self.eat(')');
                            break;
                        }
                        _ => return None,
                    }
                }
                GeometryKind::MultiPoint(points)
            }
            "MULTILINESTRING" => {
                if !self.eat('(') {
                    return None;
                }
                let mut lines = Vec::new();
                loop {
                    if self.peek_keyword("EMPTY") {
                        self.parse_word();
                        lines.push(Vec::new());
                    } else {
                        lines.push(self.parse_coord_sequence(&mut dims)?);
                    }
                    match self.peek()? {
                        ',' => {
                            self.eat(',');
                        }
                        ')' => {
                            self.eat(')');
                            break;
                        }
                        _ => return None,
                    }
                }
                GeometryKind::MultiLineString(lines)
            }
            "MULTIPOLYGON" => {
                if !self.eat('(') {
                    return None;
                }
                let mut polygons = Vec::new();
                loop {
                    if self.peek_keyword("EMPTY") {
                        self.parse_word();
                        polygons.push(Vec::new());
                    } else {
                        polygons.push(self.parse_polygon_body(&mut dims)?);
                    }
                    match self.peek()? {
                        ',' => {
                            self.eat(',');
                        }
                        ')' => {
                            self.eat(')');
                            break;
                        }
                        _ => return None,
                    }
                }
                GeometryKind::MultiPolygon(polygons)
            }
            "GEOMETRYCOLLECTION" => {
                if !self.eat('(') {
                    return None;
                }
                let mut geometries = Vec::new();
                loop {
                    let geometry = self.parse_geometry(false)?;
                    geometries.push(geometry);
                    match self.peek()? {
                        ',' => {
                            self.eat(',');
                        }
                        ')' => {
                            self.eat(')');
                            break;
                        }
                        _ => return None,
                    }
                }
                GeometryKind::GeometryCollection(geometries)
            }
            _ => return None,
        };
        Some(Geometry { srid, dims, kind })
    }
}

/// Parse WKT or EWKT text into a [`Geometry`]. Accepts all seven OGC types, the `MULTIPOINT`
/// single- and double-parenthesized forms, `EMPTY`, attached or separated `Z`/`M`/`ZM` markers,
/// and an optional `SRID=n;` prefix.
pub fn parse_wkt(text: &str) -> Option<Geometry> {
    let mut parser = WktParser::new(text.trim());
    let geometry = parser.parse_geometry(true)?;
    parser.skip_ws();
    if parser.pos == parser.text.len() {
        Some(geometry)
    } else {
        None
    }
}

/// Whether `text` starts with a recognizable WKT geometry type keyword.
pub fn looks_like_wkt(text: &str) -> bool {
    let trimmed = text.trim_start();
    let trimmed = strip_srid_prefix(trimmed).unwrap_or(trimmed);
    let trimmed = trimmed.trim_start();
    let upper = trimmed
        .chars()
        .take_while(|ch| ch.is_ascii_alphabetic())
        .collect::<String>()
        .to_ascii_uppercase();
    const PREFIXES: [&str; 7] = [
        "POINT",
        "LINESTRING",
        "POLYGON",
        "MULTIPOINT",
        "MULTILINESTRING",
        "MULTIPOLYGON",
        "GEOMETRYCOLLECTION",
    ];
    PREFIXES.iter().any(|prefix| upper.starts_with(prefix))
}

/// Whether a column's declared data type names a spatial geometry type across the supported
/// engines (MySQL spatial types, PostGIS geometry/geography, SQL Server geometry/geography,
/// Oracle SDO_GEOMETRY, ClickHouse geo types).
pub fn is_spatial_type(data_type: &str) -> bool {
    let base = data_type
        .trim()
        .split(['(', ' ', '<'])
        .next()
        .unwrap_or("")
        .trim_matches('"')
        .to_ascii_lowercase();
    // Strip a schema/type qualification such as `public.geometry` or `dbo.geography`.
    let base = base.rsplit('.').next().unwrap_or(&base);
    matches!(
        base,
        "geometry"
            | "geography"
            | "point"
            | "linestring"
            | "polygon"
            | "multipoint"
            | "multilinestring"
            | "multipolygon"
            | "geometrycollection"
            | "sdo_geometry"
            | "ring"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        decode_hex(text).expect("valid hex")
    }

    #[test]
    fn non_ascii_text_is_not_wkt_and_does_not_panic() {
        for text in ["陈伟5", "用户名称", "中文SRID=4326;POINT(1 2)"] {
            assert!(parse_wkt(text).is_none(), "{text:?} is not WKT");
            assert!(
                decode_geometry_text(text).is_none(),
                "{text:?} is not geometry"
            );
            assert!(!looks_like_wkt(text), "{text:?} does not look like WKT");
        }
        assert_eq!(parse_wkt("SRID=4326;POINT(1 2)").unwrap().srid, Some(4326));
    }

    #[test]
    fn parses_ewkb_point_with_srid() {
        // SRID 4326, POINT(116.397 39.908)
        let bytes = hex("0101000020E6100000C520B07268195D404E62105839F44340");
        let geometry = parse_wkb(&bytes).unwrap();
        assert_eq!(geometry.srid, Some(4326));
        assert_eq!(geometry.type_name(), "POINT");
        assert_eq!(geometry.to_wkt(), "POINT(116.397 39.908)");
    }

    #[test]
    fn parses_ewkb_polygon_with_hole() {
        // SRID 4326, POLYGON((0 0,10 0,10 10,0 10,0 0),(2 2,4 2,4 4,2 4,2 2))
        let mut wkb = Vec::new();
        wkb.push(1u8);
        wkb.extend_from_slice(&0x2000_0003u32.to_le_bytes());
        wkb.extend_from_slice(&4326u32.to_le_bytes());
        wkb.extend_from_slice(&2u32.to_le_bytes());
        let rings: [[(f64, f64); 5]; 2] = [
            [
                (0.0, 0.0),
                (10.0, 0.0),
                (10.0, 10.0),
                (0.0, 10.0),
                (0.0, 0.0),
            ],
            [(2.0, 2.0), (4.0, 2.0), (4.0, 4.0), (2.0, 4.0), (2.0, 2.0)],
        ];
        for ring in rings {
            wkb.extend_from_slice(&(ring.len() as u32).to_le_bytes());
            for (x, y) in ring {
                wkb.extend_from_slice(&x.to_le_bytes());
                wkb.extend_from_slice(&y.to_le_bytes());
            }
        }
        let geometry = parse_wkb(&wkb).unwrap();
        assert_eq!(
            geometry.to_wkt(),
            "POLYGON((0 0,10 0,10 10,0 10,0 0),(2 2,4 2,4 4,2 4,2 2))"
        );
        assert_eq!(geometry.srid, Some(4326));
        assert_eq!(geometry.coordinate_count(), 10);
    }

    #[test]
    fn parses_iso_wkb_with_z() {
        // ISO WKB POINT Z (1 2 3): type 1001
        let mut wkb = Vec::new();
        wkb.push(1u8);
        wkb.extend_from_slice(&1001u32.to_le_bytes());
        for value in [1.0f64, 2.0, 3.0] {
            wkb.extend_from_slice(&value.to_le_bytes());
        }
        let geometry = parse_wkb(&wkb).unwrap();
        assert_eq!(geometry.to_wkt(), "POINT Z (1 2 3)");
        assert_eq!(geometry.dims, Dimensions::new(true, false));
    }

    #[test]
    fn parses_ewkb_z_and_m_and_empty_point() {
        let mut wkb = Vec::new();
        wkb.push(1u8);
        wkb.extend_from_slice(&0xC000_0001u32.to_le_bytes()); // Z|M point
        for value in [1.0f64, 2.0, 3.0, 4.0] {
            wkb.extend_from_slice(&value.to_le_bytes());
        }
        let geometry = parse_wkb(&wkb).unwrap();
        assert_eq!(geometry.to_wkt(), "POINT ZM (1 2 3 4)");

        let mut empty = Vec::new();
        empty.push(1u8);
        empty.extend_from_slice(&1u32.to_le_bytes());
        empty.extend_from_slice(&f64::NAN.to_le_bytes());
        empty.extend_from_slice(&f64::NAN.to_le_bytes());
        let geometry = parse_wkb(&empty).unwrap();
        assert_eq!(geometry.to_wkt(), "POINT EMPTY");
    }

    #[test]
    fn decodes_mysql_srid_prefix_and_bare_wkb() {
        // SRID 3857 + POINT(1 2)
        let mut bytes = 3857u32.to_le_bytes().to_vec();
        bytes.push(1);
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&1.0f64.to_le_bytes());
        bytes.extend_from_slice(&2.0f64.to_le_bytes());
        let geometry = decode_mysql_geometry(&bytes).unwrap();
        assert_eq!(geometry.srid, Some(3857));
        assert_eq!(geometry.to_wkt(), "POINT(1 2)");

        // SRID 0 is reported as unknown.
        let mut zero = 0u32.to_le_bytes().to_vec();
        zero.extend_from_slice(&bytes[4..]);
        let geometry = decode_mysql_geometry(&zero).unwrap();
        assert_eq!(geometry.srid, None);

        // Bare WKB (no prefix).
        let geometry = decode_mysql_geometry(&bytes[4..]).unwrap();
        assert_eq!(geometry.srid, None);
        assert_eq!(geometry.to_wkt(), "POINT(1 2)");
    }

    #[test]
    fn decodes_postgres_hex_and_ewkt() {
        let geometry =
            decode_geometry_text("0x0101000020E6100000C520B07268195D404E62105839F44340").unwrap();
        assert_eq!(geometry.srid, Some(4326));
        assert_eq!(geometry.to_wkt(), "POINT(116.397 39.908)");

        let geometry = decode_geometry_text("SRID=4326;POINT(116.397 39.908)").unwrap();
        assert_eq!(geometry.srid, Some(4326));
        assert_eq!(geometry.to_wkt(), "POINT(116.397 39.908)");

        let geometry =
            decode_geometry_text("\\x0101000000000000000000F03F0000000000000040").unwrap();
        assert_eq!(geometry.srid, None);
        assert_eq!(geometry.to_wkt(), "POINT(1 2)");

        assert!(decode_geometry_text("0x0101-not-hex").is_none());
        assert!(decode_geometry_text("SRID=abc;POINT(1 2)").is_none());
    }

    #[test]
    fn parses_all_wkt_types_and_forms() {
        assert_eq!(
            parse_wkt("POINT (116.397 39.908)").unwrap().to_wkt(),
            "POINT(116.397 39.908)"
        );
        assert_eq!(
            parse_wkt("POINT Z (1 2 3)").unwrap().to_wkt(),
            "POINT Z (1 2 3)"
        );
        assert_eq!(
            parse_wkt("LINESTRING(0 0, 1 1, 2 0)").unwrap().to_wkt(),
            "LINESTRING(0 0,1 1,2 0)"
        );
        assert_eq!(
            parse_wkt("POLYGON((0 0,10 0,10 10,0 10,0 0),(2 2,4 2,4 4,2 4,2 2))")
                .unwrap()
                .to_wkt(),
            "POLYGON((0 0,10 0,10 10,0 10,0 0),(2 2,4 2,4 4,2 4,2 2))"
        );
        assert_eq!(
            parse_wkt("MULTIPOINT((1 2),(3 4))").unwrap().to_wkt(),
            "MULTIPOINT((1 2),(3 4))"
        );
        assert_eq!(
            parse_wkt("MULTIPOINT(1 2, 3 4)").unwrap().to_wkt(),
            "MULTIPOINT((1 2),(3 4))"
        );
        assert_eq!(
            parse_wkt("MULTILINESTRING((0 0,1 1),(2 2,3 3))")
                .unwrap()
                .to_wkt(),
            "MULTILINESTRING((0 0,1 1),(2 2,3 3))"
        );
        assert_eq!(
            parse_wkt("MULTIPOLYGON(((0 0,1 0,1 1,0 0)),((2 2,3 2,3 3,2 2)))")
                .unwrap()
                .to_wkt(),
            "MULTIPOLYGON(((0 0,1 0,1 1,0 0)),((2 2,3 2,3 3,2 2)))"
        );
        assert_eq!(
            parse_wkt("GEOMETRYCOLLECTION(POINT(1 2),LINESTRING(0 0,1 1))")
                .unwrap()
                .to_wkt(),
            "GEOMETRYCOLLECTION(POINT(1 2),LINESTRING(0 0,1 1))"
        );
        assert_eq!(
            parse_wkt("GEOMETRYCOLLECTION EMPTY").unwrap().to_wkt(),
            "GEOMETRYCOLLECTION EMPTY"
        );
        assert_eq!(
            parse_wkt("SRID=4326;POINT(39.9 116.4)").unwrap().to_ewkt(),
            "SRID=4326;POINT(39.9 116.4)"
        );
        assert_eq!(
            parse_wkt("POINTZM(1 2 3 4)").unwrap().to_wkt(),
            "POINT ZM (1 2 3 4)"
        );
        assert!(parse_wkt("POINT(1)").is_none());
        assert!(parse_wkt("NOT A GEOMETRY").is_none());
        assert!(parse_wkt("POINT(1 2) trailing").is_none());
    }

    #[test]
    fn sqlserver_geometry_single_point_round_trip() {
        // geometry::STGeomFromText('POINT(116.3974 39.9087)', 4326) encoding:
        // SRID, version 1, P|V flags, X, Y.
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&4326i32.to_le_bytes());
        bytes.push(1);
        bytes.push(0x08 | 0x04);
        bytes.extend_from_slice(&116.3974f64.to_le_bytes());
        bytes.extend_from_slice(&39.9087f64.to_le_bytes());
        let geometry = decode_sqlserver_spatial(&bytes, false).unwrap();
        assert_eq!(geometry.srid, Some(4326));
        assert_eq!(geometry.to_wkt(), "POINT(116.3974 39.9087)");
    }

    #[test]
    fn sqlserver_geography_swaps_lat_lon_to_wkt_order() {
        // geography stores latitude first; WKT uses longitude latitude.
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&4326i32.to_le_bytes());
        bytes.push(1);
        bytes.push(0x08 | 0x04);
        bytes.extend_from_slice(&39.9087f64.to_le_bytes());
        bytes.extend_from_slice(&116.3974f64.to_le_bytes());
        let geometry = decode_sqlserver_spatial(&bytes, true).unwrap();
        assert_eq!(geometry.to_wkt(), "POINT(116.3974 39.9087)");
    }

    #[test]
    fn sqlserver_geometry_linestring_and_polygon() {
        // LineString(0 0, 1 1): version 1, no P/L optimization.
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&0i32.to_le_bytes());
        bytes.push(1);
        bytes.push(0x04); // valid, not single
        bytes.extend_from_slice(&2u32.to_le_bytes()); // points
        for (x, y) in [(0.0f64, 0.0f64), (1.0, 1.0)] {
            bytes.extend_from_slice(&x.to_le_bytes());
            bytes.extend_from_slice(&y.to_le_bytes());
        }
        bytes.extend_from_slice(&1u32.to_le_bytes()); // figures
        bytes.push(1); // stroke
        bytes.extend_from_slice(&0i32.to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes()); // shapes
        bytes.extend_from_slice(&(-1i32).to_le_bytes());
        bytes.extend_from_slice(&0i32.to_le_bytes());
        bytes.push(2); // LineString
        let geometry = decode_sqlserver_spatial(&bytes, false).unwrap();
        assert_eq!(geometry.srid, None);
        assert_eq!(geometry.to_wkt(), "LINESTRING(0 0,1 1)");
    }

    #[test]
    fn spatial_type_names() {
        for name in [
            "geometry",
            "geography",
            "geometry(Point,4326)",
            "public.geometry",
            "POINT",
            "sdo_geometry",
            "Point",
        ] {
            assert!(is_spatial_type(name), "{name} should be spatial");
        }
        for name in ["int", "varchar(20)", "pointless", "geographyx"] {
            assert!(!is_spatial_type(name), "{name} should not be spatial");
        }
    }
}

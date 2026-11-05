//! The fastener catalogue: which screw families exist, which drives each family really comes
//! with, the sizes of each and the dimensions they are built to.
//!
//! Every standards-based row is a value from the named standard's dimension table (maximum
//! values where the table gives a range, the theoretical sharp-edge head diameter for countersunk
//! heads, as the standards use for gauging). The wood screw is a generic, configurable model:
//! no standard is claimed for it and the library says so (`basis: "generic"`).
//!
//! Part frame (as in `parts`): z = 0 is the seating plane. For a head that bears on its flat
//! underside (cap, button, pan, hex) that is the underside and the head is above it; for a
//! countersunk head it is the top of the head, which ends flush with the surface in a matching
//! countersink, and the cone goes below it; a set screw's top. The shank runs down −z, and the
//! nominal length is measured the way each standard measures it: from the underside of a flat
//! bearing head, over the whole screw for countersunk heads and set screws.

/// How a screw is turned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Drive {
    /// Hexagon socket (Allen).
    Hex,
    /// Cross recess type H.
    Phillips,
    Slotted,
    /// Hexalobular socket.
    Torx,
    /// Turned by its own hex head: no recess.
    External,
}

impl Drive {
    pub(super) fn id(self) -> &'static str {
        match self {
            Drive::Hex => "hex_socket",
            Drive::Phillips => "phillips",
            Drive::Slotted => "slotted",
            Drive::Torx => "torx",
            Drive::External => "external_hex",
        }
    }

    pub(super) fn parse(s: &str) -> Option<Drive> {
        [Drive::Hex, Drive::Phillips, Drive::Slotted, Drive::Torx, Drive::External].into_iter().find(|d| d.id() == s)
    }
}

/// How much of the part is modelled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) enum Detail {
    /// Envelope only: head and shank, no recess, chamfers or thread. For large assemblies.
    Simple,
    /// Drive recess, chamfers, under-head transition and a cosmetic thread (the default).
    #[default]
    Standard,
    /// As Standard, with the thread cut into the shank where the thread form allows it.
    Modeled,
}

impl Detail {
    pub(super) fn id(self) -> &'static str {
        match self {
            Detail::Simple => "simple",
            Detail::Standard => "standard",
            Detail::Modeled => "modeled",
        }
    }

    pub(super) fn parse(s: &str) -> Option<Detail> {
        [Detail::Simple, Detail::Standard, Detail::Modeled].into_iter().find(|d| d.id() == s)
    }
}

/// A screw head.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Head {
    /// Cylindrical (cap screw): diameter, height.
    Cap { dk: f64, k: f64 },
    /// Domed button head.
    Button { dk: f64, k: f64 },
    /// Pan head: straight side, rounded edge, flat top.
    Pan { dk: f64, k: f64 },
    /// Countersunk: theoretical head diameter at the top, head height, included angle (deg).
    Countersunk { dk: f64, k: f64, angle: f64 },
    /// Hexagon head: across flats, height.
    Hex { s: f64, k: f64 },
}

impl Head {
    /// Whether the head bears on a cone (a countersink) rather than a flat underside.
    pub(super) fn conical(self) -> bool {
        matches!(self, Head::Countersunk { .. })
    }

    /// The largest diameter of the head (across corners for a hex).
    pub(super) fn diameter(self) -> f64 {
        match self {
            Head::Cap { dk, .. } | Head::Button { dk, .. } | Head::Pan { dk, .. } | Head::Countersunk { dk, .. } => dk,
            Head::Hex { s, .. } => s / (std::f64::consts::PI / 6.0).cos(),
        }
    }

    pub(super) fn height(self) -> f64 {
        match self {
            Head::Cap { k, .. } | Head::Button { k, .. } | Head::Pan { k, .. } | Head::Countersunk { k, .. } | Head::Hex { k, .. } => k,
        }
    }
}

/// A drive recess with its size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Recess {
    /// Hex socket: across flats, depth.
    Hex { s: f64, t: f64 },
    /// Slot: width, depth.
    Slot { n: f64, t: f64 },
    /// Cross recess: Phillips size (0-4), its diameter at the head top, depth.
    Phillips { ph: u8, m: f64, t: f64 },
    /// Hexalobular socket: Torx size (T number), point-to-point diameter A, depth.
    Torx { size: u8, a: f64, t: f64 },
}

/// The point of a screw.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Tip {
    /// A chamfered end (machine screws), the chamfer about one thread deep.
    Chamfer,
    /// A cone point of this length (wood and tapping screws).
    Point { length: f64 },
    /// A set screw's cup point: its rim diameter.
    Cup { dz: f64 },
}

/// The thread a screw is cut with.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Thread {
    /// ISO metric coarse or a Unified designation (as `solid.thread` reads it).
    Designation(String),
    /// A tapping or wood thread: major diameter, pitch. Not an ISO metric thread.
    Form { major: f64, pitch: f64 },
}

/// A screw, fully described in its own frame.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Screw {
    pub d: f64,
    pub len: f64,
    pub head: Head,
    pub recess: Option<Recess>,
    pub tip: Tip,
    pub thread: Thread,
    /// Thread length from the tip (`None`: the whole shank).
    pub thread_len: Option<f64>,
    /// Diameter of the unthreaded shank (a wood screw's is thinner than its thread).
    pub shank: f64,
    /// Under-head fillet radius (flat bearing heads).
    pub fillet: f64,
    pub detail: Detail,
}

/// What a family is built from and how it is offered.
pub(super) struct Family {
    pub id: &'static str,
    pub name: &'static str,
    /// The standard(s) the dimensions come from, or what the generic model is.
    pub standard: &'static str,
    /// `standard`: the dimensions come from the named standard; `generic`: proportions only.
    pub basis: &'static str,
    /// The drives this family is made with, the first the default.
    pub drives: &'static [Drive],
    /// The sizes the tables cover, smallest first.
    pub range: &'static str,
}

pub(super) const SCREW_FAMILIES: &[Family] = &[
    Family {
        id: "socket_head_cap_screw",
        name: "Socket head cap screw",
        standard: "ISO 4762",
        basis: "standard",
        drives: &[Drive::Hex],
        range: "M2 to M30",
    },
    Family {
        id: "socket_head_cap_screw_inch",
        name: "Socket head cap screw (inch)",
        standard: "ASME B18.3",
        basis: "standard",
        drives: &[Drive::Hex],
        range: "#4-40 to 1/2-13",
    },
    Family {
        id: "button_head_screw",
        name: "Button head screw",
        standard: "ISO 7380-1",
        basis: "standard",
        drives: &[Drive::Hex],
        range: "M3 to M16",
    },
    Family {
        id: "countersunk_socket_screw",
        name: "Countersunk socket screw",
        standard: "ISO 10642",
        basis: "standard",
        drives: &[Drive::Hex],
        range: "M3 to M20",
    },
    Family {
        id: "countersunk_screw",
        name: "Countersunk (flat head) screw",
        standard: "ISO 2009 / ISO 7046-1 / ISO 14581 (head ISO 7721)",
        basis: "standard",
        drives: &[Drive::Phillips, Drive::Slotted, Drive::Torx],
        range: "M2 to M10",
    },
    Family {
        id: "pan_head_screw",
        name: "Pan head screw",
        standard: "ISO 7045 / ISO 1580 / ISO 14583",
        basis: "standard",
        drives: &[Drive::Phillips, Drive::Slotted, Drive::Torx],
        range: "M2 to M10",
    },
    Family {
        id: "hex_bolt",
        name: "Hex head bolt / screw",
        standard: "ISO 4014 / ISO 4017",
        basis: "standard",
        drives: &[Drive::External],
        range: "M2 to M30",
    },
    Family {
        id: "set_screw",
        name: "Hex socket set screw, flat point",
        standard: "ISO 4026",
        basis: "standard",
        drives: &[Drive::Hex],
        range: "M3 to M12",
    },
    Family {
        id: "set_screw_cup",
        name: "Hex socket set screw, cup point",
        standard: "ISO 4029",
        basis: "standard",
        drives: &[Drive::Hex],
        range: "M3 to M12",
    },
    Family {
        id: "sheet_metal_screw",
        name: "Tapping screw for sheet metal, pan head",
        standard: "ISO 7049 (thread ISO 1478, point type C)",
        basis: "standard",
        drives: &[Drive::Phillips],
        range: "ST2.2 to ST6.3",
    },
    Family {
        id: "wood_screw",
        name: "Wood screw, countersunk (generic)",
        standard: "Generic proportions, no standard",
        basis: "generic",
        drives: &[Drive::Phillips, Drive::Torx],
        range: "3 to 6 mm",
    },
];

pub(super) fn screw_family(id: &str) -> Option<&'static Family> {
    SCREW_FAMILIES.iter().find(|f| f.id == id)
}

/// ISO metric coarse: (size, d, pitch).
pub(super) const METRIC: [(&str, f64, f64); 14] = [
    ("M2", 2.0, 0.4),
    ("M2.5", 2.5, 0.45),
    ("M3", 3.0, 0.5),
    ("M4", 4.0, 0.7),
    ("M5", 5.0, 0.8),
    ("M6", 6.0, 1.0),
    ("M8", 8.0, 1.25),
    ("M10", 10.0, 1.5),
    ("M12", 12.0, 1.75),
    ("M14", 14.0, 2.0),
    ("M16", 16.0, 2.0),
    ("M20", 20.0, 2.5),
    ("M24", 24.0, 3.0),
    ("M30", 30.0, 3.5),
];

pub(super) fn metric(size: &str) -> Option<(f64, f64)> {
    METRIC.iter().find(|(s, _, _)| s.eq_ignore_ascii_case(size)).map(|(_, d, p)| (*d, *p))
}

/// ISO 4762: (size, head diameter dk, head height k, socket s, socket depth t).
pub(super) const SHCS: [(&str, f64, f64, f64, f64); 14] = [
    ("M2", 3.8, 2.0, 1.5, 1.0),
    ("M2.5", 4.5, 2.5, 2.0, 1.1),
    ("M3", 5.5, 3.0, 2.5, 1.3),
    ("M4", 7.0, 4.0, 3.0, 2.0),
    ("M5", 8.5, 5.0, 4.0, 2.5),
    ("M6", 10.0, 6.0, 5.0, 3.0),
    ("M8", 13.0, 8.0, 6.0, 4.0),
    ("M10", 16.0, 10.0, 8.0, 5.0),
    ("M12", 18.0, 12.0, 10.0, 6.0),
    ("M14", 21.0, 14.0, 12.0, 7.0),
    ("M16", 24.0, 16.0, 14.0, 8.0),
    ("M20", 30.0, 20.0, 17.0, 10.0),
    ("M24", 36.0, 24.0, 19.0, 12.0),
    ("M30", 45.0, 30.0, 22.0, 15.5),
];

/// ASME B18.3 socket head cap screws (inch, converted to mm): (size, Unified designation, d,
/// head diameter, head height, socket across flats, socket depth).
pub(super) const SHCS_INCH: [(&str, &str, f64, f64, f64, f64, f64); 9] = [
    ("#4-40", "#4-40 UNC", 2.845, 4.648, 2.845, 2.381, 1.270),
    ("#6-32", "#6-32 UNC", 3.505, 5.740, 3.505, 2.778, 1.524),
    ("#8-32", "#8-32 UNC", 4.166, 6.858, 4.166, 3.572, 1.829),
    ("#10-24", "#10-24 UNC", 4.826, 7.925, 4.826, 3.969, 2.134),
    ("#10-32", "#10-32 UNF", 4.826, 7.925, 4.826, 3.969, 2.134),
    ("1/4-20", "1/4-20 UNC", 6.350, 9.525, 6.350, 4.763, 2.540),
    ("5/16-18", "5/16-18 UNC", 7.938, 11.913, 7.938, 6.350, 3.175),
    ("3/8-16", "3/8-16 UNC", 9.525, 14.288, 9.525, 7.938, 3.810),
    ("1/2-13", "1/2-13 UNC", 12.700, 19.050, 12.700, 9.525, 5.080),
];

/// ISO 7380-1 button head: (size, dk, k, socket s, socket depth t).
pub(super) const BUTTON: [(&str, f64, f64, f64, f64); 8] = [
    ("M3", 5.7, 1.65, 2.0, 1.04),
    ("M4", 7.6, 2.2, 2.5, 1.3),
    ("M5", 9.5, 2.75, 3.0, 1.56),
    ("M6", 10.5, 3.3, 4.0, 2.08),
    ("M8", 14.0, 4.4, 5.0, 2.6),
    ("M10", 17.5, 5.5, 6.0, 3.12),
    ("M12", 21.0, 6.6, 8.0, 4.16),
    ("M16", 28.0, 8.8, 10.0, 5.2),
];

/// ISO 10642 countersunk hex socket: (size, theoretical dk, k, socket s, socket depth t). 90°.
pub(super) const CSK_SOCKET: [(&str, f64, f64, f64, f64); 9] = [
    ("M3", 6.72, 1.86, 2.0, 1.1),
    ("M4", 8.96, 2.48, 2.5, 1.5),
    ("M5", 11.2, 3.1, 3.0, 1.9),
    ("M6", 13.44, 3.72, 4.0, 2.2),
    ("M8", 17.92, 4.96, 5.0, 3.0),
    ("M10", 22.4, 6.2, 6.0, 3.6),
    ("M12", 26.88, 7.44, 8.0, 4.3),
    ("M16", 33.6, 8.8, 10.0, 4.8),
    ("M20", 40.32, 10.16, 12.0, 5.6),
];

/// ISO 7721 countersunk head of ISO 2009 / 7046-1 / 14581: (size, theoretical dk, k, slot width
/// n, Phillips size, Torx size). 90°.
pub(super) const CSK: [(&str, f64, f64, f64, u8, u8); 8] = [
    ("M2", 4.4, 1.2, 0.5, 0, 6),
    ("M2.5", 5.5, 1.5, 0.6, 1, 8),
    ("M3", 6.3, 1.65, 0.8, 1, 10),
    ("M4", 9.4, 2.7, 1.2, 2, 20),
    ("M5", 10.4, 2.7, 1.2, 2, 25),
    ("M6", 12.6, 3.3, 1.6, 3, 30),
    ("M8", 17.3, 4.65, 2.0, 4, 40),
    ("M10", 20.0, 5.0, 2.5, 4, 50),
];

/// ISO 1580 slotted pan head: (size, dk, k, slot width n, slot depth t).
pub(super) const PAN_SLOTTED: [(&str, f64, f64, f64, f64); 8] = [
    ("M2", 4.0, 1.3, 0.5, 0.5),
    ("M2.5", 5.0, 1.5, 0.6, 0.6),
    ("M3", 5.6, 1.8, 0.8, 0.7),
    ("M4", 8.0, 2.4, 1.2, 1.0),
    ("M5", 9.5, 3.0, 1.2, 1.2),
    ("M6", 12.0, 3.6, 1.6, 1.4),
    ("M8", 16.0, 4.8, 2.0, 1.9),
    ("M10", 20.0, 6.0, 2.5, 2.4),
];

/// ISO 7045 (Phillips) and ISO 14583 (hexalobular) pan head: (size, dk, k, Phillips size, Torx
/// size).
pub(super) const PAN_CROSS: [(&str, f64, f64, u8, u8); 8] = [
    ("M2", 4.0, 1.6, 0, 6),
    ("M2.5", 5.0, 2.1, 1, 8),
    ("M3", 5.6, 2.4, 1, 10),
    ("M4", 8.0, 3.1, 2, 20),
    ("M5", 9.5, 3.7, 2, 25),
    ("M6", 12.0, 4.6, 3, 30),
    ("M8", 16.0, 6.0, 4, 40),
    ("M10", 20.0, 7.5, 4, 50),
];

/// ISO 4014/4017 hex head: (size, across flats s, head height k).
pub(super) const HEX_BOLT: [(&str, f64, f64); 14] = [
    ("M2", 4.0, 1.4),
    ("M2.5", 5.0, 1.7),
    ("M3", 5.5, 2.0),
    ("M4", 7.0, 2.8),
    ("M5", 8.0, 3.5),
    ("M6", 10.0, 4.0),
    ("M8", 13.0, 5.3),
    ("M10", 16.0, 6.4),
    ("M12", 18.0, 7.5),
    ("M14", 21.0, 8.8),
    ("M16", 24.0, 10.0),
    ("M20", 30.0, 12.5),
    ("M24", 36.0, 15.0),
    ("M30", 46.0, 18.7),
];

/// ISO 4026 / 4029 set screws: (size, socket s, socket depth t, cup point diameter dz).
pub(super) const SET_SCREW: [(&str, f64, f64, f64); 7] = [
    ("M3", 1.5, 1.2, 1.4),
    ("M4", 2.0, 1.5, 2.0),
    ("M5", 2.5, 2.0, 2.5),
    ("M6", 3.0, 2.0, 3.0),
    ("M8", 4.0, 3.0, 5.0),
    ("M10", 5.0, 4.0, 6.0),
    ("M12", 6.0, 4.8, 8.0),
];

/// ISO 7049 pan head tapping screws, ISO 1478 thread: (size, thread d, pitch, dk, k, Phillips
/// size, point length).
pub(super) const SHEET_METAL: [(&str, f64, f64, f64, f64, u8, f64); 7] = [
    ("ST2.2", 2.24, 0.8, 4.0, 1.6, 0, 2.0),
    ("ST2.9", 2.9, 1.1, 5.6, 2.4, 1, 2.6),
    ("ST3.5", 3.53, 1.3, 7.0, 2.6, 2, 3.2),
    ("ST4.2", 4.22, 1.4, 8.0, 3.1, 2, 3.7),
    ("ST4.8", 4.8, 1.6, 9.5, 3.7, 2, 4.3),
    ("ST5.5", 5.46, 1.8, 11.0, 4.0, 3, 5.0),
    ("ST6.3", 6.25, 1.8, 12.0, 4.6, 3, 6.0),
];

/// Generic wood screws by nominal diameter (mm): head 2 d at 90°, coarse pitch 0.45 d, shank
/// 0.7 d, a cone point 1.5 d long, Phillips or Torx size by diameter.
pub(super) const WOOD: [(&str, f64, u8, u8); 6] =
    [("3", 3.0, 1, 10), ("3.5", 3.5, 2, 15), ("4", 4.0, 2, 20), ("4.5", 4.5, 2, 20), ("5", 5.0, 2, 25), ("6", 6.0, 3, 30)];

/// Standard metric lengths for screws, bolts and pins (mm).
pub(super) const LENGTHS: [f64; 22] =
    [4.0, 5.0, 6.0, 8.0, 10.0, 12.0, 16.0, 20.0, 25.0, 30.0, 35.0, 40.0, 45.0, 50.0, 55.0, 60.0, 65.0, 70.0, 80.0, 90.0, 100.0, 120.0];

/// Inch lengths (1/4" … 2"), in mm.
pub(super) const INCH_LENGTHS: [f64; 10] = [6.35, 9.525, 12.7, 15.875, 19.05, 25.4, 31.75, 38.1, 44.45, 50.8];

/// Wood screw lengths (mm).
pub(super) const WOOD_LENGTHS: [f64; 12] = [12.0, 16.0, 20.0, 25.0, 30.0, 35.0, 40.0, 45.0, 50.0, 60.0, 70.0, 80.0];

/// Sheet metal screw lengths (mm), ISO 7049.
pub(super) const SHEET_LENGTHS: [f64; 10] = [4.5, 6.5, 9.5, 13.0, 16.0, 19.0, 22.0, 25.0, 32.0, 38.0];

/// The lengths a family is offered in.
pub(super) fn lengths(family: &str) -> &'static [f64] {
    match family {
        "socket_head_cap_screw_inch" => &INCH_LENGTHS,
        "wood_screw" => &WOOD_LENGTHS,
        "sheet_metal_screw" => &SHEET_LENGTHS,
        _ => &LENGTHS,
    }
}

/// Torx point-to-point diameter A (mm) for a T size.
pub(super) fn torx_a(size: u8) -> f64 {
    match size {
        6 => 1.75,
        8 => 2.4,
        10 => 2.8,
        15 => 3.35,
        20 => 3.95,
        25 => 4.5,
        27 => 5.1,
        30 => 5.6,
        40 => 6.75,
        45 => 7.93,
        _ => 8.95,
    }
}

/// A Phillips recess's diameter at the head top, for a PH size (the ISO 4757 gauge sizes).
pub(super) fn phillips_m(ph: u8) -> f64 {
    match ph {
        0 => 1.9,
        1 => 3.0,
        2 => 4.4,
        3 => 6.9,
        _ => 9.0,
    }
}

/// The sizes a screw family has, for its drive.
pub(super) fn screw_sizes(family: &str) -> Vec<&'static str> {
    match family {
        "socket_head_cap_screw" => SHCS.iter().map(|r| r.0).collect(),
        "socket_head_cap_screw_inch" => SHCS_INCH.iter().map(|r| r.0).collect(),
        "button_head_screw" => BUTTON.iter().map(|r| r.0).collect(),
        "countersunk_socket_screw" => CSK_SOCKET.iter().map(|r| r.0).collect(),
        "countersunk_screw" => CSK.iter().map(|r| r.0).collect(),
        "pan_head_screw" => PAN_CROSS.iter().map(|r| r.0).collect(),
        "hex_bolt" => HEX_BOLT.iter().map(|r| r.0).collect(),
        "set_screw" | "set_screw_cup" => SET_SCREW.iter().map(|r| r.0).collect(),
        "sheet_metal_screw" => SHEET_METAL.iter().map(|r| r.0).collect(),
        "wood_screw" => WOOD.iter().map(|r| r.0).collect(),
        _ => Vec::new(),
    }
}

fn find<T: Copy>(rows: &[T], size: &str, name: impl Fn(&T) -> &str) -> Option<T> {
    rows.iter().find(|r| name(r).eq_ignore_ascii_case(size.trim())).copied()
}

/// The default length of a screw of diameter `d` from a family's list: near 2.5 d (1 d for set
/// screws, which are short).
pub(super) fn default_length(family: &str, d: f64) -> f64 {
    let ls = lengths(family);
    let want = if family.starts_with("set_screw") { d } else { 2.5 * d };
    ls.iter().copied().find(|l| *l >= want).or_else(|| ls.last().copied()).unwrap_or(20.0)
}

/// A screw of `family`, `size`, `length` (default: the family's), `drive` (default: the family's
/// first) and `detail`. Refuses a drive the family is not made with.
pub(super) fn screw(family: &str, size: &str, length: Option<f64>, drive: Option<Drive>, detail: Detail) -> Result<Screw, String> {
    let fam = screw_family(family).ok_or_else(|| format!("unknown screw family `{family}`"))?;
    let drive = drive.unwrap_or(fam.drives[0]);
    if !fam.drives.contains(&drive) {
        let offered: Vec<_> = fam.drives.iter().map(|d| d.id()).collect();
        return Err(format!("a {} is not made with a {} drive (it has: {})", fam.name, drive.id(), offered.join(", ")));
    }
    let need = |what: &str| format!("no {what} size `{size}` (parts.library lists them)");
    let len = |d: f64| length.unwrap_or_else(|| default_length(family, d));
    let metric_of = |size: &str| metric(size).ok_or_else(|| need("metric"));
    let designation = |size: &str| Thread::Designation(size.to_string());
    let cross = |ph: u8| Recess::Phillips { ph, m: phillips_m(ph), t: phillips_m(ph) * 0.5 };
    let torx = |size: u8, k: f64| Recess::Torx { size, a: torx_a(size), t: (torx_a(size) * 0.45).min(k * 0.75) };
    let fillet = |d: f64| (0.04 * d).max(0.1);
    let machine = |d: f64, head: Head, recess: Option<Recess>, thread: Thread| Screw {
        d,
        len: len(d),
        head,
        recess,
        tip: Tip::Chamfer,
        thread,
        thread_len: None,
        shank: d,
        fillet: if head.conical() { 0.0 } else { fillet(d) },
        detail,
    };
    let s = match family {
        "socket_head_cap_screw" => {
            let (d, _) = metric_of(size)?;
            let (_, dk, k, s, t) = find(&SHCS, size, |r| r.0).ok_or_else(|| need("ISO 4762"))?;
            machine(d, Head::Cap { dk, k }, Some(Recess::Hex { s, t }), designation(size))
        }
        "socket_head_cap_screw_inch" => {
            let (_, unified, d, dk, k, s, t) = find(&SHCS_INCH, size, |r| r.0).ok_or_else(|| need("ASME B18.3"))?;
            machine(d, Head::Cap { dk, k }, Some(Recess::Hex { s, t }), Thread::Designation(unified.to_string()))
        }
        "button_head_screw" => {
            let (d, _) = metric_of(size)?;
            let (_, dk, k, s, t) = find(&BUTTON, size, |r| r.0).ok_or_else(|| need("ISO 7380-1"))?;
            machine(d, Head::Button { dk, k }, Some(Recess::Hex { s, t }), designation(size))
        }
        "countersunk_socket_screw" => {
            let (d, _) = metric_of(size)?;
            let (_, dk, k, s, t) = find(&CSK_SOCKET, size, |r| r.0).ok_or_else(|| need("ISO 10642"))?;
            machine(d, Head::Countersunk { dk, k, angle: 90.0 }, Some(Recess::Hex { s, t }), designation(size))
        }
        "countersunk_screw" => {
            let (d, _) = metric_of(size)?;
            let (_, dk, k, n, ph, tx) = find(&CSK, size, |r| r.0).ok_or_else(|| need("ISO 7721"))?;
            let recess = match drive {
                Drive::Slotted => Recess::Slot { n, t: 0.5 * k },
                Drive::Torx => torx(tx, k),
                _ => cross(ph),
            };
            machine(d, Head::Countersunk { dk, k, angle: 90.0 }, Some(recess), designation(size))
        }
        "pan_head_screw" => {
            let (d, _) = metric_of(size)?;
            match drive {
                Drive::Slotted => {
                    let (_, dk, k, n, t) = find(&PAN_SLOTTED, size, |r| r.0).ok_or_else(|| need("ISO 1580"))?;
                    machine(d, Head::Pan { dk, k }, Some(Recess::Slot { n, t }), designation(size))
                }
                _ => {
                    let (_, dk, k, ph, tx) = find(&PAN_CROSS, size, |r| r.0).ok_or_else(|| need("ISO 7045"))?;
                    let recess = if drive == Drive::Torx { torx(tx, k) } else { cross(ph) };
                    machine(d, Head::Pan { dk, k }, Some(recess), designation(size))
                }
            }
        }
        "hex_bolt" => {
            let (d, _) = metric_of(size)?;
            let (_, s, k) = find(&HEX_BOLT, size, |r| r.0).ok_or_else(|| need("ISO 4014"))?;
            machine(d, Head::Hex { s, k }, None, designation(size))
        }
        "sheet_metal_screw" => {
            let (_, d, pitch, dk, k, ph, point) = find(&SHEET_METAL, size, |r| r.0).ok_or_else(|| need("ISO 7049"))?;
            Screw {
                d,
                len: len(d),
                head: Head::Pan { dk, k },
                recess: Some(cross(ph)),
                tip: Tip::Point { length: point },
                thread: Thread::Form { major: d, pitch },
                thread_len: None,
                shank: d,
                fillet: fillet(d),
                detail,
            }
        }
        "wood_screw" => {
            let (_, d, ph, tx) = find(&WOOD, size, |r| r.0).ok_or_else(|| need("wood screw"))?;
            let l = len(d);
            let k = d;
            let recess = if drive == Drive::Torx { torx(tx, k) } else { cross(ph) };
            // Partly threaded from 6 d on: the thread runs 60 % of the length from the point.
            let thread_len = (l > 6.0 * d).then_some(0.6 * l);
            Screw {
                d,
                len: l,
                head: Head::Countersunk { dk: 2.0 * d, k, angle: 90.0 },
                recess: Some(recess),
                tip: Tip::Point { length: 1.5 * d },
                thread: Thread::Form { major: d, pitch: 0.45 * d },
                thread_len,
                shank: if thread_len.is_some() { 0.7 * d } else { d },
                fillet: 0.0,
                detail,
            }
        }
        "set_screw" | "set_screw_cup" => {
            let (d, _) = metric_of(size)?;
            let (_, s, t, dz) = find(&SET_SCREW, size, |r| r.0).ok_or_else(|| need(fam.standard))?;
            Screw {
                d,
                len: length.unwrap_or_else(|| default_length(family, d)),
                // A set screw has no head: a zero-height cap stands in for its top.
                head: Head::Cap { dk: d, k: 0.0 },
                recess: Some(Recess::Hex { s, t }),
                tip: if family == "set_screw_cup" { Tip::Cup { dz } } else { Tip::Chamfer },
                thread: designation(size),
                thread_len: None,
                shank: d,
                fillet: 0.0,
                detail,
            }
        }
        o => return Err(format!("unknown screw family `{o}`")),
    };
    if s.len <= s.head.height() * if s.head.conical() { 1.05 } else { 0.0 } + 1e-9 {
        return Err(format!("a {} {size} must be longer than its head", fam.name));
    }
    Ok(s)
}

/// A screw's size row for `parts.library`: the dimensions it is built to (mm).
pub(super) fn size_row(family: &str, size: &str) -> serde_json::Value {
    use serde_json::json;
    let Ok(s) = screw(family, size, None, None, Detail::Standard) else { return json!({"size": size}) };
    let mut row = json!({"size": size, "d": s.d});
    if let Thread::Designation(_) = &s.thread {
        if let Some((_, p)) = metric(size) {
            row["pitch"] = json!(p);
        }
    } else if let Thread::Form { pitch, .. } = s.thread {
        row["pitch"] = json!(pitch);
    }
    match s.head {
        Head::Hex { s: af, k } => {
            row["across_flats"] = json!(af);
            row["head_height"] = json!(k);
        }
        Head::Countersunk { dk, k, angle } => {
            row["head_diameter"] = json!(dk);
            row["head_height"] = json!(k);
            row["countersink_angle"] = json!(angle);
        }
        h if family.starts_with("set_screw") => {
            let _ = h;
        }
        h => {
            row["head_diameter"] = json!(h.diameter());
            row["head_height"] = json!(h.height());
        }
    }
    match s.recess {
        Some(Recess::Hex { s: af, t }) => {
            row["socket"] = json!(af);
            row["socket_depth"] = json!(t);
        }
        Some(Recess::Slot { n, .. }) => row["slot_width"] = json!(n),
        Some(Recess::Phillips { ph, .. }) => row["phillips"] = json!(format!("PH{ph}")),
        Some(Recess::Torx { size, .. }) => row["torx"] = json!(format!("T{size}")),
        None => {}
    }
    if let Tip::Cup { dz } = s.tip {
        row["point_diameter"] = json!(dz);
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every family offers only the drives it is made with, and refuses the rest.
    #[test]
    fn drives_are_offered_only_where_the_family_has_them() {
        assert!(screw("hex_bolt", "M6", None, Some(Drive::Phillips), Detail::Standard).is_err());
        assert!(screw("socket_head_cap_screw", "M6", None, Some(Drive::Slotted), Detail::Standard).is_err());
        assert!(screw("countersunk_screw", "M4", None, Some(Drive::Hex), Detail::Standard).is_err());
        for d in [Drive::Phillips, Drive::Slotted, Drive::Torx] {
            assert!(screw("pan_head_screw", "M4", None, Some(d), Detail::Standard).is_ok(), "{d:?}");
        }
        // ISO 1580 (slotted) and ISO 7045 (Phillips) pan heads have different heights.
        let slotted = screw("pan_head_screw", "M4", None, Some(Drive::Slotted), Detail::Standard).unwrap_or_else(|e| panic!("{e}"));
        let cross = screw("pan_head_screw", "M4", None, Some(Drive::Phillips), Detail::Standard).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((slotted.head.height(), cross.head.height()), (2.4, 3.1));
    }

    /// Countersunk heads follow the theoretical 90° cone: its depth over the head height takes
    /// the head diameter down to the shank's.
    #[test]
    fn countersunk_heads_are_ninety_degree_cones() {
        for (family, rows) in [("countersunk_socket_screw", CSK_SOCKET.iter().map(|r| (r.0, r.1, r.2)).collect::<Vec<_>>())] {
            for (size, dk, k) in rows {
                let (d, _) = metric(size).unwrap_or((0.0, 0.0));
                assert!(((dk - d) / 2.0 - k).abs() < 0.02, "{family} {size}: {dk} {k}");
            }
        }
    }

    /// Wood and tapping screws are not machine screws with another name: pointed, with their own
    /// thread forms, and a wood screw's shank is thinner than its thread when partly threaded.
    #[test]
    fn wood_and_sheet_metal_screws_have_their_own_profiles() {
        let wood = screw("wood_screw", "4", Some(50.0), None, Detail::Standard).unwrap_or_else(|e| panic!("{e}"));
        assert!(matches!(wood.tip, Tip::Point { .. }) && matches!(wood.thread, Thread::Form { .. }));
        assert!(wood.thread_len.is_some() && wood.shank < wood.d);
        let st = screw("sheet_metal_screw", "ST4.2", None, None, Detail::Standard).unwrap_or_else(|e| panic!("{e}"));
        assert!(matches!(st.tip, Tip::Point { .. }) && matches!(st.thread, Thread::Form { pitch, .. } if (pitch - 1.4).abs() < 1e-9));
        assert_eq!(screw_family("wood_screw").map(|f| f.basis), Some("generic"));
    }
}

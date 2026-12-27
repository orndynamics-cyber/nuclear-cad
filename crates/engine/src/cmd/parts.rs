//! Standard parts: metric and inch screws in the common families, nuts, washers, set screws,
//! dowel pins and ball bearings, generated in code from the dimensions in the public standards
//! tables (no vendor geometry; `parts_catalog` names each table's standard). Each part is
//! inserted as its own component, built by ordinary features (so it stays parametric and
//! editable), at one of three detail levels: Simple (head and shank), Standard (drive recess,
//! chamfers, under-head transition, cosmetic thread) and Modeled (the thread cut where its form
//! allows). The frame and the outer size are the same at every level, so a part placed at one
//! level sits in the same place at another.
//!
//! At a hole the part seats on what is there (`parts_seat`): the face around the entrance, a
//! counterbore's shoulder or a countersink's cone, with a rigid joint at that seat. A planar face
//! without a hole takes the part at the picked point. `parts.fit` reports the seat and what the
//! dimensions say about the fit, without inserting anything. Inserting never makes or changes a
//! hole.
//!
//! Part frame: the seating plane is z = 0 (the underside of a flat bearing head, the top of a
//! countersunk head, the bottom of a nut or washer, the top of a set screw or pin); the shank
//! runs down −z.

use serde_json::{Value, json};
use solidcraft_geom::Vec3;

use super::CommandSpec;
use super::parts_catalog::{self as catalog, Detail, Drive, Head, Recess, Screw, Thread, Tip};
use super::parts_seat::{self as seat, Entrance};
use crate::params::{bad, bool_, num, str_, vec3};
use crate::{EngineError, Result, Session};

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("parts.library", "Standard Parts", library).icon("library")
        .noundo()
        .params("family? → families (name, standard, basis: standard|generic, range, drives, details, sizes, lengths) and, with family, each size's dimensions (mm)"),
    CommandSpec::new("parts.fastener", "Insert Fastener", insert).at("SOLID", "INSERT").icon("fastener").params(
        "the Insert Part dialog's command (same as parts.insert): family, size, length?, drive?, detail?, at?+circle?|point?+direction?, entrance?, flip?, offset?, washer?, name?",
    ),
    CommandSpec::new("parts.insert", "Insert Part", insert).icon("fastener").params(
        "family (parts.library lists them: socket_head_cap_screw, socket_head_cap_screw_inch, button_head_screw, countersunk_socket_screw, countersunk_screw, \
         pan_head_screw, hex_bolt, set_screw, set_screw_cup, sheet_metal_screw, wood_screw, hex_nut, washer, dowel_pin, bearing); size (\"M6\", \"1/4-20\", \"ST4.2\", or \"608\" for bearings); \
         length? (mm; default a standard length near 2.5 d); drive?: hex_socket|phillips|slotted|torx (only the family's own; default its first); \
         detail?: simple|standard|modeled (default standard: recess, chamfers, cosmetic thread; modeled cuts the thread); \
         at?: [x,y,z] on a hole's rim or wall (the part seats on what is at the hole's entrance: its face, a counterbore's shoulder or a countersink, with a rigid joint) or on a planar face (at that point); \
         circle?: {center, axis, radius} (the round edge picked: the part goes on its axis, also where the hole's wall is not a cylinder); \
         entrance?: auto|other|[x,y,z] (which open end of a through hole; default auto, the end nearest `at`); flip?: bool (turn the part over on its seat); \
         offset?: mm along the seat's normal (default 0; a set screw's depth below the entrance); washer?: bool (an ISO 7089 washer under a flat bearing head, in the seating stack); \
         | point?: [x,y,z] with direction?: [x,y,z] (no joint); name?. The reply's `fit` lists what the dimensions say; an aligned axis is not a checked fit",
    ),
    CommandSpec::new("parts.fit", "Check Fastener Fit", fit).icon("fastener").noundo().params(
        "the parameters of parts.insert with `at`: where the part would seat (seat kind, point, normal, hole diameter, countersink or counterbore size) and the fit notes, without inserting anything",
    ),
    CommandSpec::new("parts.resize", "Change Part Size", resize_atomic).icon("scale")
        .params("component: id|name of an inserted part; size?; length?; drive?; detail? — rebuilds it (joints keep it seated)"),
];

/// The other families: (id, name, standard).
const OTHER_FAMILIES: &[(&str, &str, &str)] = &[
    ("hex_nut", "Hex nut", "ISO 4032"),
    ("washer", "Plain washer", "ISO 7089"),
    ("dowel_pin", "Parallel pin (dowel)", "ISO 8734"),
    ("bearing", "Deep groove ball bearing (envelope)", "ISO 15 (6000/6200/600 series)"),
];

/// Every family id, in the library's order.
fn family_ids() -> Vec<&'static str> {
    catalog::SCREW_FAMILIES.iter().map(|f| f.id).chain(OTHER_FAMILIES.iter().map(|f| f.0)).collect()
}

fn family_name(id: &str) -> &'static str {
    catalog::screw_family(id).map(|f| f.name).or_else(|| OTHER_FAMILIES.iter().find(|f| f.0 == id).map(|f| f.1)).unwrap_or("Part")
}

/// ISO 4032: (size, across flats s, height m).
const HEX_NUT: [(&str, f64, f64); 14] = [
    ("M2", 4.0, 1.6),
    ("M2.5", 5.0, 2.0),
    ("M3", 5.5, 2.4),
    ("M4", 7.0, 3.2),
    ("M5", 8.0, 4.7),
    ("M6", 10.0, 5.2),
    ("M8", 13.0, 6.8),
    ("M10", 16.0, 8.4),
    ("M12", 18.0, 10.8),
    ("M14", 21.0, 12.8),
    ("M16", 24.0, 14.8),
    ("M20", 30.0, 18.0),
    ("M24", 36.0, 21.5),
    ("M30", 46.0, 25.6),
];

/// ISO 7089: (size, inner d1, outer d2, thickness h).
const WASHER: [(&str, f64, f64, f64); 14] = [
    ("M2", 2.2, 5.0, 0.3),
    ("M2.5", 2.7, 6.0, 0.5),
    ("M3", 3.2, 7.0, 0.5),
    ("M4", 4.3, 9.0, 0.8),
    ("M5", 5.3, 10.0, 1.0),
    ("M6", 6.4, 12.0, 1.6),
    ("M8", 8.4, 16.0, 1.6),
    ("M10", 10.5, 20.0, 2.0),
    ("M12", 13.0, 24.0, 2.5),
    ("M14", 15.0, 28.0, 2.5),
    ("M16", 17.0, 30.0, 3.0),
    ("M20", 21.0, 37.0, 3.0),
    ("M24", 25.0, 44.0, 4.0),
    ("M30", 31.0, 56.0, 4.0),
];

/// ISO 8734 diameters.
const DOWEL: [f64; 9] = [2.0, 3.0, 4.0, 5.0, 6.0, 8.0, 10.0, 12.0, 16.0];

/// Bearings: (designation, bore, outside diameter, width).
const BEARINGS: [(&str, f64, f64, f64); 13] = [
    ("625", 5.0, 16.0, 5.0),
    ("626", 6.0, 19.0, 6.0),
    ("608", 8.0, 22.0, 7.0),
    ("6000", 10.0, 26.0, 8.0),
    ("6001", 12.0, 28.0, 8.0),
    ("6002", 15.0, 32.0, 9.0),
    ("6003", 17.0, 35.0, 10.0),
    ("6004", 20.0, 42.0, 12.0),
    ("6200", 10.0, 30.0, 9.0),
    ("6201", 12.0, 32.0, 10.0),
    ("6202", 15.0, 35.0, 11.0),
    ("6203", 17.0, 40.0, 12.0),
    ("6204", 20.0, 47.0, 14.0),
];

/// One part's shape, in its own frame.
#[derive(Clone, Debug, PartialEq)]
enum Shape {
    Screw(Screw),
    /// A hex prism with a through hole (nut), z 0…m.
    Nut {
        d: f64,
        pitch: f64,
        s: f64,
        m: f64,
    },
    /// A ring (washer, bearing envelope), z 0…h.
    Ring {
        d_in: f64,
        d_out: f64,
        h: f64,
    },
    /// A plain pin down −z.
    Rod {
        d: f64,
        len: f64,
    },
}

/// The options that change how a part is built (not its size).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Build {
    drive: Option<Drive>,
    detail: Detail,
}

fn shape(family: &str, size: &str, length: Option<f64>, b: Build) -> std::result::Result<Shape, String> {
    if catalog::screw_family(family).is_some() {
        return catalog::screw(family, size, length, b.drive, b.detail).map(Shape::Screw);
    }
    let need = |what: &str| format!("no {what} size `{size}` (parts.library lists them)");
    Ok(match family {
        "hex_nut" => {
            let (d, pitch) = catalog::metric(size).ok_or_else(|| need("metric"))?;
            let (_, s, m) = HEX_NUT.iter().find(|r| r.0.eq_ignore_ascii_case(size)).copied().ok_or_else(|| need("ISO 4032"))?;
            Shape::Nut { d, pitch, s, m }
        }
        "washer" => {
            let (_, d1, d2, h) = WASHER.iter().find(|r| r.0.eq_ignore_ascii_case(size)).copied().ok_or_else(|| need("ISO 7089"))?;
            Shape::Ring { d_in: d1, d_out: d2, h }
        }
        "dowel_pin" => {
            let d: f64 = size.trim_start_matches(['d', 'D', 'Ø']).trim().parse().map_err(|_| need("dowel pin"))?;
            if !DOWEL.contains(&d) {
                return Err(need("ISO 8734"));
            }
            Shape::Rod { d, len: length.unwrap_or_else(|| catalog::default_length("dowel_pin", d * 1.6)) }
        }
        "bearing" => {
            let (_, bore, od, w) = BEARINGS.iter().find(|r| r.0 == size.trim()).copied().ok_or_else(|| need("bearing"))?;
            Shape::Ring { d_in: bore, d_out: od, h: w }
        }
        o => return Err(format!("unknown part family `{o}` (parts.library lists them)")),
    })
}

/// What a part whose modeled thread could not be cut says (it was built with a cosmetic one).
pub const MODELED_FALLBACK: &str = "the modeled thread could not be built on this part, so it has a cosmetic thread (Standard detail)";

fn run(s: &mut Session, id: &str, p: Value) -> Result<Value> {
    s.execute(id, &p)
}

/// A hex prism (across flats `af`) from z0 to z1, joined or cut.
fn hex(s: &mut Session, af: f64, z0: f64, z1: f64, op: &str) -> Result<()> {
    run(s, "sketch.create", json!({"plane": "XY", "offset": format!("{z0} mm")}))?;
    run(s, "sketch.polygon.circumscribed", json!({"center": [0, 0], "radius": af / 2.0, "sides": 6}))?;
    fix_all(s)?;
    run(s, "sketch.finish", json!({}))?;
    extrude_to(s, z0, z1, op)
}

fn extrude_to(s: &mut Session, z0: f64, z1: f64, op: &str) -> Result<()> {
    let (dist, dir) = if z1 >= z0 { (z1 - z0, "positive") } else { (z0 - z1, "negative") };
    run(s, "solid.extrude", json!({"distance": format!("{dist} mm"), "direction": dir, "operation": op}))?;
    Ok(())
}

fn cyl(s: &mut Session, d: f64, z0: f64, z1: f64, op: &str) -> Result<()> {
    run(
        s,
        "solid.cylinder",
        json!({"diameter": format!("{d} mm"), "height": format!("{} mm", z1 - z0), "base": [0, 0, z0], "axis": [0, 0, 1], "operation": op}),
    )?;
    Ok(())
}

/// A piece of a revolved outline in (r, z): a line to a point, or an arc through a point to one.
#[derive(Clone, Copy, Debug)]
enum Seg {
    To(f64, f64),
    Arc { via: (f64, f64), to: (f64, f64) },
}

/// A solid of revolution about z from a closed (r, z) outline starting at `from`, as one body or
/// joined or cut.
fn revolve_path(s: &mut Session, from: (f64, f64), segs: &[Seg], op: &str) -> Result<()> {
    run(s, "sketch.create", json!({"plane": "XZ"}))?;
    let sk = |(r, z): (f64, f64)| [r, -z];
    let mut at = from;
    let mut line: Vec<[f64; 2]> = vec![sk(at)];
    let flush = |s: &mut Session, line: &mut Vec<[f64; 2]>| -> Result<()> {
        if line.len() >= 2 {
            run(s, "sketch.line", json!({"points": line.clone()}))?;
        }
        let last = line.last().copied();
        line.clear();
        if let Some(l) = last {
            line.push(l);
        }
        Ok(())
    };
    for seg in segs {
        match *seg {
            Seg::To(r, z) => {
                line.push(sk((r, z)));
                at = (r, z);
            }
            Seg::Arc { via, to } => {
                flush(s, &mut line)?;
                run(s, "sketch.arc.three_point", json!({"start": sk(at), "through": sk(via), "end": sk(to)}))?;
                at = to;
                line = vec![sk(at)];
            }
        }
    }
    line.push(sk(from));
    flush(s, &mut line)?;
    fix_all(s)?;
    run(s, "sketch.finish", json!({}))?;
    run(s, "solid.revolve", json!({"axis": "y", "operation": op}))?;
    Ok(())
}

/// A closed outline of straight pieces, revolved.
fn revolve(s: &mut Session, pts: &[(f64, f64)], op: &str) -> Result<()> {
    let Some((first, rest)) = pts.split_first() else { return Ok(()) };
    let segs: Vec<Seg> = rest.iter().map(|(r, z)| Seg::To(*r, *z)).collect();
    revolve_path(s, *first, &segs, op)
}

/// Fix every point and curve of the sketch being drawn: a standard part's outline is its size, so
/// its sketches are fully defined and a check of the design finds nothing left free in them.
fn fix_all(s: &mut Session) -> Result<()> {
    let sketch = super::sketch_store::active(s).and_then(|id| super::sketch_store::read(&s.doc, id).ok());
    let entities: Vec<String> =
        sketch.map(|sk| sk.points.iter().map(|p| p.id.clone()).chain(sk.curves.iter().map(|c| c.id.clone())).collect()).unwrap_or_default();
    if !entities.is_empty() {
        run(s, "sketch.constraint.fix", json!({"entities": entities, "fixed": true}))?;
    }
    Ok(())
}

/// A thread on the cylinder through `at`, `length` long from the end nearest `at` (all of the
/// face when `None`): cosmetic, or cut into the shank when `modeled`.
fn thread(s: &mut Session, t: &Thread, at: Vec3, length: Option<f64>, modeled: bool) -> Result<()> {
    let mut p = match t {
        Thread::Designation(d) => json!({"face": at, "designation": d}),
        Thread::Form { major, pitch } => json!({"face": at, "form": {"major": format!("{major} mm"), "pitch": format!("{pitch} mm")}}),
    };
    if let Some(l) = length {
        p["length"] = json!(format!("{l} mm"));
    }
    if modeled {
        p["modeled"] = json!(true);
    }
    run(s, "solid.thread", p)?;
    Ok(())
}

/// The outline of a screw from its tip, up the shank, over the head and back down the axis.
fn screw_outline(sc: &Screw) -> ((f64, f64), Vec<Seg>, f64) {
    let detailed = sc.detail != Detail::Simple;
    let (d, len) = (sc.d, sc.len);
    let r = d / 2.0;
    let rs = sc.shank / 2.0;
    let mut segs = Vec::new();
    // Tip.
    let start = (0.0, -len);
    match sc.tip {
        Tip::Point { length } => {
            segs.push(Seg::To(r, -len + length.min(len * 0.5)));
        }
        Tip::Cup { dz } if detailed => {
            // The cup: a cone recess inside a rim of diameter dz, then a 45° chamfer out to d.
            let depth = 0.25 * dz;
            segs.clear();
            segs.push(Seg::To(dz / 2.0, -len));
            segs.push(Seg::To(r, -len + (r - dz / 2.0)));
            return cup_outline(sc, (0.0, -len + depth), segs);
        }
        Tip::Chamfer | Tip::Cup { .. } => {
            let c = if detailed { (0.12 * d).min(0.3 * len) } else { 0.0 };
            if c > 0.0 {
                segs.push(Seg::To(r - c, -len));
                segs.push(Seg::To(r, -len + c));
            } else {
                segs.push(Seg::To(r, -len));
            }
        }
    }
    head_outline(sc, start, segs, r, rs, detailed)
}

fn cup_outline(sc: &Screw, start: (f64, f64), segs: Vec<Seg>) -> ((f64, f64), Vec<Seg>, f64) {
    head_outline(sc, start, segs, sc.d / 2.0, sc.shank / 2.0, true)
}

fn head_outline(sc: &Screw, start: (f64, f64), mut segs: Vec<Seg>, r: f64, rs: f64, detailed: bool) -> ((f64, f64), Vec<Seg>, f64) {
    // A thinner unthreaded shank (wood screws) steps in where the thread ends.
    if let Some(b) = sc.thread_len
        && rs < r - 1e-9
    {
        let z = -sc.len + b;
        segs.push(Seg::To(r, z));
        segs.push(Seg::To(rs, z + (r - rs)));
    }
    let top = match sc.head {
        Head::Cap { dk, k } if k <= 0.0 => {
            // A set screw: its top, chamfered.
            let c = if detailed { 0.1 * dk } else { 0.0 };
            segs.push(Seg::To(rs, -c));
            if c > 0.0 {
                segs.push(Seg::To(rs - c, 0.0));
            }
            0.0
        }
        Head::Countersunk { dk, k, .. } => {
            segs.push(Seg::To(rs, -k));
            segs.push(Seg::To(dk / 2.0, 0.0));
            0.0
        }
        head => {
            // The under-head fillet into the bearing face.
            let f = if detailed { sc.fillet } else { 0.0 };
            if f > 0.0 {
                segs.push(Seg::To(rs, -f));
                let h = std::f64::consts::FRAC_1_SQRT_2;
                segs.push(Seg::Arc { via: (rs + f - f * h, -f + f * h), to: (rs + f, 0.0) });
            } else {
                segs.push(Seg::To(rs, 0.0));
            }
            match head {
                Head::Cap { dk, k } => {
                    let c = if detailed { 0.05 * dk } else { 0.0 };
                    segs.push(Seg::To(dk / 2.0, 0.0));
                    segs.push(Seg::To(dk / 2.0, k - c));
                    if c > 0.0 {
                        segs.push(Seg::To(dk / 2.0 - c, k));
                    }
                    segs.push(Seg::To(0.0, k));
                    k
                }
                Head::Button { dk, k } => {
                    // A short straight edge, then a dome to the axis: an arc centred on the axis.
                    let e = 0.12 * k;
                    let rr = dk / 2.0;
                    segs.push(Seg::To(rr, 0.0));
                    segs.push(Seg::To(rr, e));
                    let zc = (rr * rr + e * e - k * k) / (2.0 * (e - k));
                    let radius = k - zc;
                    let a0 = (e - zc).atan2(rr);
                    let mid = (a0 + std::f64::consts::FRAC_PI_2) / 2.0;
                    segs.push(Seg::Arc { via: (radius * mid.cos(), zc + radius * mid.sin()), to: (0.0, k) });
                    k
                }
                Head::Pan { dk, k } => {
                    // Straight side, a rounded edge, a flat top.
                    let rr = dk / 2.0;
                    let rho = 0.4 * k;
                    segs.push(Seg::To(rr, 0.0));
                    segs.push(Seg::To(rr, k - rho));
                    let h = std::f64::consts::FRAC_1_SQRT_2;
                    segs.push(Seg::Arc { via: (rr - rho + rho * h, k - rho + rho * h), to: (rr - rho, k) });
                    segs.push(Seg::To(0.0, k));
                    k
                }
                // A hex head is a prism joined over the shank (see `build_screw`).
                _ => {
                    segs.push(Seg::To(0.0, 0.0));
                    0.0
                }
            }
        }
    };
    if top <= 0.0 && !matches!(segs.last(), Some(Seg::To(x, _)) if *x == 0.0) {
        segs.push(Seg::To(0.0, 0.0));
    }
    (start, segs, top)
}

/// A screw in the active component.
/// Builds the screw; returns the detail it was built at. A modeled thread the kernel cannot cut
/// falls back to a cosmetic one, and the detail returned says so (never shown as modeled).
fn build_screw(s: &mut Session, sc: &Screw) -> Result<Detail> {
    let detailed = sc.detail != Detail::Simple;
    let (start, segs, mut top) = screw_outline(sc);
    if let Head::Hex { s: af, k } = sc.head {
        hex(s, af, 0.0, k, "new")?;
        // The shank runs up into the head.
        let mut segs: Vec<Seg> = segs.into_iter().filter(|seg| !matches!(seg, Seg::To(x, z) if *x == 0.0 && *z == 0.0)).collect();
        segs.retain(|seg| !matches!(seg, Seg::Arc { .. }) && !matches!(seg, Seg::To(_, z) if *z >= 0.0));
        let r = sc.d / 2.0;
        segs.push(Seg::To(r, k / 2.0));
        segs.push(Seg::To(0.0, k / 2.0));
        revolve_path(s, start, &segs, "join")?;
        if detailed {
            // The 30° chamfer on the head's top corners.
            let r0 = 0.95 * af / 2.0;
            let rc = sc.head.diameter() / 2.0 + 0.2;
            let drop = (rc - r0) * (30f64).to_radians().tan();
            revolve(s, &[(r0, k + 0.01), (rc, k + 0.01), (rc, k - drop)], "cut")?;
        }
        top = k;
    } else {
        revolve_path(s, start, &segs, "new")?;
    }
    if detailed && let Some(recess) = sc.recess {
        cut_recess(s, recess, top, sc.head)?;
    }
    if detailed {
        // On the shank just above the tip; the thread runs from that end.
        let tip_room = match sc.tip {
            Tip::Point { length } => length.min(sc.len * 0.5),
            _ => 0.12 * sc.d,
        };
        let z = -sc.len + tip_room + 0.25 * (sc.len - tip_room).min(sc.d);
        let length = sc.thread_len.map(|b| (b - tip_room).max(sc.d * 0.5));
        let at = Vec3::new(sc.d / 2.0, 0.0, z);
        if sc.detail == Detail::Modeled {
            if modeled_shank(s, sc, at).is_ok() {
                return Ok(Detail::Modeled);
            }
            thread(s, &sc.thread, at, length, false)?;
            return Ok(Detail::Standard);
        }
        thread(s, &sc.thread, at, length, false)?;
    }
    Ok(sc.detail)
}

/// The modeled thread of a screw, cut into its threaded length alone: the screw is split where
/// the thread ends, the thread is cut into the lower piece (a plain shank: a cylinder and its
/// tip), and the two stay two bodies of the part. The thread's helical walls are cut faceted,
/// finely; cut into the whole screw that faceting took in the head too (its dome, its recess),
/// which made a modeled screw take minutes. A plain shank takes seconds.
fn modeled_shank(s: &mut Session, sc: &Screw, at: Vec3) -> Result<()> {
    let names = |s: &Session| -> Vec<String> { s.model.state().bodies.iter().map(|b| b.name.clone()).collect() };
    let before = names(s);
    let [screw] = before.as_slice() else { return Err(bad("parts.insert", "a modeled thread needs the screw as one body")) };
    // Where the thread ends: its length from the tip, or (fully threaded) a little under the head.
    let top = match sc.thread_len {
        // Just inside the thread's end: where a reduced shank begins there is a step, and a split
        // in the step's own plane leaves no cylinder below it to thread.
        Some(b) if b < sc.len - 0.3 * sc.d => -sc.len + b - 0.05 * sc.d,
        _ => -0.3 * sc.d.min(sc.len / 3.0),
    };
    if !(top > -sc.len + 0.5 * sc.d) || at.z >= top {
        return Err(bad("parts.insert", "the screw is too short for a modeled thread"));
    }
    run(s, "solid.split_body", json!({"body": screw, "plane": {"origin": [0, 0, top], "normal": [0, 0, 1]}}))?;
    let pieces: Vec<(String, f64)> = s.model.state().bodies.iter().map(|b| (b.name.clone(), b.mesh().bounds().min.z)).collect();
    let (Some(lower), Some(upper)) = (
        pieces.iter().min_by(|a, b| a.1.total_cmp(&b.1)).map(|p| p.0.clone()),
        pieces.iter().max_by(|a, b| a.1.total_cmp(&b.1)).map(|p| p.0.clone()),
    ) else {
        return Err(bad("parts.insert", "splitting the screw for its thread failed"));
    };
    if lower == upper {
        return Err(bad("parts.insert", "splitting the screw for its thread failed"));
    }
    thread(s, &sc.thread, at, None, true)?;
    // The head and the threaded shank stay two bodies of the part, meeting on the split plane:
    // joining a faceted thread to the head is again a faceted boolean through the head, which
    // took more than ten minutes. The part is one component, listed and moved as one.
    let _ = upper;
    Ok(())
}

/// The drive recess, cut down from the head's top at `top`.
fn cut_recess(s: &mut Session, recess: Recess, top: f64, head: Head) -> Result<()> {
    let wide = head.diameter() + 2.0;
    match recess {
        Recess::Hex { s: af, t } => hex(s, af, top, top - t, "cut")?,
        Recess::Slot { n, t } => {
            run(s, "solid.box", json!({"length": wide, "width": n, "height": t + 1.0, "center": [0, 0, top - t / 2.0 + 0.5], "operation": "cut"}))?;
        }
        Recess::Phillips { m, t, .. } => {
            // Two crossed wings and the cone between them (a simplified cross recess).
            let b = 0.18 * m;
            // The two wings as one cross-shaped outline, cut in one go (two overlapping box cuts
            // can leave faces the kernel cannot tell apart on the larger heads).
            let (h, w) = (m / 2.0, b / 2.0);
            let cross = vec![[h, -w], [h, w], [w, w], [w, h], [-w, h], [-w, w], [-h, w], [-h, -w], [-w, -w], [-w, -h], [w, -h], [w, -w]];
            // The cone first, then the wings (cut the other way round, the cone met the wings' flat
            // walls and took seconds). The cone as a frustum from just above the top: a pointed cone starting in the top's
            // own plane makes the kernel fail and fall back to a slow cut (13 s for an M5 pan head).
            shrinking(s, |s, f| {
                let (r, d) = (0.32 * m * f, t * f);
                revolve(s, &[(0.0, top + 0.05), (r + 0.05 * r, top + 0.05), (0.12 * r, top - d), (0.0, top - d)], "cut").map(|()| Value::Null)
            })?;
            run(s, "sketch.create", json!({"plane": "XY", "offset": format!("{top} mm")}))?;
            run(s, "sketch.line", json!({"points": cross, "closed": true}))?;
            fix_all(s)?;
            run(s, "sketch.finish", json!({}))?;
            extrude_to(s, top, top - 0.6 * t, "cut")?;
        }
        Recess::Torx { a, t, .. } => {
            run(s, "sketch.create", json!({"plane": "XY", "offset": format!("{top} mm")}))?;
            run(s, "sketch.line", json!({"points": torx_outline(a), "closed": true}))?;
            fix_all(s)?;
            run(s, "sketch.finish", json!({}))?;
            extrude_to(s, top, top - t, "cut")?;
        }
    }
    Ok(())
}

/// Run `cut` at full size, then a little smaller where the kernel refuses that size.
fn shrinking(s: &mut Session, mut cut: impl FnMut(&mut Session, f64) -> Result<Value>) -> Result<()> {
    let mut last = None;
    for f in [1.0, 0.97, 0.92] {
        match cut(s, f) {
            Ok(_) => return Ok(()),
            Err(e) => last = Some(e),
        }
    }
    match last {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// A hexalobular socket's outline: six lobes reaching A/2, the inner diameter about 0.72 A.
fn torx_outline(a: f64) -> Vec<[f64; 2]> {
    let (outer, inner) = (a / 2.0, 0.36 * a);
    (0..48)
        .map(|i| {
            let th = f64::from(i) * std::f64::consts::TAU / 48.0;
            // A smooth lobe profile between the inner and the outer radius.
            let w = (0.5 + 0.5 * (6.0 * th).cos()).powf(0.8);
            let rr = inner + (outer - inner) * w;
            [rr * th.cos(), rr * th.sin()]
        })
        .collect()
}

/// Build a part in the active component; returns the detail a screw was built at.
fn build(s: &mut Session, sh: &Shape) -> Result<Option<Detail>> {
    let _frame = crate::frames::local_geometry();
    match sh {
        Shape::Screw(sc) => return build_screw(s, sc).map(Some),
        Shape::Nut { d, pitch, s: af, m } => {
            hex(s, *af, 0.0, *m, "new")?;
            cyl(s, *d, -1.0, m + 1.0, "cut")?;
            let _ = thread(s, &Thread::Designation(format!("M{}x{}", d, pitch)), Vec3::new(d / 2.0, 0.0, m / 2.0), None, false);
        }
        Shape::Ring { d_in, d_out, h } => {
            revolve(s, &[(d_in / 2.0, 0.0), (d_out / 2.0, 0.0), (d_out / 2.0, *h), (d_in / 2.0, *h)], "new")?;
        }
        Shape::Rod { d, len } => {
            revolve(s, &[(0.0, -len), (d / 2.0, -len), (d / 2.0, 0.0), (0.0, 0.0)], "new")?;
        }
    }
    Ok(None)
}

fn library(_s: &mut Session, p: &Value) -> Result<Value> {
    let fam = |id: &str| -> Value {
        let mut sizes: Vec<Value> = match id {
            "hex_nut" => HEX_NUT.iter().map(|r| json!({"size": r.0, "d": catalog::metric(r.0).map(|m| m.0), "pitch": catalog::metric(r.0).map(|m| m.1), "across_flats": r.1, "height": r.2})).collect(),
            "washer" => WASHER.iter().map(|r| json!({"size": r.0, "inner": r.1, "outer": r.2, "thickness": r.3})).collect(),
            "dowel_pin" => DOWEL.iter().map(|d| json!({"size": format!("{d}"), "d": d})).collect(),
            "bearing" => BEARINGS.iter().map(|r| json!({"size": r.0, "bore": r.1, "outer": r.2, "width": r.3})).collect(),
            id => catalog::screw_sizes(id).into_iter().map(|size| catalog::size_row(id, size)).collect(),
        };
        let screw = catalog::screw_family(id);
        let (name, standard) = match screw {
            Some(f) => (f.name, f.standard),
            None => OTHER_FAMILIES.iter().find(|f| f.0 == id).map(|f| (f.1, f.2)).unwrap_or(("", "")),
        };
        let lengths = (screw.is_some() || id == "dowel_pin").then(|| catalog::lengths(id).to_vec());
        if lengths.is_some() {
            for row in &mut sizes {
                let Some(size) = row.get("size").and_then(Value::as_str).map(str::to_string) else { continue };
                let Some(l) = shape(id, &size, None, Build::default()).ok().as_ref().and_then(shape_len) else { continue };
                if let Value::Object(m) = row {
                    m.insert("default_length".into(), json!(l));
                }
            }
        }
        let drives: Vec<&str> = screw.map(|f| f.drives.iter().filter(|d| **d != Drive::External).map(|d| d.id()).collect()).unwrap_or_default();
        let details: Vec<&str> = if screw.is_some() { vec!["simple", "standard", "modeled"] } else { Vec::new() };
        json!({
            "family": id, "name": name, "standard": standard,
            "basis": screw.map_or("standard", |f| f.basis), "range": screw.map(|f| f.range),
            "drives": drives, "details": details, "headed": screw.is_some_and(|_| !id.starts_with("set_screw")),
            "sizes": sizes, "lengths": lengths,
        })
    };
    match str_(p, "family") {
        Some(f) if family_ids().contains(&f) => Ok(fam(f)),
        Some(f) => Err(bad("parts.library", format!("unknown part family `{f}`"))),
        None => Ok(json!({"families": family_ids().into_iter().map(fam).collect::<Vec<_>>()})),
    }
}

fn part_name(family: &str, size: &str, sh: &Shape) -> String {
    match shape_len(sh) {
        Some(len) => format!("{} {size}x{}", label(family), round_len(len)),
        None => format!("{} {size}", label(family)),
    }
}

/// A length as a name shows it: whole millimetres without decimals.
fn round_len(len: f64) -> String {
    let r = (len * 100.0).round() / 100.0;
    if r.fract() == 0.0 { format!("{r:.0}") } else { format!("{r}") }
}

/// A standard part's part number and description: its standard and size (`ISO 4762 M6x20`), or
/// a bearing's designation, and the family's name with the size.
fn identity(family: &str, size: &str, sh: &Shape) -> (String, String) {
    let size = match shape_len(sh) {
        Some(len) => format!("{size}x{}", round_len(len)),
        None => size.to_string(),
    };
    let standard = match (family, sh) {
        ("socket_head_cap_screw", _) => "ISO 4762",
        ("socket_head_cap_screw_inch", _) => "ASME B18.3",
        ("button_head_screw", _) => "ISO 7380-1",
        ("countersunk_socket_screw", _) => "ISO 10642",
        ("countersunk_screw", Shape::Screw(sc)) => match sc.recess {
            Some(Recess::Slot { .. }) => "ISO 2009",
            Some(Recess::Torx { .. }) => "ISO 14581",
            _ => "ISO 7046-1",
        },
        ("pan_head_screw", Shape::Screw(sc)) => match sc.recess {
            Some(Recess::Slot { .. }) => "ISO 1580",
            Some(Recess::Torx { .. }) => "ISO 14583",
            _ => "ISO 7045",
        },
        ("hex_bolt", _) => "ISO 4017",
        ("hex_nut", _) => "ISO 4032",
        ("washer", _) => "ISO 7089",
        ("set_screw", _) => "ISO 4026",
        ("set_screw_cup", _) => "ISO 4029",
        ("sheet_metal_screw", _) => "ISO 7049",
        ("dowel_pin", _) => "ISO 8734",
        _ => "",
    };
    let name = family_name(family);
    let part_number = if standard.is_empty() { size.clone() } else { format!("{standard} {size}") };
    (part_number, format!("{name} {size}"))
}

/// Give a standard part its part number and description; a field someone changed since the last
/// size (`was`) is theirs and stays.
fn set_identity(s: &mut Session, comp: u64, now: (String, String), was: Option<(String, String)>) {
    use solidcraft_doc::metadata::{DESCRIPTION, Owner, PART_NUMBER};
    let Some(c) = s.doc.components.iter().find(|c| c.id == comp) else { return };
    let mut m = c.metadata.clone();
    for (k, new, old) in [(PART_NUMBER, now.0, was.as_ref().map(|w| w.0.as_str())), (DESCRIPTION, now.1, was.as_ref().map(|w| w.1.as_str()))] {
        if m.text(k).is_none_or(|cur| Some(cur) == old) {
            let _ = m.set(Owner::Component, k, Value::String(new));
        }
    }
    if m != c.metadata
        && let Some(c) = s.doc_mut().components.iter_mut().find(|c| c.id == comp)
    {
        c.metadata = m;
    }
}

fn label(family: &str) -> &'static str {
    match family {
        "socket_head_cap_screw" | "socket_head_cap_screw_inch" => "SHCS",
        "button_head_screw" => "Button Screw",
        "countersunk_socket_screw" => "CSK Socket Screw",
        "countersunk_screw" => "CSK Screw",
        "pan_head_screw" => "Pan Screw",
        "hex_bolt" => "Hex Bolt",
        "hex_nut" => "Hex Nut",
        "washer" => "Washer",
        "set_screw" | "set_screw_cup" => "Set Screw",
        "sheet_metal_screw" => "Tapping Screw",
        "wood_screw" => "Wood Screw",
        "dowel_pin" => "Dowel Pin",
        _ => "Bearing",
    }
}

fn length_param(p: &Value, cmd: &str) -> Result<Option<f64>> {
    match p.get("length") {
        None | Some(Value::Null) => Ok(None),
        Some(_) => {
            let l = num(p, "length").filter(|l| l.is_finite() && *l > 0.0 && *l <= 2000.0).ok_or_else(|| bad(cmd, "`length` must be 0…2000 mm"))?;
            Ok(Some(l))
        }
    }
}

fn build_param(p: &Value, cmd: &str) -> Result<Build> {
    let drive = match str_(p, "drive") {
        None => None,
        Some(d) => Some(Drive::parse(d).ok_or_else(|| bad(cmd, format!("unknown drive `{d}` (hex_socket, phillips, slotted, torx)")))?),
    };
    let detail = match str_(p, "detail") {
        None => Detail::Standard,
        Some(d) => Detail::parse(d).ok_or_else(|| bad(cmd, format!("unknown detail `{d}` (simple, standard, modeled)")))?,
    };
    Ok(Build { drive, detail })
}

/// Where and how a part goes: the parameters of `parts.insert` read once.
struct Placement {
    at: Vec3,
    /// The round edge picked (its centre, normal and radius), when one was.
    circle: Option<seat::Circle>,
    entrance: Entrance,
    flip: bool,
    offset: f64,
    washer: bool,
}

fn placement(s: &Session, p: &Value, cmd: &str) -> Result<Option<Placement>> {
    let Some(at) = p.get("at").and_then(vec3) else { return Ok(None) };
    let entrance = match p.get("entrance") {
        None | Some(Value::Null) => Entrance::Auto,
        Some(Value::String(e)) if e == "auto" => Entrance::Auto,
        Some(Value::String(e)) if e == "other" => Entrance::Other,
        Some(v) => Entrance::Near(vec3(v).ok_or_else(|| bad(cmd, "`entrance` is auto, other or a point [x, y, z] near the end to go in by"))?),
    };
    let offset = match p.get("offset") {
        None | Some(Value::Null) => 0.0,
        Some(v) => v
            .as_f64()
            .or_else(|| {
                v.as_str()
                    .and_then(|t| s.doc.eval(&s.doc.with_design_unit(t, solidcraft_doc::expr::Kind::Length), solidcraft_doc::expr::Kind::Length).ok())
            })
            .filter(|v| v.is_finite() && v.abs() <= 2000.0)
            .ok_or_else(|| bad(cmd, "`offset` must be a distance (a number in mm, or a length such as \"2 mm\")"))?,
    };
    let circle = match p.get("circle") {
        None | Some(Value::Null) => None,
        Some(c) => {
            let center = c.get("center").and_then(vec3);
            let axis = c.get("axis").and_then(vec3).and_then(|a| a.normalized());
            let radius = c.get("radius").and_then(Value::as_f64).filter(|r| r.is_finite() && *r > 0.0 && *r < 1e5);
            match (center, axis, radius) {
                (Some(center), Some(axis), Some(radius)) => Some(seat::Circle { center, axis, radius }),
                _ => return Err(bad(cmd, "`circle` is {center: [x, y, z], axis: [x, y, z], radius} (the round edge picked)")),
            }
        }
    };
    Ok(Some(Placement { at, circle, entrance, flip: bool_(p, "flip").unwrap_or(false), offset, washer: bool_(p, "washer").unwrap_or(false) }))
}

/// The seat and the frame for a part placed at a hole or face, with the fit notes.
fn seat_part(s: &Session, family: &str, size: &str, sh: &Shape, pl: &Placement) -> Result<(seat::Seat, Vec3, Vec3, Vec<seat::Note>, Option<Shape>)> {
    let cmd = "parts.insert (Insert Fastener)";
    let st = s.world_state();
    let hardware = |b: &solidcraft_doc::ModelBody| s.doc.parts.contains_key(&s.doc.model_body_component(b));
    let found = seat::find(&st, pl.at, pl.circle, pl.entrance, &hardware).map_err(|e| bad(cmd, e))?;
    let screw = match sh {
        Shape::Screw(sc) => Some(sc),
        _ => None,
    };
    let set_screw = family.starts_with("set_screw");
    let flat_head = screw.is_some_and(|sc| !sc.head.conical()) && !set_screw;
    let washer =
        if pl.washer && flat_head { shape("washer", size, None, Build::default()).ok().filter(|w| matches!(w, Shape::Ring { .. })) } else { None };
    let thick = match &washer {
        Some(Shape::Ring { h, .. }) => *h,
        _ => 0.0,
    };
    let (origin, z, mut notes) = seat::place(screw, set_screw, &found, pl.flip, pl.offset, thick);
    if pl.washer && washer.is_none() {
        notes.push(if flat_head {
            seat::note("info", "parts.fit.no_washer", &[("size", size.to_string())])
        } else {
            seat::note("info", "parts.fit.washer_flat_only", &[])
        });
    }
    Ok((found, origin, z, notes, washer))
}

fn notes_json(notes: &[seat::Note]) -> Value {
    json!(
        notes
            .iter()
            .map(|n| {
                let args: serde_json::Map<String, Value> = n.args.iter().map(|(k, v)| ((*k).to_string(), json!(v))).collect();
                json!({"level": n.level, "message": n.text, "id": n.key, "args": args})
            })
            .collect::<Vec<_>>()
    )
}

fn seat_json(found: &seat::Seat, origin: Vec3, z: Vec3) -> Value {
    let mut v = json!({
        "seat": found.kind.id(), "point": [found.point.x, found.point.y, found.point.z],
        "normal": [found.normal.x, found.normal.y, found.normal.z],
        "origin": [origin.x, origin.y, origin.z], "z": [z.x, z.y, z.z],
        "hole_diameter": found.hole, "ambiguous": found.ambiguous,
        "other_entrance": found.other.map(|o| json!([o.x, o.y, o.z])),
    });
    match found.kind {
        seat::SeatKind::Counterbore { diameter, depth } => {
            v["counterbore"] = json!({"diameter": diameter, "depth": depth});
        }
        seat::SeatKind::Countersink { diameter, angle, depth } => {
            v["countersink"] = json!({"diameter": diameter, "angle": angle, "depth": depth});
        }
        _ => {}
    }
    v
}

fn fit(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "parts.fit";
    let family = str_(p, "family").ok_or_else(|| bad(cmd, "`family` is required (parts.library)"))?.to_string();
    let size = str_(p, "size").ok_or_else(|| bad(cmd, "`size` is required"))?.to_string();
    let sh = shape(&family, &size, length_param(p, cmd)?, build_param(p, cmd)?).map_err(|e| bad(cmd, e))?;
    let pl = placement(s, p, cmd)?.ok_or_else(|| bad(cmd, "`at` is required: a point on a hole's rim or wall, or on a planar face"))?;
    let (found, origin, z, notes, _) = seat_part(s, &family, &size, &sh, &pl)?;
    let mut out = seat_json(&found, origin, z);
    out["fit"] = notes_json(&notes);
    Ok(out)
}

/// Put occurrence `occ` with its frame's origin at `origin` and its +z along `z` (world).
fn place_occurrence(s: &mut Session, occ: u64, origin: Vec3, z: Vec3) {
    let dir = z.normalized().unwrap_or(Vec3::Z);
    let axis = Vec3::Z.cross(dir).normalized().unwrap_or(Vec3::X);
    let mut m = solidcraft_doc::rigid(Vec3::ZERO, Vec3::ZERO, axis, Vec3::Z.dot(dir).clamp(-1.0, 1.0).acos());
    m[3] = [origin.x, origin.y, origin.z, 1.0];
    if let Some(o) = s.doc_mut().occurrences.iter_mut().find(|o| o.id == occ) {
        o.transform = m;
    }
}

fn insert(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "parts.insert (Insert Fastener)";
    let family = str_(p, "family").ok_or_else(|| bad(cmd, "`family` is required (parts.library)"))?.to_string();
    let size = str_(p, "size").ok_or_else(|| bad(cmd, "`size` is required"))?.to_string();
    let b = build_param(p, cmd)?;
    let sh = shape(&family, &size, length_param(p, cmd)?, b).map_err(|e| bad(cmd, e))?;
    let pl = placement(s, p, cmd)?;
    // The seat and the occurrence the hole belongs to, found before the part exists.
    let seated = match &pl {
        Some(pl) => {
            let (found, origin, z, notes, washer) = seat_part(s, &family, &size, &sh, pl)?;
            let host = super::joints::occurrence_at(s, found.point).or_else(|| super::joints::occurrence_at(s, pl.at));
            let host = host.ok_or_else(|| bad(cmd, "no body at `at` (pick a hole's rim or wall, or a planar face)"))?;
            Some((found, origin, z, notes, washer, host))
        }
        None => None,
    };
    let name = str_(p, "name").map(str::to_string).unwrap_or_else(|| part_name(&family, &size, &sh));
    let active = s.active_component;
    // Hardware is fitted to other parts: it starts free even as the design's first part (#2804).
    let c = run(s, "component.create", json!({"name": name, "grounded": false}))?;
    let (comp, occ) = (c["component"].as_u64().unwrap_or(0), c["occurrence"].as_u64().unwrap_or(0));
    let built = build(s, &sh)?.unwrap_or(b.detail);
    s.doc_mut().parts.insert(
        comp,
        solidcraft_doc::StandardPart {
            family: family.clone(),
            size: size.clone(),
            length: shape_len(&sh),
            drive: b.drive.map(|d| d.id().to_string()),
            detail: (built != Detail::Standard).then(|| built.id().to_string()),
        },
    );
    set_identity(s, comp, identity(&family, &size, &sh), None);
    run(s, "component.activate", json!({"component": active}))?;
    let mut out = json!({"component": comp, "occurrence": occ, "name": name, "detail": built.id()});
    if built != b.detail {
        // Said plainly: the thread is cosmetic, not modeled.
        out["warning"] = json!(MODELED_FALLBACK);
    }
    if let Some((found, origin, z, notes, washer, host)) = seated {
        place_occurrence(s, occ, origin, z);
        // Held at its seat: the part's −z meets the seat's z, as a joint mates two frames. Joint
        // origins are given in world coordinates, and the part already stands at its seat.
        let j = run(
            s,
            "joint.create",
            json!({"type": "rigid", "a": {"occurrence": host, "point": [origin.x, origin.y, origin.z], "z": [z.x, z.y, z.z]},
                   "b": {"occurrence": occ, "point": [origin.x, origin.y, origin.z], "z": [-z.x, -z.y, -z.z]}, "name": format!("{name} seat")}),
        )?;
        out["joint"] = j["joint"].clone();
        if let Some(Shape::Ring { h, .. }) = washer {
            // The washer under the head, on the seat; the screw already stands its thickness up.
            let base = origin - z * h;
            let w = insert(s, &json!({"family": "washer", "size": size, "point": [base.x, base.y, base.z], "direction": [z.x, z.y, z.z]}))?;
            out["washer"] = w["component"].clone();
            if let Some(wocc) = w["occurrence"].as_u64() {
                let _ = run(
                    s,
                    "joint.create",
                    json!({"type": "rigid", "a": {"occurrence": host, "point": [base.x, base.y, base.z], "z": [z.x, z.y, z.z]},
                           "b": {"occurrence": wocc, "point": [base.x, base.y, base.z], "z": [-z.x, -z.y, -z.z]}, "name": format!("{name} washer seat")}),
                );
            }
        }
        let mut placed = seat_json(&found, origin, z);
        placed["fit"] = notes_json(&notes);
        out["fit"] = placed["fit"].take();
        out["placement"] = placed;
    } else if let Some(pt) = p.get("point").and_then(vec3) {
        // Placed at a point, its +z along `direction`.
        let dir = p.get("direction").and_then(vec3).and_then(|d| d.normalized()).unwrap_or(Vec3::Z);
        place_occurrence(s, occ, pt, dir);
    }
    Ok(out)
}

fn shape_len(sh: &Shape) -> Option<f64> {
    match sh {
        Shape::Screw(sc) => Some(sc.len),
        Shape::Rod { len, .. } => Some(*len),
        _ => None,
    }
}

/// Building the replacement runs several feature commands. Keep their intermediate history
/// and any failed build on a scratch session; the outer command records one complete undo.
fn resize_atomic(s: &mut Session, p: &Value) -> Result<Value> {
    let mut computed = s.scratch();
    let result = resize(&mut computed, p)?;
    computed.undo.clear();
    computed.active_component = s.active_component;
    computed.active_occurrence_path = s.active_occurrence_path.clone();
    computed.active_sketch = s.active_sketch.filter(|id| computed.doc.feature(*id).is_some());
    s.accept_computed(computed);
    Ok(result)
}

fn resize(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "parts.resize";
    let key = match p.get("component") {
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::String(x)) => x.clone(),
        _ => return Err(bad(cmd, "`component` must be an id or a name")),
    };
    let comp = s.doc.find_component(&key).ok_or_else(|| bad(cmd, format!("no component `{key}`")))?;
    let part = s.doc.parts.get(&comp).cloned().ok_or_else(|| bad(cmd, "that component is not a standard part"))?;
    let size = str_(p, "size").map(str::to_string).unwrap_or(part.size.clone());
    let length = length_param(p, cmd)?.or(if size == part.size { part.length } else { None });
    let was_build =
        Build { drive: part.drive.as_deref().and_then(Drive::parse), detail: part.detail.as_deref().and_then(Detail::parse).unwrap_or_default() };
    let asked = build_param(p, cmd)?;
    let b = Build { drive: asked.drive.or(was_build.drive), detail: if p.get("detail").is_some() { asked.detail } else { was_build.detail } };
    let sh = shape(&part.family, &size, length, b).map_err(|e| bad(cmd, e))?;
    // Rebuild: the component's features go, the new shape is built in their place.
    let ids: Vec<u64> = s.doc.features.iter().filter(|f| f.component == comp).map(|f| f.id).collect();
    for id in ids.iter().rev() {
        let _ = s.doc_mut().delete_feature(*id);
    }
    let active = s.active_component;
    run(s, "component.activate", json!({"component": comp}))?;
    let built = build(s, &sh)?.unwrap_or(b.detail);
    let name = part_name(&part.family, &size, &sh);
    let was = shape(&part.family, &part.size, part.length, was_build).ok().map(|old| identity(&part.family, &part.size, &old));
    set_identity(s, comp, identity(&part.family, &size, &sh), was);
    s.doc_mut().parts.insert(
        comp,
        solidcraft_doc::StandardPart {
            family: part.family.clone(),
            size: size.clone(),
            length: shape_len(&sh),
            drive: b.drive.map(|d| d.id().to_string()),
            detail: (built != Detail::Standard).then(|| built.id().to_string()),
        },
    );
    if let Some(c) = s.doc_mut().components.iter_mut().find(|c| c.id == comp) {
        c.name = name.clone();
    }
    run(s, "component.activate", json!({"component": active}))?;
    s.refresh();
    if let Some(e) = s.model.results.iter().find_map(|r| r.error.clone()) {
        return Err(EngineError::Other(e));
    }
    let mut out = json!({"component": comp, "name": name, "size": size, "length": shape_len(&sh), "detail": built.id()});
    if built != b.detail {
        out["warning"] = json!(MODELED_FALLBACK);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::Session;

    fn run(s: &mut Session, id: &str, p: Value) -> Value {
        match s.execute(id, &p) {
            Ok(v) => v,
            Err(e) => panic!("{id} {p}: {e}"),
        }
    }

    fn bbox(s: &Session, prefix: &str) -> (solidcraft_geom::Vec3, solidcraft_geom::Vec3) {
        let st = s.world_state();
        let comp = s.doc.components.iter().find(|c| c.name.starts_with(prefix)).map(|c| c.id).unwrap_or(0);
        let b = st
            .bodies
            .iter()
            .filter(|b| s.doc.model_body_component(b) == comp)
            .fold(solidcraft_geom::Aabb3::EMPTY, |a, b| a.union(&b.mesh().bounds()));
        (b.min, b.max)
    }

    #[test]
    fn dimensions_follow_the_standard_tables() {
        let l = run(&mut Session::default(), "parts.library", json!({"family": "socket_head_cap_screw"}));
        let m6 = l["sizes"].as_array().and_then(|a| a.iter().find(|x| x["size"] == "M6")).cloned().unwrap_or_default();
        assert_eq!((m6["head_diameter"].as_f64(), m6["head_height"].as_f64(), m6["socket"].as_f64()), (Some(10.0), Some(6.0), Some(5.0)));
        // An M6 x 20 cap screw: head Ø10 x 6, shank 20 long.
        let mut s = Session::default();
        run(&mut s, "parts.insert", json!({"family": "socket_head_cap_screw", "size": "M6", "length": 20}));
        let (lo, hi) = bbox(&s, "SHCS M6x20");
        assert!((hi.x - lo.x - 10.0).abs() < 1e-6 && (lo.z + 20.0).abs() < 1e-6 && (hi.z - 6.0).abs() < 1e-6, "{lo:?} {hi:?}");
        assert!(s.model.state().threads.iter().any(|t| t.designation.starts_with("M6")), "{:?}", s.model.state().threads);
        // An M8 nut: 13 across flats (14.43 across corners), 6.8 high.
        let mut n = Session::default();
        run(&mut n, "parts.insert", json!({"family": "hex_nut", "size": "M8"}));
        let (lo, hi) = bbox(&n, "Hex Nut M8");
        let (w, h) = ((hi.x - lo.x).max(hi.y - lo.y), hi.z - lo.z);
        assert!((w - 13.0 / (std::f64::consts::PI / 6.0).cos()).abs() < 1e-6 && (h - 6.8).abs() < 1e-6, "{w} {h}");
        // A 608 bearing: 8 x 22 x 7.
        let mut b = Session::default();
        run(&mut b, "parts.insert", json!({"family": "bearing", "size": "608"}));
        let (lo, hi) = bbox(&b, "Bearing 608");
        assert!((hi.x - lo.x - 22.0).abs() < 1e-6 && (hi.z - lo.z - 7.0).abs() < 1e-6);
        assert!(b.execute("parts.insert", &json!({"family": "hex_nut", "size": "M7"})).is_err());
    }

    /// The Length list of a dialog opens on the length an insert gets when none is asked for,
    /// so the library reports that length for every size of every family that has lengths. The
    /// rule differs by family, so the reported value is the one the part is actually built to.
    #[test]
    fn the_library_reports_the_default_length_of_every_size() {
        let all = run(&mut Session::default(), "parts.library", json!({}));
        let families = all["families"].as_array().cloned().unwrap_or_default();
        assert!(!families.is_empty(), "{all}");
        for fam in families {
            let id = fam["family"].as_str().unwrap_or_default().to_string();
            let standard: Vec<f64> = fam["lengths"].as_array().map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
            for row in fam["sizes"].as_array().cloned().unwrap_or_default() {
                let size = row["size"].as_str().unwrap_or_default().to_string();
                let reported = row["default_length"].as_f64();
                if standard.is_empty() {
                    assert!(reported.is_none(), "{id} {size} has no lengths of its own but reports a default");
                    continue;
                }
                // What an insert that asks for no length is actually built to.
                let mut s = Session::default();
                let out = run(&mut s, "parts.insert", json!({"family": id, "size": size}));
                let built = s.doc.parts.get(&out["component"].as_u64().unwrap_or(0)).and_then(|p| p.length);
                assert_eq!(reported, built, "{id} {size}: reported default is not what an insert builds");
                assert!(standard.iter().any(|l| Some(*l) == reported), "{id} {size}: {reported:?} is not one of the standard lengths");
            }
        }
    }

    /// #2091: the second and larger ISO sizes, M2, M2.5, M14, M24 and M30, are in the screw, bolt,
    /// nut and washer tables (they stopped at M3 and M20).
    #[test]
    fn small_and_large_iso_sizes_insert() {
        for family in ["socket_head_cap_screw", "hex_bolt", "hex_nut", "washer"] {
            let l = run(&mut Session::default(), "parts.library", json!({"family": family}));
            let sizes: Vec<&str> = l["sizes"].as_array().unwrap().iter().filter_map(|x| x["size"].as_str()).collect();
            for size in ["M2", "M2.5", "M14", "M24", "M30"] {
                assert!(sizes.contains(&size), "{family} has {size}: {sizes:?}");
            }
        }
        // An M2.5 x 8 cap screw: head Ø4.5 x 2.5, shank 8 long.
        let mut s = Session::default();
        run(&mut s, "parts.insert", json!({"family": "socket_head_cap_screw", "size": "M2.5", "length": 8}));
        let (lo, hi) = bbox(&s, "SHCS M2.5x8");
        assert!((hi.x - lo.x - 4.5).abs() < 1e-6 && (lo.z + 8.0).abs() < 1e-6 && (hi.z - 2.5).abs() < 1e-6, "{lo:?} {hi:?}");
        // An M24 nut: 36 across flats, 21.5 high.
        let mut n = Session::default();
        run(&mut n, "parts.insert", json!({"family": "hex_nut", "size": "M24"}));
        let (lo, hi) = bbox(&n, "Hex Nut M24");
        let (w, h) = ((hi.x - lo.x).max(hi.y - lo.y), hi.z - lo.z);
        assert!((w - 36.0 / (std::f64::consts::PI / 6.0).cos()).abs() < 1e-6 && (h - 21.5).abs() < 1e-6, "{w} {h}");
        // An M30 washer: Ø56 x 4.
        let mut w = Session::default();
        run(&mut w, "parts.insert", json!({"family": "washer", "size": "M30"}));
        let (lo, hi) = bbox(&w, "Washer M30");
        assert!((hi.x - lo.x - 56.0).abs() < 1e-6 && (hi.z - lo.z - 4.0).abs() < 1e-6, "{lo:?} {hi:?}");
    }

    #[test]
    fn a_screw_seats_in_a_hole_and_resizes() {
        let mut s = Session::default();
        run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 10, "body_name": "Plate"}));
        run(&mut s, "solid.hole", json!({"position": [20, 15, 10], "diameter": 6.4}));
        // Pick the hole's rim at the top face.
        let r = run(&mut s, "parts.insert", json!({"family": "socket_head_cap_screw", "size": "M6", "length": 20, "at": [23.2, 15, 10]}));
        assert!(r["joint"].is_number(), "{r}");
        let (lo, hi) = bbox(&s, "SHCS M6x20");
        // The head sits flush on the top face, the shank down the hole's axis.
        assert!((hi.z - 16.0).abs() < 1e-6 && (lo.z + 10.0).abs() < 1e-6, "{lo:?} {hi:?}");
        assert!(((lo.x + hi.x) / 2.0 - 20.0).abs() < 1e-6 && ((lo.y + hi.y) / 2.0 - 15.0).abs() < 1e-6);
        // M8 x 25: rebuilt in place, still seated.
        let comp = r["component"].as_u64().unwrap_or(0);
        run(&mut s, "parts.resize", json!({"component": comp, "size": "M8", "length": 25}));
        let (lo, hi) = bbox(&s, "SHCS M8x25");
        assert!((hi.z - 18.0).abs() < 1e-6 && (lo.z + 15.0).abs() < 1e-6, "{lo:?} {hi:?}");
        assert!(s.model.state().threads.iter().any(|t| t.designation == "M8" && (t.pitch - 1.25).abs() < 1e-9));
    }

    #[test]
    fn every_sketch_of_a_standard_part_is_fully_defined() {
        for (family, size, resized) in [
            ("socket_head_cap_screw", "M6", "M8"),
            ("hex_bolt", "M6", "M8"),
            ("hex_nut", "M6", "M8"),
            ("washer", "M6", "M8"),
            ("set_screw", "M6", "M8"),
            ("dowel_pin", "6", "8"),
            ("bearing", "608", "6200"),
        ] {
            let mut s = Session::default();
            let part = run(&mut s, "parts.insert", json!({"family": family, "size": size}));
            for step in ["inserted", "resized"] {
                let st = s.model.state();
                let free: Vec<_> =
                    st.sketches.iter().filter(|k| k.report.dof != 0 || !k.report.fully_constrained()).map(|k| (&k.name, k.report.dof)).collect();
                assert!(!st.sketches.is_empty() && free.is_empty(), "{family} {step}: {free:?}");
                assert!(s.model.results.iter().all(|r| r.error.is_none()), "{family} {step}");
                run(&mut s, "parts.resize", json!({"component": part["component"], "size": resized}));
            }
        }
    }

    #[test]
    fn resizing_placed_parts_uses_local_geometry_and_millimetres_in_every_design_unit() {
        for (family, initial, resized, prefix) in [
            ("socket_head_cap_screw", "M6", "M8", "SHCS"),
            ("hex_bolt", "M6", "M8", "Hex Bolt"),
            ("hex_nut", "M6", "M8", "Hex Nut"),
            ("washer", "M6", "M8", "Washer"),
            ("set_screw", "M6", "M8", "Set Screw"),
            ("dowel_pin", "6", "8", "Dowel Pin"),
            ("bearing", "608", "6200", "Bearing"),
        ] {
            let mut bounds = Vec::new();
            for units in ["mm", "in"] {
                let mut s = Session::default();
                run(&mut s, "document.units", json!({"units":units}));
                let part = run(&mut s, "parts.insert", json!({"family":family,"size":initial,"length":20,"point":[40,50,60],"direction":[1,0,0]}));
                run(&mut s, "parts.resize", json!({"component":part["component"],"size":resized,"length":30}));
                assert!(s.model.results.iter().all(|r| r.error.is_none()), "{family} {units}");
                let b = bbox(&s, prefix);
                assert!(b.0.x < b.1.x && b.0.y < b.1.y && b.0.z < b.1.z, "{family} {units}: {b:?}");
                if matches!(family, "socket_head_cap_screw" | "hex_bolt" | "hex_nut" | "set_screw") {
                    assert!(s.model.state().threads.iter().any(|t| t.designation == "M8" && (t.pitch - 1.25).abs() < 1e-9), "{family} {units}");
                }
                if family == "dowel_pin" {
                    assert!(b.0.dist(solidcraft_geom::Vec3::new(10., 46., 56.)) < 1e-6, "{b:?}");
                    assert!(b.1.dist(solidcraft_geom::Vec3::new(40., 54., 64.)) < 1e-6, "{b:?}");
                }
                bounds.push(b);
            }
            assert!(bounds[0].0.dist(bounds[1].0) < 1e-6 && bounds[0].1.dist(bounds[1].1) < 1e-6, "{family}: {bounds:?}");
        }
    }

    #[test]
    fn resizing_a_part_is_one_undo_and_keeps_the_active_occurrence() {
        let mut s = Session::default();
        let part = run(&mut s, "parts.insert", json!({"family":"socket_head_cap_screw","size":"M6","length":20}));
        let id = part["component"].as_u64().unwrap_or(0);
        let copied = run(&mut s, "occurrence.copy", json!({"component":id,"translate":[40,0,0]}));
        let path = vec![copied["occurrence"].as_u64().unwrap_or(0)];
        run(&mut s, "component.activate", json!({"component":id,"occurrence":copied["occurrence"],"path":path}));
        let before = s.doc.clone();
        let undo = s.undo.len();
        run(&mut s, "parts.resize", json!({"component":id,"size":"M8","length":25}));
        assert_eq!(s.undo.len(), undo + 1);
        assert_eq!(s.active_component, id);
        assert_eq!(s.active_occurrence_path, Some(path.clone()));
        let after = s.doc.clone();
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.doc, before);
        let redo = s.redo.len();
        assert!(s.execute("parts.resize", &json!({"component":id,"length":0})).is_err());
        assert_eq!(s.doc, before);
        assert_eq!(s.redo.len(), redo);
        assert_eq!(s.active_occurrence_path, Some(path));
        run(&mut s, "edit.redo", json!({}));
        assert_eq!(s.doc, after);
    }

    #[test]
    fn resizing_a_part_at_the_history_limit_drops_only_one_old_step() {
        let mut s = Session::default();
        let part = run(&mut s, "parts.insert", json!({"family":"washer","size":"M6"}));
        let Some(snapshot) = s.undo.last().cloned() else { panic!("insert did not record history") };
        s.undo = (0..crate::MAX_UNDO)
            .map(|index| {
                let mut old = snapshot.clone();
                old.label = format!("Earlier step {index}");
                old
            })
            .collect();
        run(&mut s, "parts.resize", json!({"component":part["component"],"size":"M8"}));
        assert_eq!(s.undo.len(), crate::MAX_UNDO);
        assert_eq!(s.undo.first().map(|step| step.label.as_str()), Some("Earlier step 1"));
        assert_eq!(s.undo.last().map(|step| step.label.as_str()), Some("Change Part Size"));
    }

    /// The plate the seating tests drill: 40 x 30 x 10, its top at z = 10.
    fn plate(hole: Value) -> Session {
        let mut s = Session::default();
        run(&mut s, "solid.box", json!({"length": 40, "width": 30, "height": 10, "body_name": "Plate"}));
        if !hole.is_null() {
            run(&mut s, "solid.hole", hole);
        }
        s
    }

    fn ids(r: &Value) -> Vec<String> {
        r["fit"].as_array().into_iter().flatten().filter_map(|n| n["id"].as_str().map(str::to_string)).collect()
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-3
    }

    /// On a planar face with no hole, the head's bearing plane sits on the face at the picked
    /// point, not at the face's centre, and the fit says no hole was found (none is made).
    #[test]
    fn a_screw_on_a_plain_face_sits_at_the_picked_point() {
        let mut s = plate(Value::Null);
        let solids = s.world_state().bodies.len();
        let r = run(&mut s, "parts.insert", json!({"family": "socket_head_cap_screw", "size": "M5", "length": 16, "at": [8, 7, 10]}));
        assert_eq!(r["placement"]["seat"], "face", "{r}");
        assert!(ids(&r).contains(&"parts.fit.no_hole".to_string()), "{r}");
        let (lo, hi) = bbox(&s, "SHCS M5x16");
        assert!(near((lo.x + hi.x) / 2.0, 8.0) && near((lo.y + hi.y) / 2.0, 7.0) && near(hi.z, 15.0) && near(lo.z, -6.0), "{lo:?} {hi:?}");
        // Nothing drilled: the plate is untouched, the screw is one more body.
        assert_eq!(s.world_state().bodies.len(), solids + 1);
    }

    /// A hole drilled into a side face: the screw's axis follows the hole, whatever its direction.
    #[test]
    fn a_screw_follows_a_rotated_hole() {
        let mut s = plate(json!({"position": [40, 15, 5], "direction": [-1, 0, 0], "diameter": 5.5, "depth": 20}));
        let r = run(&mut s, "parts.insert", json!({"family": "socket_head_cap_screw", "size": "M5", "length": 16, "at": [40, 17.75, 5]}));
        let z = &r["placement"]["z"];
        assert!(near(z[0].as_f64().unwrap_or(0.0), 1.0), "{r}");
        let (lo, hi) = bbox(&s, "SHCS M5x16");
        assert!(near(hi.x, 45.0) && near(lo.x, 24.0) && near((lo.y + hi.y) / 2.0, 15.0) && near((lo.z + hi.z) / 2.0, 5.0), "{lo:?} {hi:?}");
    }

    /// A through hole has two entrances: "other" seats the screw at the far one, pointing out of it.
    #[test]
    fn a_through_hole_seats_at_the_chosen_entrance() {
        let mut s = plate(json!({"position": [20, 15, 10], "diameter": 6.4}));
        let f = run(&mut s, "parts.fit", json!({"family": "socket_head_cap_screw", "size": "M6", "length": 20, "at": [23.2, 15, 10]}));
        assert!(f["other_entrance"].is_array(), "{f}");
        let r = run(
            &mut s,
            "parts.insert",
            json!({"family": "socket_head_cap_screw", "size": "M6", "length": 20, "at": [23.2, 15, 10], "entrance": "other"}),
        );
        assert_eq!(r["placement"]["seat"], "plain", "{r}");
        // The screw now in the hole is not material the hole is measured against.
        let f = run(&mut s, "parts.fit", json!({"family": "hex_nut", "size": "M6", "at": [23.2, 15, 10]}));
        assert_eq!(f["seat"], "plain", "{f}");
        let (lo, hi) = bbox(&s, "SHCS M6x20");
        assert!(near(lo.z, -6.0) && near(hi.z, 20.0), "{lo:?} {hi:?}");
    }

    /// A pick on a hole's rim lands on the drawn facets, a little inside the true edge, and
    /// anywhere along it; the round edge's circle may come with it. Each way the screw stands on
    /// the hole's axis, never where the pick landed.
    #[test]
    fn a_rim_pick_centres_the_screw_on_the_hole() {
        let hole = json!({"position": [20, 15, 10], "diameter": 6.4});
        let d = std::f64::consts::FRAC_1_SQRT_2 * 3.2;
        let picks = [
            (json!([20.0 + 3.2 * 0.98, 15.0, 10.0]), false),
            (json!([20.0 + d * 0.99, 15.0 + d * 0.99, 10.0]), false),
            (json!([20.0, 15.0 - 3.2 * 0.985, 9.0]), false),
            (json!([20.0, 11.8, 10.0]), true),
            (json!([20.0 - d, 15.0 + d, 10.0]), true),
        ];
        for (at, circle) in picks {
            let mut s = plate(hole.clone());
            let mut p = json!({"family": "socket_head_cap_screw", "size": "M6", "length": 20, "at": at});
            if circle {
                p["circle"] = json!({"center": [20, 15, 10], "axis": [0, 0, 1], "radius": 3.2});
            }
            let f = run(&mut s, "parts.fit", p);
            assert_eq!(f["seat"], "plain", "{at} {f}");
            let o = &f["origin"];
            assert!(
                near(o[0].as_f64().unwrap_or(0.0), 20.0) && near(o[1].as_f64().unwrap_or(0.0), 15.0) && near(o[2].as_f64().unwrap_or(0.0), 10.0),
                "{at} {f}"
            );
        }
    }

    /// A hole in an imported mesh has no cylinder the kernel knows: its rim, picked, still puts the
    /// screw on the hole's axis (the rim is read from the facets), and the other entrance works.
    #[test]
    fn a_hole_in_a_mesh_centres_the_screw() {
        let dir = std::env::temp_dir().join(format!("nuclear-mesh-hole-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let stl = dir.join("plate.stl");
        let mut src = plate(json!({"position": [20, 15, 10], "diameter": 6.4}));
        run(&mut src, "file.export", json!({"path": stl.to_string_lossy()}));
        let mut s = Session::default();
        run(&mut s, "file.insert_mesh", json!({"path": stl.to_string_lossy()}));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(s.world_state().bodies.iter().any(|b| b.body.is_mesh()));
        let close = |a: &Value, b: f64| (a.as_f64().unwrap_or(f64::NAN) - b).abs() < 0.05;
        // The pick on a facet's edge at the rim, between two of the rim's points.
        let f = run(&mut s, "parts.fit", json!({"family": "socket_head_cap_screw", "size": "M6", "length": 20, "at": [23.19, 15.05, 10]}));
        assert!(close(&f["origin"][0], 20.0) && close(&f["origin"][1], 15.0) && close(&f["origin"][2], 10.0), "{f}");
        assert!(close(&f["z"][2], 1.0) && close(&f["hole_diameter"], 6.4), "{f}");
        // The round edge given: the same; the other entrance is the plate's bottom.
        let f = run(
            &mut s,
            "parts.fit",
            json!({"family": "socket_head_cap_screw", "size": "M6", "length": 20, "at": [23.2, 15, 10], "entrance": "other",
                   "circle": {"center": [20, 15, 10], "axis": [0, 0, -1], "radius": 3.2}}),
        );
        assert!(close(&f["origin"][0], 20.0) && close(&f["origin"][1], 15.0) && close(&f["origin"][2], 0.0) && close(&f["z"][2], -1.0), "{f}");
    }

    /// Flip turns the screw round on its seat; the axial offset lifts it off the seat; both are
    /// reported, and the default offset is zero.
    #[test]
    fn flip_and_offset_move_the_screw_along_its_axis() {
        let mut s = plate(json!({"position": [20, 15, 10], "diameter": 6.4}));
        let r = run(
            &mut s,
            "parts.insert",
            json!({"family": "socket_head_cap_screw", "size": "M6", "length": 20, "at": [23.2, 15, 10], "offset": "2 mm"}),
        );
        let (lo, hi) = bbox(&s, "SHCS M6x20");
        assert!(near(hi.z, 18.0) && near(lo.z, -8.0), "{lo:?} {hi:?}");
        assert!(near(r["placement"]["origin"][2].as_f64().unwrap_or(0.0), 12.0), "{r}");
        let mut s = plate(json!({"position": [20, 15, 10], "diameter": 6.4}));
        let r =
            run(&mut s, "parts.insert", json!({"family": "socket_head_cap_screw", "size": "M6", "length": 20, "at": [23.2, 15, 10], "flip": true}));
        assert!(near(r["placement"]["z"][2].as_f64().unwrap_or(0.0), -1.0), "{r}");
        assert!(ids(&r).contains(&"parts.fit.flipped".to_string()), "{r}");
        let (lo, hi) = bbox(&s, "SHCS M6x20");
        assert!(near(lo.z, 4.0) && near(hi.z, 30.0), "{lo:?} {hi:?}");
    }

    /// A countersunk screw in a countersink of its own size and angle sits flush; one of another
    /// angle is reported as an error, never silently accepted or reshaped.
    #[test]
    fn a_countersink_seats_a_matching_head_flush_and_reports_a_wrong_angle() {
        let csk =
            |angle: &str| json!({"position": [20, 15, 10], "diameter": 5.5, "type": "countersink", "cs_diameter": "10.4 mm", "cs_angle": angle});
        let screw = json!({"family": "countersunk_screw", "size": "M5", "length": 16, "drive": "slotted", "detail": "simple", "at": [25.2, 15, 10]});
        let mut s = plate(csk("90 deg"));
        let r = run(&mut s, "parts.insert", screw.clone());
        assert_eq!(r["placement"]["seat"], "countersink", "{r}");
        assert!(ids(&r).contains(&"parts.fit.flush".to_string()), "{r}");
        let (_, hi) = bbox(&s, "Countersunk");
        // The countersink is measured from the faceted model: flush to a tenth of a millimetre.
        assert!((hi.z - 10.0).abs() < 0.1, "{hi:?}");
        let mut s = plate(csk("120 deg"));
        let before = s.world_state().bodies.len();
        let r = run(&mut s, "parts.fit", screw);
        assert!(ids(&r).contains(&"parts.fit.angle".to_string()), "{r}");
        let angle = r["fit"].as_array().into_iter().flatten().find(|n| n["id"] == "parts.fit.angle").cloned().unwrap_or_default();
        assert_eq!(angle["level"], "error", "{r}");
        // parts.fit only looks: the design is unchanged.
        assert_eq!(s.world_state().bodies.len(), before);
        // A plain hole beside a countersink is still a plain hole.
        let mut s = plate(json!({"position": [12, 15, 10], "diameter": 6.4}));
        run(
            &mut s,
            "solid.hole",
            json!({"position": [24, 15, 10], "diameter": 5.5, "type": "countersink", "cs_diameter": "10.4 mm", "cs_angle": "90 deg"}),
        );
        let r = run(&mut s, "parts.fit", json!({"family": "socket_head_cap_screw", "size": "M6", "at": [15.2, 15, 10]}));
        assert_eq!(r["seat"], "plain", "{r}");
    }

    /// A counterbore seats a cap screw on its shoulder and checks the head's clearance.
    #[test]
    fn a_counterbore_seats_the_head_on_its_shoulder() {
        let mut s = plate(json!({"position": [20, 15, 10], "diameter": 6.6, "type": "counterbore", "cb_diameter": "11 mm", "cb_depth": "6.5 mm"}));
        let r = run(&mut s, "parts.insert", json!({"family": "socket_head_cap_screw", "size": "M6", "length": 20, "at": [25.5, 15, 10]}));
        assert_eq!(r["placement"]["seat"], "counterbore", "{r}");
        let (lo, hi) = bbox(&s, "SHCS M6x20");
        assert!(near(hi.z, 9.5) && near(lo.z, -16.5), "{lo:?} {hi:?}");
        assert!(ids(&r).contains(&"parts.fit.cb_ok".to_string()), "{r}");
    }

    /// Inserting is one undo step; redo puts the screw back where it was, and the placement and
    /// the drive and detail chosen survive a save.
    #[test]
    fn a_seated_screw_undoes_redoes_and_saves() {
        let mut s = plate(json!({"position": [20, 15, 10], "diameter": 6.4}));
        let comps = s.doc.components.len();
        run(
            &mut s,
            "parts.insert",
            json!({"family": "socket_head_cap_screw", "size": "M6", "length": 20, "at": [23.2, 15, 10], "drive": "hex_socket", "detail": "simple"}),
        );
        let placed = bbox(&s, "SHCS M6x20");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.doc.components.len(), comps);
        run(&mut s, "edit.redo", json!({}));
        assert_eq!(bbox(&s, "SHCS M6x20"), placed);
        let reopened = solidcraft_doc::Document::from_json(&s.doc.to_json()).unwrap();
        let part = reopened.parts.values().find(|p| p.family == "socket_head_cap_screw").cloned().unwrap();
        assert_eq!((part.drive.as_deref(), part.detail.as_deref()), (Some("hex_socket"), Some("simple")));
        let occ = reopened
            .occurrences
            .iter()
            .find(|o| reopened.components.iter().any(|c| c.id == o.component && c.name.starts_with("SHCS")))
            .map(|o| o.transform);
        let live = s
            .doc
            .occurrences
            .iter()
            .find(|o| s.doc.components.iter().any(|c| c.id == o.component && c.name.starts_with("SHCS")))
            .map(|o| o.transform);
        assert_eq!(occ, live);
    }

    /// Every drive a family offers builds (at the family's smallest size: every size with its
    /// default drive is built by `the_library_reports_the_default_length_of_every_size`), and the detail
    /// level never moves the part (placement is the same at each level).
    #[test]
    fn every_drive_and_detail_builds_and_places_alike() {
        let mut boxes = Vec::new();
        // (Modeled differs from Standard only in its thread, built after the part is placed by
        // the same seat; it is left out here for the time a modeled thread takes.)
        for detail in ["simple", "standard"] {
            let mut s = plate(json!({"position": [20, 15, 10], "diameter": 5.5}));
            run(
                &mut s,
                "parts.insert",
                json!({"family": "pan_head_screw", "size": "M5", "length": 12, "drive": "phillips", "detail": detail, "at": [22.75, 15, 10]}),
            );
            boxes.push(bbox(&s, "Pan"));
        }
        assert!(boxes.windows(2).all(|w| (w[0].0 - w[1].0).len() < 1e-6 && (w[0].1 - w[1].1).len() < 1e-6), "{boxes:?}");
        let lib = run(&mut Session::default(), "parts.library", json!({}));
        for f in lib["families"].as_array().into_iter().flatten() {
            let family = f["family"].as_str().unwrap_or_default();
            let Some(drives) = f["drives"].as_array() else { continue };
            for drive in drives.iter().filter_map(Value::as_str) {
                let l = run(&mut Session::default(), "parts.library", json!({"family": family}));
                let sizes: Vec<&str> = l["sizes"].as_array().into_iter().flatten().filter_map(|x| x["size"].as_str()).collect();
                if let Some(size) = sizes.first() {
                    let mut s = Session::default();
                    if let Err(e) = s.execute("parts.insert", &json!({"family": family, "size": size, "drive": drive})) {
                        panic!("{family} {size} {drive}: {e}");
                    }
                }
            }
        }
    }
}

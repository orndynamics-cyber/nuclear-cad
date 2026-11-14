//! The tool matrix: each modelling tool run across the situations a user meets, the way a Fusion
//! user would try them (docs/nuclear/tool-study.md): Extrude from every kind of sketch profile, on
//! every plane and on a body's face, with every extent (one side, the other side, symmetric, two
//! distances, a negative distance, a start offset, a taper, to a face, through all) and every
//! operation (new body, join, cut, intersect); Revolve full and partial, both ways, symmetric,
//! about world, sketch and drawn axes, solid and hollow profiles, cut and join; Fillet, Chamfer,
//! Shell, Press Pull/Offset Face, Draft (rotate a face), Sweep, Loft, Combine, Move and Measure;
//! and the cases that must be refused cleanly (a zero distance, a profile across the axis, a
//! radius too large, a shell thicker than the part).
//!
//! Every case checks what a user would: the command does what it says or is refused with a
//! message (never a panic), each body is one closed, valid solid, the volume matches its analytic
//! value (or moves the right way), Undo brings the volume before back, Redo the one after, and
//! the design saved and opened again rebuilds to the same volume. The whole matrix runs
//! `ROUNDS` times and every round must give the same numbers: a tool that works "most of the
//! time" fails here.
//!
//! Ratchet: cases that fail today are listed in `tests/tool_matrix/known_failures.txt`, each with
//! the reason. A listed case that passes fails the test (take it off the list), and so does an
//! unlisted one that fails. `TOOL_MATRIX_BLESS=1 cargo test -p solidcraft-engine tool_matrix`
//! rewrites the list.

use std::f64::consts::PI;
use std::panic::{AssertUnwindSafe, catch_unwind};

use serde_json::{Value, json};
use solidcraft_geom::Vec3;

use crate::Session;

const KNOWN_FAILURES: &str = include_str!("../../../tests/tool_matrix/known_failures.txt");

/// How many times the whole matrix runs; every round must agree with the first.
const ROUNDS: usize = 3;

/// What the tool must do.
#[derive(Clone, Copy, Debug)]
enum Expect {
    /// Succeed with this total volume (mm³) afterwards.
    Volume(f64),
    /// Succeed and change the total volume by this much.
    Delta(f64),
    /// Succeed with more volume than before.
    Grow,
    /// Succeed with less volume than before.
    Shrink,
    /// Succeed with this many bodies and this total volume.
    Bodies(usize, f64),
    /// Be refused with a message, leaving the design as it was.
    Refused,
    /// Either; but never a panic, and never an invalid body.
    Either,
}

struct Case {
    name: String,
    setup: Vec<(&'static str, Value)>,
    tool: (&'static str, Value),
    expect: Expect,
    /// Points that must be inside material afterwards, and points that must not.
    solid: Vec<[f64; 3]>,
    empty: Vec<[f64; 3]>,
}

fn case(name: impl Into<String>, setup: Vec<(&'static str, Value)>, tool: (&'static str, Value), expect: Expect) -> Case {
    Case { name: name.into(), setup, tool, expect, solid: Vec::new(), empty: Vec::new() }
}

impl Case {
    fn solid_at(mut self, points: &[[f64; 3]]) -> Case {
        self.solid.extend_from_slice(points);
        self
    }
    fn empty_at(mut self, points: &[[f64; 3]]) -> Case {
        self.empty.extend_from_slice(points);
        self
    }
}

fn run(s: &mut Session, id: &str, p: &Value) -> Result<Value, String> {
    match catch_unwind(AssertUnwindSafe(|| s.execute(id, p))) {
        Ok(r) => r.map_err(|e| e.to_string()),
        Err(_) => Err(format!("PANIC in {id} {p}")),
    }
}

fn volume(s: &mut Session) -> Result<f64, String> {
    if s.model.state().bodies.is_empty() {
        return Ok(0.0);
    }
    let m = run(s, "inspect.measure", &json!({}))?;
    m["total"]["volume_mm3"].as_f64().ok_or_else(|| format!("no volume in {m}"))
}

fn bodies(s: &Session) -> usize {
    s.model.state().bodies.len()
}

fn invalid_bodies(s: &Session) -> Vec<String> {
    let st = s.model.state();
    st.bodies
        .iter()
        .filter_map(|b| {
            let problems = b.body.validity();
            (!problems.is_empty()).then(|| format!("{}: {problems:?}", b.name))
        })
        .collect()
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-3 * b.abs().max(1.0)
}

/// A sketch's profile drawn by one command (in the sketch's own coordinates) and its area.
struct Profile {
    name: &'static str,
    commands: Vec<(&'static str, Value)>,
    area: f64,
}

fn profiles() -> Vec<Profile> {
    let hex_in = 1.5 * 3f64.sqrt() * 25.0;
    let hex_out = 2.0 * 3f64.sqrt() * 25.0;
    vec![
        Profile { name: "rectangle 2-point", commands: vec![("sketch.rectangle.two_point", json!({"p0": [-10, -5], "p1": [10, 5]}))], area: 200.0 },
        Profile { name: "rectangle center", commands: vec![("sketch.rectangle.center", json!({"center": [0, 0], "corner": [10, 5]}))], area: 200.0 },
        Profile {
            name: "rectangle 3-point",
            commands: vec![("sketch.rectangle.three_point", json!({"p0": [-10, -5], "p1": [10, -5], "p2": [10, 5]}))],
            area: 200.0,
        },
        Profile {
            name: "rounded rectangle",
            commands: vec![("sketch.rectangle.rounded", json!({"p0": [-10, -5], "p1": [10, 5], "radius": 2}))],
            area: 200.0 - (4.0 - PI) * 4.0,
        },
        Profile { name: "circle center", commands: vec![("sketch.circle.center", json!({"center": [0, 0], "radius": 5}))], area: PI * 25.0 },
        Profile { name: "circle 2-point", commands: vec![("sketch.circle.two_point", json!({"p0": [-5, 0], "p1": [5, 0]}))], area: PI * 25.0 },
        Profile {
            name: "circle 3-point",
            commands: vec![("sketch.circle.three_point", json!({"p0": [5, 0], "p1": [0, 5], "p2": [-5, 0]}))],
            area: PI * 25.0,
        },
        Profile {
            name: "inscribed hexagon",
            commands: vec![("sketch.polygon.inscribed", json!({"center": [0, 0], "radius": 5, "sides": 6}))],
            area: hex_in,
        },
        Profile {
            name: "circumscribed hexagon",
            commands: vec![("sketch.polygon.circumscribed", json!({"center": [0, 0], "radius": 5, "sides": 6}))],
            area: hex_out,
        },
        Profile { name: "edge square", commands: vec![("sketch.polygon.edge", json!({"p0": [-5, -5], "p1": [5, -5], "sides": 4}))], area: 100.0 },
        Profile {
            name: "ellipse",
            commands: vec![("sketch.ellipse", json!({"center": [0, 0], "major": [10, 0], "minor_radius": 4}))],
            area: PI * 40.0,
        },
        Profile {
            name: "slot center to center",
            commands: vec![("sketch.slot.center_to_center", json!({"p0": [-10, 0], "p1": [10, 0], "width": 6}))],
            area: 20.0 * 6.0 + PI * 9.0,
        },
        Profile {
            name: "slot overall",
            commands: vec![("sketch.slot.overall", json!({"p0": [-10, 0], "p1": [10, 0], "width": 6}))],
            area: 14.0 * 6.0 + PI * 9.0,
        },
        Profile {
            name: "triangle polyline",
            commands: vec![("sketch.line", json!({"points": [[-10, -5], [10, -5], [0, 10]], "closed": true}))],
            area: 150.0,
        },
        Profile {
            name: "D shape (line and arc)",
            commands: vec![
                ("sketch.line", json!({"points": [[-5, 0], [5, 0]]})),
                ("sketch.arc.three_point", json!({"start": [5, 0], "end": [-5, 0], "through": [0, 5]})),
            ],
            area: PI * 25.0 / 2.0,
        },
        Profile {
            name: "ring (circle in circle)",
            commands: vec![
                ("sketch.circle.center", json!({"center": [0, 0], "radius": 8})),
                ("sketch.circle.center", json!({"center": [0, 0], "radius": 3})),
            ],
            area: PI * (64.0 - 9.0),
        },
        Profile {
            name: "plate with two holes",
            commands: vec![
                ("sketch.rectangle.center", json!({"center": [0, 0], "corner": [15, 8]})),
                ("sketch.circle.center", json!({"center": [-8, 0], "radius": 2})),
                ("sketch.circle.center", json!({"center": [8, 0], "radius": 2})),
            ],
            area: 30.0 * 16.0 - 2.0 * PI * 4.0,
        },
        Profile {
            name: "two separate rectangles",
            commands: vec![
                ("sketch.rectangle.two_point", json!({"p0": [-12, -3], "p1": [-4, 3]})),
                ("sketch.rectangle.two_point", json!({"p0": [4, -3], "p1": [12, 3]})),
            ],
            area: 96.0,
        },
        Profile {
            name: "closed fit-point spline",
            commands: vec![("sketch.spline.fit_point", json!({"points": [[-6, 0], [0, 6], [6, 0], [0, -6], [-6, 0]]}))],
            area: f64::NAN,
        },
    ]
}

fn sketch_on(plane: Value, commands: &[(&'static str, Value)]) -> Vec<(&'static str, Value)> {
    let mut out = vec![("sketch.create", json!({"plane": plane}))];
    out.extend(commands.iter().cloned());
    out.push(("sketch.finish", json!({})));
    out
}

fn with(mut a: Vec<(&'static str, Value)>, b: Vec<(&'static str, Value)>) -> Vec<(&'static str, Value)> {
    a.extend(b);
    a
}

/// A 40 × 40 × 20 block centred on the Z axis, standing on XY.
fn block() -> Vec<(&'static str, Value)> {
    vec![("solid.box", json!({"corner": [-20, -20, 0], "length": 40, "width": 40, "height": 20, "body_name": "Block"}))]
}

/// A 20 mm cube at the origin.
fn cube() -> Vec<(&'static str, Value)> {
    vec![("solid.box", json!({"corner": [0, 0, 0], "length": 20, "width": 20, "height": 20, "body_name": "Cube"}))]
}

const BLOCK: f64 = 40.0 * 40.0 * 20.0;
const CUBE: f64 = 8000.0;

/// A 20 × 10 rectangle extruded 10 mm with a taper of `deg` degrees (positive: outward).
fn tapered(deg: f64) -> f64 {
    let t = deg.to_radians().tan();
    2000.0 + 3000.0 * t + 4000.0 * t * t / 3.0
}

fn extrude_cases() -> Vec<Case> {
    let mut out = Vec::new();
    // Every profile kind, on every principal plane.
    for p in profiles() {
        for plane in ["XY", "XZ", "YZ"] {
            let expect = if p.area.is_nan() { Expect::Grow } else { Expect::Volume(p.area * 10.0) };
            out.push(case(
                format!("extrude/{}/{plane}", p.name),
                sketch_on(json!(plane), &p.commands),
                ("solid.extrude", json!({"distance": 10})),
                expect,
            ));
        }
    }
    // Every extent, from a 20 × 10 rectangle on XY (200 mm²).
    let rect = || sketch_on(json!("XY"), &[("sketch.rectangle.center", json!({"center": [0, 0], "corner": [10, 5]}))]);
    let extents: Vec<(&str, Value, Expect, Vec<[f64; 3]>, Vec<[f64; 3]>)> = vec![
        ("one side", json!({"distance": 10}), Expect::Volume(2000.0), vec![[0.0, 0.0, 9.0]], vec![[0.0, 0.0, -1.0]]),
        ("other side", json!({"distance": 10, "direction": "negative"}), Expect::Volume(2000.0), vec![[0.0, 0.0, -9.0]], vec![[0.0, 0.0, 1.0]]),
        ("negative distance", json!({"distance": -10}), Expect::Volume(2000.0), vec![[0.0, 0.0, -9.0]], vec![[0.0, 0.0, 1.0]]),
        ("distance with units", json!({"distance": "1 cm"}), Expect::Volume(2000.0), vec![[0.0, 0.0, 9.0]], vec![]),
        ("expression", json!({"distance": "4 mm * 2 + 2 mm"}), Expect::Volume(2000.0), vec![[0.0, 0.0, 9.0]], vec![]),
        (
            "symmetric",
            json!({"distance": 10, "direction": "symmetric"}),
            Expect::Volume(2000.0),
            vec![[0.0, 0.0, 4.5], [0.0, 0.0, -4.5]],
            vec![[0.0, 0.0, 5.5], [0.0, 0.0, -5.5]],
        ),
        (
            "two distances",
            json!({"distance": 10, "distance2": 4}),
            Expect::Volume(2800.0),
            vec![[0.0, 0.0, 9.0], [0.0, 0.0, -3.5]],
            vec![[0.0, 0.0, -4.5]],
        ),
        (
            "start offset",
            json!({"distance": 10, "start_offset": 5}),
            Expect::Volume(2000.0),
            vec![[0.0, 0.0, 14.0]],
            vec![[0.0, 0.0, 4.0], [0.0, 0.0, 16.0]],
        ),
        // As in Fusion: a positive taper widens the profile as it goes, a negative one narrows it.
        // Volume of a 20 × 10 rectangle offset by z·tan(a) at height z, over 10 mm.
        ("taper outward", json!({"distance": 10, "taper": "5 deg"}), Expect::Volume(tapered(5.0)), vec![[0.0, 0.0, 9.0]], vec![]),
        ("taper inward", json!({"distance": 10, "taper": "-5 deg"}), Expect::Volume(tapered(-5.0)), vec![[0.0, 0.0, 9.0]], vec![]),
        ("thin wall", json!({"distance": 10, "thin": true, "thickness": 1}), Expect::Grow, vec![], vec![[0.0, 0.0, 5.0]]),
        ("zero distance", json!({"distance": 0}), Expect::Refused, vec![], vec![]),
        ("tiny distance", json!({"distance": 0.001}), Expect::Volume(0.2), vec![], vec![]),
        ("huge distance", json!({"distance": 100_000}), Expect::Volume(2.0e7), vec![], vec![]),
        ("not a length", json!({"distance": "10 deg"}), Expect::Refused, vec![], vec![]),
        ("nonsense", json!({"distance": "banana"}), Expect::Refused, vec![], vec![]),
    ];
    for (name, params, expect, solid, empty) in extents {
        out.push(case(format!("extrude/extent/{name}"), rect(), ("solid.extrude", params), expect).solid_at(&solid).empty_at(&empty));
    }
    // Operations against a 40 × 40 × 20 block, from a sketch on its top face and on offset planes.
    let top = |cmds: &[(&'static str, Value)]| with(block(), sketch_on(json!({"face": [0, 0, 20]}), cmds));
    let circle = [("sketch.circle.center", json!({"center": [0, 0], "radius": 5}))];
    let disc = PI * 25.0;
    out.push(
        case(
            "extrude/op/join on top face",
            top(&circle),
            ("solid.extrude", json!({"distance": 10, "operation": "join"})),
            Expect::Bodies(1, BLOCK + disc * 10.0),
        )
        .solid_at(&[[0.0, 0.0, 25.0]]),
    );
    out.push(case(
        "extrude/op/auto joins outward",
        top(&circle),
        ("solid.extrude", json!({"distance": 10, "operation": "auto"})),
        Expect::Delta(disc * 10.0),
    ));
    out.push(case(
        "extrude/op/auto cuts inward",
        top(&circle),
        ("solid.extrude", json!({"distance": -5, "operation": "auto"})),
        Expect::Delta(-disc * 5.0),
    ));
    out.push(case(
        "extrude/op/new component",
        top(&circle),
        ("solid.extrude", json!({"distance": 10, "operation": "new_component", "component_name": "Pin"})),
        Expect::Bodies(2, BLOCK + disc * 10.0),
    ));
    out.push(case(
        "extrude/op/new body on face",
        top(&circle),
        ("solid.extrude", json!({"distance": 10, "operation": "new"})),
        Expect::Bodies(2, BLOCK + disc * 10.0),
    ));
    out.push(
        case("extrude/op/cut blind", top(&circle), ("solid.extrude", json!({"distance": -5, "operation": "cut"})), Expect::Delta(-disc * 5.0))
            .empty_at(&[[0.0, 0.0, 16.0]])
            .solid_at(&[[0.0, 0.0, 14.0]]),
    );
    out.push(case(
        "extrude/op/cut flipped direction",
        top(&circle),
        ("solid.extrude", json!({"distance": 5, "direction": "negative", "operation": "cut"})),
        Expect::Delta(-disc * 5.0),
    ));
    out.push(
        case(
            "extrude/op/cut through all",
            top(&circle),
            ("solid.extrude", json!({"through_all": true, "direction": "negative", "operation": "cut"})),
            Expect::Delta(-disc * 20.0),
        )
        .empty_at(&[[0.0, 0.0, 1.0]]),
    );
    out.push(case(
        "extrude/op/cut through all symmetric",
        top(&circle),
        ("solid.extrude", json!({"through_all": true, "direction": "symmetric", "operation": "cut"})),
        Expect::Delta(-disc * 20.0),
    ));
    out.push(case(
        "extrude/op/cut to bottom face",
        top(&circle),
        ("solid.extrude", json!({"to": [10, 10, 0], "operation": "cut"})),
        Expect::Delta(-disc * 20.0),
    ));
    out.push(case(
        "extrude/op/cut deeper than the part",
        top(&circle),
        ("solid.extrude", json!({"distance": -50, "operation": "cut"})),
        Expect::Delta(-disc * 20.0),
    ));
    out.push(case("extrude/op/cut that misses", top(&circle), ("solid.extrude", json!({"distance": 5, "operation": "cut"})), Expect::Either));
    out.push(case(
        "extrude/op/intersect",
        with(block(), sketch_on(json!("XY"), &[("sketch.rectangle.center", json!({"center": [20, 20], "corner": [30, 30]}))])),
        ("solid.extrude", json!({"distance": 30, "operation": "intersect"})),
        Expect::Volume(10.0 * 10.0 * 20.0),
    ));
    out.push(case(
        "extrude/op/join across a gap makes one body",
        with(
            with(
                block(),
                vec![(
                    "solid.box",
                    json!({"corner": [30, -20, 0], "length": 10, "width": 40, "height": 20, "operation": "new_body", "body_name": "Far"}),
                )],
            ),
            sketch_on(json!({"face": [0, 0, 20]}), &[("sketch.rectangle.two_point", json!({"p0": [10, -5], "p1": [35, 5]}))]),
        ),
        ("solid.extrude", json!({"distance": 5, "operation": "join", "targets": ["Block", "Far"]})),
        Expect::Bodies(1, BLOCK + 8000.0 + 25.0 * 10.0 * 5.0),
    ));
    out.push(case(
        "extrude/op/face of a body (press-pull style)",
        block(),
        ("solid.extrude", json!({"face": [0, 0, 20], "distance": 5, "operation": "join"})),
        Expect::Volume(BLOCK + 1600.0 * 5.0),
    ));
    out.push(case(
        "extrude/op/side face of a body",
        block(),
        ("solid.extrude", json!({"face": [20, 0, 10], "distance": 5, "operation": "join"})),
        Expect::Volume(BLOCK + 800.0 * 5.0),
    ));
    out.push(case(
        "extrude/op/offset plane to a face",
        with(block(), sketch_on(json!({"origin": [0, 0, 50], "x_dir": [1, 0, 0], "y_dir": [0, 1, 0]}), &circle)),
        ("solid.extrude", json!({"to": [10, 10, 20], "operation": "join"})),
        Expect::Bodies(1, BLOCK + disc * 30.0),
    ));
    // Open and degenerate sketches: refused (or made thin), never a crash.
    let open = sketch_on(json!("XY"), &[("sketch.line", json!({"points": [[0, 0], [10, 0], [10, 10]]}))]);
    out.push(case("extrude/open profile", open.clone(), ("solid.extrude", json!({"distance": 10})), Expect::Refused));
    out.push(case("extrude/open profile thin", open, ("solid.extrude", json!({"distance": 10, "thin": true, "thickness": 1})), Expect::Grow));
    out.push(case(
        "extrude/bow-tie (self-crossing)",
        sketch_on(json!("XY"), &[("sketch.line", json!({"points": [[0, 0], [10, 10], [10, 0], [0, 10]], "closed": true}))]),
        ("solid.extrude", json!({"distance": 10})),
        Expect::Either,
    ));
    out.push(case("extrude/empty sketch", sketch_on(json!("XY"), &[]), ("solid.extrude", json!({"distance": 10})), Expect::Refused));
    out.push(case("extrude/no sketch at all", vec![], ("solid.extrude", json!({"distance": 10})), Expect::Refused));
    out
}

fn revolve_cases() -> Vec<Case> {
    let mut out = Vec::new();
    // A 10 × 10 section 10 mm off the Z axis, on XZ: a washer π(20² − 10²)·10 when turned once.
    let section = || sketch_on(json!("XZ"), &[("sketch.rectangle.two_point", json!({"p0": [10, 0], "p1": [20, 10]}))]);
    let full = PI * (400.0 - 100.0) * 10.0;
    let angles: Vec<(&str, Value, f64)> = vec![
        ("full turn", json!({"axis": "Z"}), full),
        ("360 deg written", json!({"axis": "Z", "angle": "360 deg"}), full),
        ("half turn", json!({"axis": "Z", "angle": "180 deg"}), full / 2.0),
        ("quarter turn", json!({"axis": "Z", "angle": "90 deg"}), full / 4.0),
        ("three quarters", json!({"axis": "Z", "angle": "270 deg"}), full * 0.75),
        ("small angle", json!({"axis": "Z", "angle": "1 deg"}), full / 360.0),
        ("negative angle", json!({"axis": "Z", "angle": "-90 deg"}), full / 4.0),
        ("symmetric", json!({"axis": "Z", "angle": "90 deg", "direction": "symmetric"}), full / 4.0),
        ("two angles", json!({"axis": "Z", "angle": "90 deg", "angle2": "45 deg"}), full * 135.0 / 360.0),
        ("radians", json!({"axis": "Z", "angle": "3.14159265358979 rad"}), full / 2.0),
        ("about the sketch's y axis", json!({"axis": "y"}), full),
        ("about a world axis object", json!({"axis": {"type": "world", "axis": "Z"}}), full),
        ("about an origin and direction", json!({"axis": {"origin": [0, 0, 0], "dir": [0, 0, 1]}}), full),
    ];
    for (name, params, v) in angles {
        out.push(case(format!("revolve/{name}"), section(), ("solid.revolve", params), Expect::Volume(v)));
    }
    out.push(case(
        "revolve/profile touching the axis (solid cylinder)",
        sketch_on(json!("XZ"), &[("sketch.rectangle.two_point", json!({"p0": [0, 0], "p1": [10, 10]}))]),
        ("solid.revolve", json!({"axis": "Z"})),
        Expect::Volume(PI * 100.0 * 10.0),
    ));
    out.push(case(
        "revolve/circle (torus)",
        sketch_on(json!("XZ"), &[("sketch.circle.center", json!({"center": [15, 0], "radius": 5}))]),
        ("solid.revolve", json!({"axis": "Z"})),
        Expect::Volume(2.0 * PI * PI * 15.0 * 25.0),
    ));
    out.push(case(
        "revolve/half disc touching the axis (sphere)",
        sketch_on(
            json!("XZ"),
            &[
                ("sketch.line", json!({"points": [[0, -10], [0, 10]]})),
                ("sketch.arc.three_point", json!({"start": [0, 10], "end": [0, -10], "through": [10, 0]})),
            ],
        ),
        ("solid.revolve", json!({"axis": "Z"})),
        Expect::Volume(4.0 / 3.0 * PI * 1000.0),
    ));
    out.push(case(
        "revolve/triangle (cone)",
        sketch_on(json!("XZ"), &[("sketch.line", json!({"points": [[0, 0], [10, 0], [0, 20]], "closed": true}))]),
        ("solid.revolve", json!({"axis": "Z"})),
        Expect::Volume(PI * 100.0 * 20.0 / 3.0),
    ));
    out.push(case(
        "revolve/about a drawn line",
        sketch_on(
            json!("XY"),
            &[
                ("sketch.line", json!({"points": [[0, -20], [0, 20]], "ids": ["axis"]})),
                ("sketch.rectangle.two_point", json!({"p0": [10, 0], "p1": [20, 10]})),
            ],
        ),
        ("solid.revolve", json!({"axis": "axis", "profiles": [{"point": [15, 5]}]})),
        Expect::Volume(full),
    ));
    out.push(case(
        "revolve/about world X",
        sketch_on(json!("XY"), &[("sketch.rectangle.two_point", json!({"p0": [0, 10], "p1": [10, 20]}))]),
        ("solid.revolve", json!({"axis": "X"})),
        Expect::Volume(full),
    ));
    out.push(case(
        "revolve/cut a groove in a cylinder",
        with(
            vec![("solid.cylinder", json!({"center": [0, 0, 0], "radius": 20, "height": 40}))],
            // On XZ the sketch's y runs along world −Z, as in Fusion.
            sketch_on(json!("XZ"), &[("sketch.rectangle.two_point", json!({"p0": [18, -10], "p1": [22, -15]}))]),
        ),
        ("solid.revolve", json!({"axis": "Z", "operation": "cut"})),
        Expect::Delta(-PI * (400.0 - 324.0) * 5.0),
    ));
    out.push(case(
        "revolve/join a flange to a cylinder",
        with(
            vec![("solid.cylinder", json!({"center": [0, 0, 0], "radius": 10, "height": 40}))],
            sketch_on(json!("XZ"), &[("sketch.rectangle.two_point", json!({"p0": [5, 0], "p1": [20, -5]}))]),
        ),
        ("solid.revolve", json!({"axis": "Z", "operation": "join"})),
        Expect::Bodies(1, PI * 100.0 * 40.0 + PI * (400.0 - 100.0) * 5.0),
    ));
    out.push(case(
        "revolve/profile across the axis",
        sketch_on(json!("XZ"), &[("sketch.rectangle.two_point", json!({"p0": [-5, 0], "p1": [5, 10]}))]),
        ("solid.revolve", json!({"axis": "Z"})),
        Expect::Either,
    ));
    out.push(case(
        "revolve/new component",
        section(),
        ("solid.revolve", json!({"axis": "Z", "operation": "new_component"})),
        Expect::Bodies(1, full),
    ));
    out.push(case("revolve/zero angle", section(), ("solid.revolve", json!({"axis": "Z", "angle": "0 deg"})), Expect::Refused));
    out.push(case("revolve/more than a turn", section(), ("solid.revolve", json!({"axis": "Z", "angle": "720 deg"})), Expect::Either));
    out.push(case("revolve/angle that is a length", section(), ("solid.revolve", json!({"axis": "Z", "angle": "10 mm"})), Expect::Refused));
    out.push(case("revolve/axis in the profile's plane normal", section(), ("solid.revolve", json!({"axis": "Y"})), Expect::Either));
    out.push(case(
        "revolve/open profile",
        sketch_on(json!("XZ"), &[("sketch.line", json!({"points": [[10, 0], [20, 0], [20, 10]]}))]),
        ("solid.revolve", json!({"axis": "Z"})),
        Expect::Refused,
    ));
    out
}

fn modify_cases() -> Vec<Case> {
    let mut out = Vec::new();
    let edge = (1.0 - PI / 4.0) * 4.0 * 20.0; // one 20 mm edge, radius 2
    // Fillet.
    out.push(case("fillet/one edge", cube(), ("solid.fillet", json!({"edges": [[10, 0, 20]], "radius": 2})), Expect::Volume(CUBE - edge)));
    out.push(case(
        "fillet/four vertical edges",
        cube(),
        ("solid.fillet", json!({"edges": [[0, 0, 10], [20, 0, 10], [20, 20, 10], [0, 20, 10]], "radius": 2})),
        Expect::Volume(CUBE - 4.0 * edge),
    ));
    let all: Vec<[f64; 3]> = vec![
        [10.0, 0.0, 0.0],
        [10.0, 20.0, 0.0],
        [0.0, 10.0, 0.0],
        [20.0, 10.0, 0.0],
        [10.0, 0.0, 20.0],
        [10.0, 20.0, 20.0],
        [0.0, 10.0, 20.0],
        [20.0, 10.0, 20.0],
        [0.0, 0.0, 10.0],
        [20.0, 0.0, 10.0],
        [20.0, 20.0, 10.0],
        [0.0, 20.0, 10.0],
    ];
    out.push(case("fillet/all twelve edges", cube(), ("solid.fillet", json!({"edges": all, "radius": 2})), Expect::Shrink));
    out.push(case(
        "fillet/expression radius",
        cube(),
        ("solid.fillet", json!({"edges": [[10, 0, 20]], "radius": "1 mm * 2"})),
        Expect::Volume(CUBE - edge),
    ));
    out.push(case(
        "fillet/cylinder rim",
        vec![("solid.cylinder", json!({"center": [0, 0, 0], "radius": 10, "height": 20}))],
        ("solid.fillet", json!({"edges": [[10, 0, 20]], "radius": 2})),
        Expect::Shrink,
    ));
    out.push(case(
        "fillet/inside corner of an L",
        vec![
            ("solid.box", json!({"corner": [0, 0, 0], "length": 30, "width": 20, "height": 10})),
            ("solid.box", json!({"corner": [0, 0, 10], "length": 10, "width": 20, "height": 20, "operation": "join"})),
        ],
        ("solid.fillet", json!({"edges": [[10, 10, 10]], "radius": 3})),
        Expect::Delta((1.0 - PI / 4.0) * 9.0 * 20.0),
    ));
    out.push(case(
        "fillet/boss on a plate (plane meets cylinder)",
        vec![
            ("solid.box", json!({"corner": [-20, -20, 0], "length": 40, "width": 40, "height": 5})),
            ("solid.cylinder", json!({"center": [0, 0, 5], "radius": 5, "height": 10, "operation": "join"})),
        ],
        ("solid.fillet", json!({"edges": [[5, 0, 5]], "radius": 1})),
        Expect::Grow,
    ));
    out.push(case("fillet/chord length", cube(), ("solid.fillet", json!({"edges": [[10, 0, 20]], "radius": 2, "type": "chord"})), Expect::Shrink));
    out.push(case("fillet/curvature (G2)", cube(), ("solid.fillet", json!({"edges": [[10, 0, 20]], "radius": 2, "type": "g2"})), Expect::Shrink));
    out.push(case(
        "fillet/variable radius",
        cube(),
        ("solid.fillet", json!({"edges": [[10, 0, 20]], "radius": 1, "type": "variable", "radius2": 3, "start": [0, 0, 20]})),
        Expect::Shrink,
    ));
    out.push(case("fillet/radius too large", cube(), ("solid.fillet", json!({"edges": [[10, 0, 20]], "radius": 25})), Expect::Refused));
    out.push(case("fillet/zero radius", cube(), ("solid.fillet", json!({"edges": [[10, 0, 20]], "radius": 0})), Expect::Refused));
    out.push(case("fillet/negative radius", cube(), ("solid.fillet", json!({"edges": [[10, 0, 20]], "radius": -2})), Expect::Refused));
    out.push(case("fillet/no edge there", cube(), ("solid.fillet", json!({"edges": [[100, 100, 100]], "radius": 2})), Expect::Refused));
    // Chamfer.
    out.push(case("chamfer/one edge", cube(), ("solid.chamfer", json!({"edges": [[10, 0, 20]], "distance": 2})), Expect::Volume(CUBE - 2.0 * 20.0)));
    out.push(case(
        "chamfer/two distances",
        cube(),
        ("solid.chamfer", json!({"edges": [[10, 0, 20]], "distance": 2, "distance2": 4})),
        Expect::Volume(CUBE - 4.0 * 20.0),
    ));
    out.push(case(
        "chamfer/distance and angle",
        cube(),
        ("solid.chamfer", json!({"edges": [[10, 0, 20]], "distance": 2, "angle": "45 deg"})),
        Expect::Volume(CUBE - 2.0 * 20.0),
    ));
    out.push(case("chamfer/too large", cube(), ("solid.chamfer", json!({"edges": [[10, 0, 20]], "distance": 25})), Expect::Refused));
    // Shell.
    out.push(case(
        "shell/open top",
        cube(),
        ("solid.shell", json!({"faces": [[10, 10, 20]], "thickness": 2})),
        Expect::Volume(CUBE - 16.0 * 16.0 * 18.0),
    ));
    out.push(case(
        "shell/two faces open",
        cube(),
        ("solid.shell", json!({"faces": [[10, 10, 20], [10, 10, 0]], "thickness": 2})),
        Expect::Volume(CUBE - 16.0 * 16.0 * 20.0),
    ));
    out.push(case(
        "shell/hollow (no face open)",
        cube(),
        ("solid.shell", json!({"body": "Cube", "thickness": 2})),
        Expect::Volume(CUBE - 16.0 * 16.0 * 16.0),
    ));
    out.push(case(
        "shell/hollow outside",
        cube(),
        ("solid.shell", json!({"body": "Cube", "faces": [], "thickness": 2, "direction": "outside"})),
        Expect::Volume(24.0f64.powi(3) - CUBE),
    ));
    out.push(case("shell/no face and no body", cube(), ("solid.shell", json!({"thickness": 2})), Expect::Refused));
    out.push(case(
        "shell/cylinder open top",
        vec![("solid.cylinder", json!({"center": [0, 0, 0], "radius": 10, "height": 20}))],
        ("solid.shell", json!({"faces": [[0, 0, 20]], "thickness": 1})),
        Expect::Volume(PI * 100.0 * 20.0 - PI * 81.0 * 19.0),
    ));
    out.push(case(
        "shell/revolved vase",
        sketch_on(json!("XZ"), &[("sketch.line", json!({"points": [[0, 0], [15, 0], [10, 30], [0, 30]], "closed": true}))])
            .into_iter()
            .chain([("solid.revolve", json!({"axis": "Z"}))])
            .collect(),
        ("solid.shell", json!({"faces": [[0, 0, -30]], "thickness": 1})),
        Expect::Shrink,
    ));
    out.push(case(
        "shell/outside",
        cube(),
        ("solid.shell", json!({"faces": [[10, 10, 20]], "thickness": 2, "direction": "outside"})),
        Expect::Shrink,
    ));
    out.push(case(
        "shell/both sides",
        cube(),
        ("solid.shell", json!({"faces": [[10, 10, 20]], "thickness": 2, "direction": "both"})),
        Expect::Either,
    ));
    out.push(case("shell/thicker than the part", cube(), ("solid.shell", json!({"faces": [[10, 10, 20]], "thickness": 15})), Expect::Refused));
    out.push(case("shell/zero thickness", cube(), ("solid.shell", json!({"faces": [[10, 10, 20]], "thickness": 0})), Expect::Refused));
    // Press Pull and Offset Face (M on a face: move along the normal).
    out.push(case(
        "press pull/face out",
        cube(),
        ("solid.press_pull", json!({"face": [10, 10, 20], "distance": 5})),
        Expect::Volume(CUBE + 400.0 * 5.0),
    ));
    out.push(case(
        "press pull/face in",
        cube(),
        ("solid.press_pull", json!({"face": [10, 10, 20], "distance": -5})),
        Expect::Volume(CUBE - 400.0 * 5.0),
    ));
    out.push(case(
        "offset face/out",
        cube(),
        ("solid.offset_face", json!({"faces": [[10, 10, 20]], "distance": 3})),
        Expect::Volume(CUBE + 400.0 * 3.0),
    ));
    out.push(case(
        "offset face/in",
        cube(),
        ("solid.offset_face", json!({"faces": [[20, 10, 10]], "distance": -3})),
        Expect::Volume(CUBE - 400.0 * 3.0),
    ));
    out.push(case("offset face/through the part", cube(), ("solid.offset_face", json!({"faces": [[10, 10, 20]], "distance": -25})), Expect::Refused));
    // Draft (M on a face: rotate about an edge).
    out.push(case(
        "draft/side face 5 deg",
        cube(),
        ("solid.draft", json!({"faces": [[20, 10, 10]], "angle": "5 deg", "neutral": "XY"})),
        Expect::Either,
    ));
    // Move bodies.
    out.push(
        case("move/translate", cube(), ("solid.move", json!({"bodies": ["Cube"], "translate": [100, 0, 0]})), Expect::Volume(CUBE))
            .solid_at(&[[110.0, 10.0, 10.0]])
            .empty_at(&[[10.0, 10.0, 10.0]]),
    );
    out.push(
        case("move/rotate", cube(), ("solid.move", json!({"bodies": ["Cube"], "axis": "Z", "angle": "90 deg"})), Expect::Volume(CUBE))
            .solid_at(&[[-10.0, 10.0, 10.0]]),
    );
    // Combine.
    let two = || {
        vec![
            ("solid.box", json!({"corner": [0, 0, 0], "length": 20, "width": 20, "height": 20, "body_name": "A"})),
            ("solid.box", json!({"corner": [10, 0, 0], "length": 20, "width": 20, "height": 20, "operation": "new_body", "body_name": "B"})),
        ]
    };
    out.push(case("combine/join", two(), ("solid.combine", json!({"target": "A", "tools": ["B"], "operation": "join"})), Expect::Bodies(1, 12000.0)));
    out.push(case("combine/cut", two(), ("solid.combine", json!({"target": "A", "tools": ["B"], "operation": "cut"})), Expect::Bodies(1, 4000.0)));
    out.push(case(
        "combine/intersect",
        two(),
        ("solid.combine", json!({"target": "A", "tools": ["B"], "operation": "intersect"})),
        Expect::Bodies(1, 4000.0),
    ));
    out.push(case(
        "combine/cut keeping the tool",
        two(),
        ("solid.combine", json!({"target": "A", "tools": ["B"], "operation": "cut", "keep_tools": true})),
        Expect::Bodies(2, 4000.0 + 8000.0),
    ));
    // Sweep and loft.
    out.push(case(
        "sweep/circle along a line",
        vec![
            ("sketch.create", json!({"plane": "XZ", "name": "Path"})),
            ("sketch.line", json!({"points": [[0, 0], [0, 30]], "ids": ["path"]})),
            ("sketch.finish", json!({})),
            ("sketch.create", json!({"plane": "XY", "name": "Section"})),
            ("sketch.circle.center", json!({"center": [0, 0], "radius": 3})),
            ("sketch.finish", json!({})),
        ],
        ("solid.sweep", json!({"sketch": "Section", "path_sketch": "Path", "path": ["path"], "operation": "new"})),
        Expect::Volume(PI * 9.0 * 30.0),
    ));
    out.push(case(
        "loft/square to square",
        vec![
            ("sketch.create", json!({"plane": "XY", "name": "Bottom"})),
            ("sketch.rectangle.center", json!({"center": [0, 0], "corner": [10, 10]})),
            ("sketch.finish", json!({})),
            ("sketch.create", json!({"plane": "XY", "offset": 20, "name": "Top"})),
            ("sketch.rectangle.center", json!({"center": [0, 0], "corner": [5, 5]})),
            ("sketch.finish", json!({})),
        ],
        ("solid.loft", json!({"sections": [{"sketch": "Bottom"}, {"sketch": "Top"}], "operation": "new"})),
        Expect::Volume(20.0 / 3.0 * (400.0 + 100.0 + (400.0f64 * 100.0).sqrt())),
    ));
    // Primitives (they share the operation code with the sketch tools).
    out.push(case("primitive/box", vec![], ("solid.box", json!({"length": 10, "width": 20, "height": 30})), Expect::Volume(6000.0)));
    out.push(case("primitive/cylinder", vec![], ("solid.cylinder", json!({"radius": 5, "height": 10})), Expect::Volume(PI * 250.0)));
    out.push(case("primitive/sphere", vec![], ("solid.sphere", json!({"radius": 5})), Expect::Volume(4.0 / 3.0 * PI * 125.0)));
    out.push(case("primitive/box negative size", vec![], ("solid.box", json!({"length": -10, "width": 20, "height": 30})), Expect::Either));
    out.push(case("primitive/box zero size", vec![], ("solid.box", json!({"length": 0, "width": 20, "height": 30})), Expect::Refused));
    out
}

fn all_cases() -> Vec<Case> {
    let mut out = extrude_cases();
    out.extend(revolve_cases());
    out.extend(modify_cases());
    out
}

/// What one run of a case measured: its volume after the tool (or None when refused).
type Outcome = Result<Option<(usize, f64)>, String>;

fn check(c: &Case) -> Outcome {
    let mut s = Session::default();
    for (id, p) in &c.setup {
        run(&mut s, id, p).map_err(|e| format!("setup {id}: {e}"))?;
    }
    let before = volume(&mut s)?;
    let doc_before = s.doc.clone();
    let (id, p) = &c.tool;
    let r = run(&mut s, id, p);
    if let Err(e) = &r
        && e.starts_with("PANIC")
    {
        return Err(e.clone());
    }
    let bad = invalid_bodies(&s);
    if !bad.is_empty() {
        return Err(format!("invalid bodies after {id}: {}", bad.join("; ")));
    }
    // A feature that was added but failed to compute is a refusal the user sees as an error.
    let feature_error = s.model.results.iter().find_map(|r| r.error.clone());
    let refused = r.is_err() || feature_error.is_some();
    if matches!(c.expect, Expect::Refused) {
        if !refused {
            return Err(format!("{id} was not refused: volume {:?}", volume(&mut s)));
        }
        if r.is_err() && *s.doc != *doc_before {
            return Err(format!("{id} was refused but changed the design"));
        }
        return Ok(None);
    }
    if refused {
        if matches!(c.expect, Expect::Either) {
            return Ok(None);
        }
        return Err(format!("{id} failed: {}", r.err().or(feature_error).unwrap_or_default()));
    }
    let after = volume(&mut s)?;
    let n = bodies(&s);
    let ok = match c.expect {
        Expect::Volume(v) => close(after, v),
        Expect::Delta(d) => close(after - before, d),
        Expect::Grow => after > before + 1e-6,
        Expect::Shrink => after < before - 1e-6 && after > 0.0,
        Expect::Bodies(k, v) => n == k && close(after, v),
        Expect::Refused | Expect::Either => true,
    };
    if !ok {
        return Err(format!("{id}: expected {:?}, got {n} bodies, volume {before:.4} -> {after:.4}", c.expect));
    }
    let st = s.model.state();
    for p in &c.solid {
        if !st.bodies.iter().any(|b| b.body.contains(Vec3::new(p[0], p[1], p[2]))) {
            return Err(format!("{id}: no material at {p:?}"));
        }
    }
    for p in &c.empty {
        if st.bodies.iter().any(|b| b.body.contains(Vec3::new(p[0], p[1], p[2]))) {
            return Err(format!("{id}: material at {p:?}, which should be empty"));
        }
    }
    drop(st);
    // Undo, Redo.
    run(&mut s, "edit.undo", &json!({})).map_err(|e| format!("undo: {e}"))?;
    let undone = volume(&mut s)?;
    if !close(undone, before) {
        return Err(format!("undo left volume {undone}, expected {before}"));
    }
    run(&mut s, "edit.redo", &json!({})).map_err(|e| format!("redo: {e}"))?;
    let redone = volume(&mut s)?;
    if !close(redone, after) {
        return Err(format!("redo gave volume {redone}, expected {after}"));
    }
    // Saved and opened again: the same part.
    let bytes = solidcraft_io::write_design_container(&s.doc).map_err(|e| format!("save: {e}"))?;
    let doc = solidcraft_io::read_design(&bytes).map_err(|e| format!("open: {e}"))?;
    let mut cold = Session::new(doc);
    let reopened = volume(&mut cold)?;
    if !close(reopened, after) {
        return Err(format!("reopened design has volume {reopened}, expected {after}"));
    }
    Ok(Some((n, after)))
}

#[test]
fn tool_matrix() {
    let cases = all_cases();
    let known: std::collections::BTreeMap<&str, &str> = KNOWN_FAILURES
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.split_once(" | ").unwrap_or((l, "")))
        .collect();
    let mut failing: Vec<(String, String)> = Vec::new();
    let mut flaky: Vec<String> = Vec::new();
    for c in &cases {
        let first = check(c);
        for round in 1..ROUNDS {
            let again = check(c);
            let same = match (&first, &again) {
                (Ok(Some((n, a))), Ok(Some((m, b)))) => n == m && (a - b).abs() <= 1e-9 * a.abs().max(1.0),
                (Ok(None), Ok(None)) | (Err(_), Err(_)) => true,
                _ => false,
            };
            if !same {
                flaky.push(format!("{} (round {round}: {first:?} then {again:?})", c.name));
                break;
            }
        }
        if let Err(e) = first {
            failing.push((c.name.clone(), e.lines().next().unwrap_or("").chars().take(200).collect()));
        }
    }
    if std::env::var_os("TOOL_MATRIX_BLESS").is_some() {
        let mut text = String::from(
            "# Tool matrix cases that fail today (crates/engine/src/tool_matrix_tests.rs), with the reason.\n\
             # Fix one, then take it off this list. Regenerate with TOOL_MATRIX_BLESS=1.\n",
        );
        for (name, why) in &failing {
            text.push_str(&format!("{name} | {why}\n"));
        }
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/tool_matrix/known_failures.txt");
        std::fs::write(path, text).unwrap();
    }
    eprintln!("tool matrix: {} cases x {ROUNDS} rounds, {} failing", cases.len(), failing.len());
    for (name, why) in &failing {
        eprintln!("  FAIL {name}: {why}");
    }
    assert!(flaky.is_empty(), "cases that gave different results on different rounds:\n{}", flaky.join("\n"));
    let unexpected: Vec<_> = failing.iter().filter(|(n, _)| !known.contains_key(n.as_str())).collect();
    let fixed: Vec<_> = known.keys().filter(|k| !failing.iter().any(|(n, _)| n == *k)).collect();
    assert!(unexpected.is_empty(), "new failures (fix them, or list them in tests/tool_matrix/known_failures.txt):\n{unexpected:#?}");
    assert!(fixed.is_empty(), "listed as failing but pass now: take them off tests/tool_matrix/known_failures.txt:\n{fixed:#?}");
}

#[test]
fn tool_matrix_names_are_unique() {
    let mut names: Vec<String> = all_cases().into_iter().map(|c| c.name).collect();
    let n = names.len();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), n);
}

/// Fusion's New Component operation: the new body goes into a component of its own, named as
/// asked, in the same undo step; the block it was sketched on stays where it was.
#[test]
fn new_component_puts_the_new_bodies_in_a_component_of_their_own() {
    let mut s = Session::default();
    for (id, p) in with(block(), sketch_on(json!({"face": [0, 0, 20]}), &[("sketch.circle.center", json!({"center": [0, 0], "radius": 5}))])) {
        run(&mut s, id, &p).unwrap();
    }
    let components = s.doc.components.len();
    let r = run(&mut s, "solid.extrude", &json!({"distance": 10, "operation": "new_component", "component_name": "Pin"})).unwrap();
    assert_eq!(s.doc.components.len(), components + 1, "{r}");
    let pin = s.doc.components.iter().find(|c| c.name == "Pin").map(|c| c.id).expect("a component named Pin");
    let st = s.model.state();
    let made = r["created_bodies"][0].as_str().unwrap();
    let body = st.body(made).unwrap();
    assert_eq!(s.doc.model_body_component(body), pin);
    let block = st.body("Block").unwrap();
    assert_ne!(s.doc.model_body_component(block), pin);
    drop(st);
    run(&mut s, "edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc.components.len(), components, "one undo takes the feature and the component");
}

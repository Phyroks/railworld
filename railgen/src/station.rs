//! Stations, laid out along a grid axis: platforms are straight there, and Create assembles
//! trains only on track along an axis.
//!
//! Tracks are placed in the station's own frame: `u` along the axis, `v` to the right of it.
//! Trains keep to the right, so of two line tracks the one at `v = +3` runs toward `+u`.
//! Platform tracks are numbered from the right, as from a station building on that side.

use crate::geom::{block, V2};
use crate::net::{tags, Net, Role, Signal, System, Tags, TRACK_SPACING};
use crate::works::{Col, Works};

/// Half the distance between the two line tracks.
const HALF: f64 = TRACK_SPACING / 2.0;
/// The outer platform tracks: a platform nine blocks wide lies between them and the inner ones,
/// `GAP` clear of both.
const OUTER: f64 = HALF + ISLAND + 2.0 * GAP;
/// Room for a platform between two tracks, `GAP` clear of both; the platform is 1.2 blocks narrower, nine blocks, so
/// that stairs three wide fit down its middle with a railing, a block to walk past and the edge on either side.
const ISLAND: f64 = 10.0;
/// Free blocks between a track's own block and a platform: one for the half of the track and
/// of a train that reach past the track's block, one so that trains pass clear of the edge.
const GAP: f64 = 2.0;
/// How long platforms are, in blocks: at the stations of local, branch and main lines, and at the high-speed line's
/// own stations, where long trains stop. Set once before planning; the stations' throats grow with them.
#[derive(Clone, Copy, Debug)]
pub struct Lengths {
    pub platform: f64,
    pub fast_platform: f64,
}

impl Default for Lengths {
    fn default() -> Self {
        Lengths { platform: 96.0, fast_platform: 192.0 }
    }
}

static LENGTHS: std::sync::OnceLock<Lengths> = std::sync::OnceLock::new();

/// Sets the platforms' lengths for this run; only the first call counts.
pub fn set_lengths(lengths: Lengths) {
    let _ = LENGTHS.set(lengths);
}

fn lengths() -> Lengths {
    LENGTHS.get().copied().unwrap_or_default()
}

/// Length of a platform at a local or main line's station, in blocks.
pub fn platform() -> f64 {
    lengths().platform
}

/// What platforms longer than the 96 blocks the stations were drawn for add to a distance along, rounded up to whole
/// cells of the lattice lines are routed on, so ports stay on it.
fn longer(extra: f64) -> f64 {
    (extra.max(0.0) / 16.0).ceil() * 16.0
}
/// How far short of a platform's end, or of the buffers, the head of a train stops.
const HEAD_CLEAR: f64 = 6.0;
/// Length over which a track moves sideways to the next one.
const SWITCH: f64 = 48.0;
/// Length over which the loop of an overtaking station leaves the high-speed line: a radius of about 420 blocks, as
/// the crossovers, taken at 50 km/h; longer ones left the line no room for its overtaking station. A station on the
/// line keeps short ones: all trains stop that take them, and longer ones left its long platforms no room.
const LINE_SWITCH: f64 = 100.0;
/// Length of a crossover between the two line tracks.
const CROSSOVER: f64 = 36.0;
/// Length of a crossover between the tracks of the high-speed line: a radius of about 420 blocks, near a crossover
/// of 1:12 switches (EW 60-500), taken at 50 to 60 km/h. Longer ones, of 1:18.5 at 100 km/h, left two in three
/// crossover stations without a straight long enough.
const LINE_CROSSOVER: f64 = 100.0;

/// What a train may run over a track moving `offset` sideways over `length` in two arcs (as [`Frame::sway`]), in
/// km/h for a Zs 3: the arcs' radius taken at the 0.65 m/s² a passenger may feel sideways without cant, as switches
/// in life, rounded down to tens; never below 20.
fn sway_speed(length: f64, offset: f64) -> u32 {
    let radius = (length * length + offset * offset) / (4.0 * offset);
    let kmh = (0.65 * radius).sqrt() * 3.6;
    ((kmh / 10.0).floor() as u32 * 10).clamp(20, 90)
}
/// How far beside its outermost track a station's ground is level.
const APRON: f64 = 5.0;
/// How far around a station its ground is sloped to meet the terrain.
const SLOPES: f64 = 24.0;

const PLATFORM_BODY: &str = "minecraft:stone_bricks";
/// A platform's top: a white edge along the tracks, paving between.
const PLATFORM_EDGE: &str = "minecraft:white_concrete";
const PLATFORM_TOP: &str = "minecraft:polished_andesite";
const LAMP_POST: &str = "minecraft:andesite_wall";
const LAMP: &str = "minecraft:lantern";
/// A platform's roof: steel posts along its middle, a white roof with a strip of glass over them, lamps under it.
/// It lies under the overhead line's cantilevers, whose masts stand through it.
const ROOF_HEIGHT: i32 = 5;
const ROOF_BAY: i64 = 8;
const ROOF_POST: &str = "minecraft:polished_deepslate_wall";
const ROOF_BEAM: &str = "minecraft:polished_deepslate";
const ROOF: &str = "minecraft:smooth_quartz_slab[type=top]";
const ROOF_LIGHT: &str = "minecraft:light_gray_stained_glass";
const ROOF_LAMP: &str = "minecraft:lantern[hanging=true]";

/// One platform in a station's frame: from `u.0` through `u.1` along, between `v.0` and `v.1` across, roofed
/// along `roof`.
struct Island {
    u: (f64, f64),
    v: (f64, f64),
    roof: Option<(f64, f64)>,
}

impl Island {
    /// The platform between an inner and an outer track on the side `side` of a station's middle.
    fn between(side: f64, u: (f64, f64), roof: Option<(f64, f64)>) -> Self {
        let (lo, hi) = (HALF + GAP + 0.6, OUTER - GAP - 0.6);
        Self { u, v: if side > 0.0 { (lo, hi) } else { (-hi, -lo) }, roof }
    }

    /// The platform beyond a track `track` from the middle, on the side `side`: as wide as one between tracks.
    fn outside(side: f64, track: f64, u: (f64, f64), roof: Option<(f64, f64)>) -> Self {
        let (lo, hi) = (track + GAP + 0.6, track + GAP + 0.6 + (OUTER - HALF - 2.0 * GAP - 1.2));
        Self { u, v: if side > 0.0 { (lo, hi) } else { (-hi, -lo) }, roof }
    }

    /// The platform across the buffers of a terminus, `half` wide either side.
    fn head(half: f64) -> Self {
        Self { u: (-10.0, 0.49), v: (-half - 0.01, half + 0.01), roof: None }
    }

    fn has(&self, pu: f64, pv: f64) -> bool {
        pu >= self.u.0 && pu <= self.u.1 && pv > self.v.0 && pv < self.v.1
    }
}

/// Where a line joins a station: the nodes of the track leaving (on the right, going out) and of
/// the one arriving.
pub struct Port {
    pub out_id: u64,
    pub in_id: u64,
}

struct Frame {
    origin: V2,
    a: V2,
    r: V2,
    h: i32,
}

impl Frame {
    /// A frame at lattice point `at`: tracks at whole blocks of `v` lie in a block column.
    fn new(at: V2, a: V2, h: i32) -> Self {
        Self { origin: at, a, r: a.right(), h }
    }

    fn at(&self, u: f64, v: f64) -> [f64; 3] {
        let p = self.origin.add(self.a.scale(u)).add(self.r.scale(v));
        [p.x, self.h as f64, p.z]
    }

    /// A straight track at `v`, a point every 8 blocks.
    fn straight(&self, u0: f64, u1: f64, v: f64) -> Vec<[f64; 3]> {
        let n = ((u1 - u0).abs() / 8.0).ceil().max(1.0) as usize;
        (0..=n).map(|k| self.at(u0 + (u1 - u0) * k as f64 / n as f64, v)).collect()
    }

    /// Two arcs that carry a track from `(u0, v0)` to `(u1, v1)`, level at both ends: each arc
    /// its own piece, so the track gets an anchor where it stops bending one way and starts
    /// bending the other.
    fn sway(&self, u0: f64, v0: f64, u1: f64, v1: f64) -> Vec<Vec<[f64; 3]>> {
        let (len, side) = ((u1 - u0).abs(), (v1 - v0).abs());
        let radius = (len * len + side * side) / (4.0 * side);
        let n = 2 * (len / 4.0).ceil() as usize;
        let point = |k: usize| {
            let x = len * k as f64 / n as f64;
            let off = if 2 * k <= n {
                radius - (radius * radius - x * x).sqrt()
            } else {
                side - (radius - (radius * radius - (len - x).powi(2)).sqrt())
            };
            self.at(u0 + (u1 - u0).signum() * x, v0 + (v1 - v0).signum() * off)
        };
        vec![(0..=n / 2).map(point).collect(), (n / 2..=n).map(point).collect()]
    }

    /// Levels the ground for `u0..=u1`, `v0..=v1` and slopes it to the terrain around.
    /// `platforms` are raised over it.
    /// `level` is the whole width that is level here: beyond `v` another part of the station
    /// levels it, and the slopes begin outside of it.
    fn ground(&self, w: &mut Works, u: (f64, f64), v: (f64, f64), level: (f64, f64), platforms: &[Island]) {
        let corners = [self.at(u.0, level.0), self.at(u.1, level.0), self.at(u.0, level.1), self.at(u.1, level.1)];
        let min = |i: usize| corners.iter().map(|c| c[i]).fold(f64::MAX, f64::min) - SLOPES;
        let max = |i: usize| corners.iter().map(|c| c[i]).fold(f64::MIN, f64::max) + SLOPES;
        for x in block(min(0))..=block(max(0)) {
            for z in block(min(2))..=block(max(2)) {
                let p = V2::new(x as f64, z as f64).sub(self.origin);
                let (pu, pv) = (p.dot(self.a), p.dot(self.r));
                let out = (u.0 - pu).max(pu - u.1).max(level.0 - pv).max(pv - level.1);
                if out > SLOPES {
                    continue;
                }
                if out > 0.0 {
                    w.slope(x, z, self.h, out);
                    continue;
                }
                if pv < v.0 || pv > v.1 {
                    continue;
                }
                // Level ground with the land's own cover; ballast follows under the tracks alone.
                w.slope(x, z, self.h, 0.0);
                let on = |pu: f64, pv: f64| platforms.iter().any(|p| p.has(pu, pv));
                if let Some(island) = platforms.iter().find(|p| p.has(pu, pv)) {
                    // Its top a block over the rail's, level with a carriage floor; white where it ends.
                    let inside = on(pu + 1.0, pv) && on(pu - 1.0, pv) && on(pu, pv + 1.0) && on(pu, pv - 1.0);
                    w.set(x, z, self.h, self.h, PLATFORM_BODY);
                    w.set(x, z, self.h + 1, self.h + 1, if inside { PLATFORM_TOP } else { PLATFORM_EDGE });
                    w.mark(x, z, Col::Platform);
                    let middle = (pv - (island.v.0 + island.v.1) / 2.0).abs() < 0.5;
                    let along = pu.round() as i64;
                    let top = self.h + ROOF_HEIGHT;
                    if island.roof.is_some_and(|(from, to)| pu >= from && pu <= to) {
                        if !middle {
                            w.set(x, z, top, top, ROOF);
                        } else if along.rem_euclid(ROOF_BAY) == ROOF_BAY / 2 {
                            w.mark(x, z, Col::Wall);
                            w.set(x, z, self.h + 2, top - 1, ROOF_POST);
                            w.set(x, z, top, top, ROOF_BEAM);
                        } else {
                            w.set(x, z, top, top, ROOF_LIGHT);
                            if along.rem_euclid(ROOF_BAY) == 0 {
                                w.set(x, z, top - 1, top - 1, ROOF_LAMP);
                            }
                        }
                    } else if middle && along.rem_euclid(16) == 8 {
                        w.mark(x, z, Col::Wall);
                        w.set(x, z, self.h + 2, self.h + 4, LAMP_POST);
                        w.set(x, z, self.h + 5, self.h + 5, LAMP);
                    }
                }
            }
        }
    }
}

fn rail(extra: &[(&'static str, &str)]) -> Tags {
    let mut t = tags(&[("railway", "rail")]);
    t.extend(tags(extra));
    t
}

/// A through station at lattice point `at`: the two line tracks run through the middle, an
/// overtaking track branches off each to the right, and a platform lies between each pair.
/// Returns the ports toward `-a` and toward `+a`.
pub fn through(net: &mut Net, w: &mut Works, at: V2, a: V2, h: i32, name: &str, system: System) -> (Port, Port) {
    let layout = Passing { half: platform() / 2.0, outer: OUTER, port: through_port(), platforms: Platforms::Between, system, ahead: false, crossover: CROSSOVER, switch: SWITCH };
    passing(net, w, at, a, h, name, &layout)
}

/// From the middle of a station on the high-speed line to the far end of its switches: its platforms' half, the
/// switches, and room for the entry signals.
pub fn fast_station_half() -> f64 {
    lengths().fast_platform / 2.0 + 4.0 + SWITCH + ENTRY_INSIDE + LINE_CROSSOVER
}

/// A station on a high-speed line (as Montabaur or Limburg Süd) at lattice point `at`, the line running along `a`:
/// the two line tracks run straight through the middle for the trains that do not stop, a platform track branches
/// off each to the right, with a platform beyond it as long as the longest trains. Ks signals each announcing the
/// next, as on the rest of the line. Its ports lie `port` from the middle.
pub fn fast_station(net: &mut Net, w: &mut Works, at: V2, a: V2, h: i32, name: &str, port: f64) -> (Port, Port) {
    let half = lengths().fast_platform / 2.0;
    let layout = Passing { half, outer: HALF + TRACK_SPACING, port, platforms: Platforms::Outside, system: System::Ks, ahead: true, crossover: LINE_CROSSOVER, switch: SWITCH };
    passing(net, w, at, a, h, name, &layout)
}

/// Length of an overtaking station's loops where they run straight beside the line: 0.85 to 1 km
/// in life, measured on the high-speed line Erfurt–Leipzig/Halle; about a quarter here, as all of
/// the map.
const LOOP: f64 = 160.0;
/// From an overtaking station's middle to the far end of its switches.
pub const OVERTAKING_HALF: f64 = LOOP / 2.0 + 4.0 + LINE_SWITCH + ENTRY_INSIDE + LINE_CROSSOVER;

/// An overtaking station on a high-speed line (Überholbahnhof) at lattice point `at`, the line
/// running along `a`: beside each of its tracks a loop where a slow train waits for a fast one, no
/// platforms, Ks signals each announcing the next. Its ports lie `port` from the middle.
pub fn overtaking(net: &mut Net, w: &mut Works, at: V2, a: V2, h: i32, port: f64) -> (Port, Port) {
    let layout = Passing { half: LOOP / 2.0, outer: HALF + TRACK_SPACING, port, platforms: Platforms::None, system: System::Ks, ahead: true, crossover: LINE_CROSSOVER, switch: LINE_SWITCH };
    passing(net, w, at, a, h, "", &layout)
}

/// From a crossover station's middle to the far end of its crossovers.
pub const CROSSOVER_HALF: f64 = 8.0 + LINE_CROSSOVER + 16.0 + ENTRY_INSIDE;

/// A crossover station on a high-speed line (Überleitstelle) at lattice point `at`, the line
/// running along `a`: two crossovers, one each way, so that a train can change to the other track
/// round a blockage; a Ks signal before them on each track. Its ports lie `port` from the middle.
pub fn crossover(net: &mut Net, w: &mut Works, at: V2, a: V2, h: i32, port: f64) -> (Port, Port) {
    let f = Frame::new(at, a, h);
    let ids: Vec<u64> = (0..4).map(|_| net.id()).collect();
    let back = Port { out_id: ids[0], in_id: ids[1] };
    let front = Port { out_id: ids[2], in_id: ids[3] };
    let rail_tags = || rail(&[("usage", "main")]);
    // The track toward +a on the right, the one back on the left.
    let fwd = net.track(rail_tags(), f.straight(-port, port, HALF), back.in_id, front.out_id);
    let bwd = net.track(rail_tags(), f.straight(port, -port, -HALF), front.in_id, back.out_id);
    // One of each hand, so that a train either way can change onto the other track and back onto its own: near the
    // back a train toward +a leaves its track (and one toward -a comes back to its own), near the front a train
    // toward +a on the other track comes back (and one toward -a leaves its own). Each drawn the way the first of
    // them takes it.
    for (from_track, to_track, (u0, u1), (v0, v1)) in [
        (fwd, bwd, (-8.0 - LINE_CROSSOVER, -8.0), (HALF, -HALF)),
        (bwd, fwd, (8.0, 8.0 + LINE_CROSSOVER), (-HALF, HALF)),
    ] {
        let (a_id, b_id) = (net.id(), net.id());
        net.node(from_track, a_id, f.at(u0, v0));
        net.node(to_track, b_id, f.at(u1, v1));
        let pieces = f.sway(u0, v0, u1, v1);
        for piece in &pieces {
            crate::works::ballast(w, piece);
        }
        net.chain(rail(&[("service", "crossover")]), pieces, a_id, b_id);
    }
    // Their routes may lead onto the other track: Zs 6, and a Zs 3 lit only for that route, at the speed of the crossover.
    let entry = |name| Signal {
        wrong_road: true,
        speed: Some(sway_speed(LINE_CROSSOVER, TRACK_SPACING)),
        diverging: true,
        ..Signal::new(System::Ks, Role::Combined("entry"), name)
    };
    net.signal(fwd, f.at(-CROSSOVER_HALF + 4.0, HALF), false, entry("A"));
    net.signal(bwd, f.at(CROSSOVER_HALF - 4.0, -HALF), false, entry("F"));
    let wide = (-HALF - APRON, HALF + APRON);
    f.ground(w, (-port, port), wide, wide, &[]);
    for track in [fwd, bwd] {
        let pts = net.tracks[track].pts.clone();
        crate::works::ballast(w, &pts);
    }
    (back, front)
}

/// How a station the line passes through is laid out.
struct Passing {
    /// Half the length of the side tracks where they run straight.
    half: f64,
    /// How far from the middle the side tracks lie.
    outer: f64,
    port: f64,
    platforms: Platforms,
    system: System,
    /// Whether its signals announce the next ones.
    ahead: bool,
    /// Length of the crossovers at its ways out.
    crossover: f64,
    /// Length over which its side tracks leave the line tracks.
    switch: f64,
}

/// Where a passing station's platforms lie.
#[derive(Clone, Copy, PartialEq)]
enum Platforms {
    None,
    /// Between each line track and its side track: trains stop on all four.
    Between,
    /// Beyond the side tracks: trains stop only there, the line tracks are for the ones passing.
    Outside,
}

fn passing(net: &mut Net, w: &mut Works, at: V2, a: V2, h: i32, name: &str, layout: &Passing) -> (Port, Port) {
    let &Passing { half, outer, port, platforms, system, ahead, crossover, switch } = layout;
    let f = Frame::new(at, a, h);
    let (throat, end) = (half + 4.0, half + 4.0 + switch);
    let main_role = |function| if ahead { Role::Combined(function) } else { Role::Main(function) };
    let ids: Vec<u64> = (0..8).map(|_| net.id()).collect();
    let back = Port { out_id: ids[0], in_id: ids[1] };
    let front = Port { out_id: ids[2], in_id: ids[3] };
    // The line tracks: toward +a on the right, back toward -a on the left.
    let mut mains = Vec::new();

    for (side, start, finish, split, join, refs) in [
        (1.0, back.in_id, front.out_id, ids[4], ids[5], ["2", "1"]),
        (-1.0, front.in_id, back.out_id, ids[6], ids[7], ["3", "4"]),
    ] {
        // `side` turns the frame around for the track running toward -a.
        let u = |x: f64| side * x;
        let main = net.track(
            rail(&[("usage", "main"), ("railway:track_ref", refs[0])]),
            f.straight(u(-port), u(port), side * HALF),
            start,
            finish,
        );
        mains.push(main);
        net.node(main, split, f.at(u(-end), side * HALF));
        net.node(main, join, f.at(u(end), side * HALF));
        let mut pieces = f.sway(u(-end), side * HALF, u(-throat), side * outer);
        pieces.push(f.straight(u(-throat), u(throat), side * outer));
        pieces.extend(f.sway(u(throat), side * outer, u(end), side * HALF));
        let pieces = net.chain(rail(&[("service", "siding"), ("railway:track_ref", refs[1])]), pieces, split, join);
        // Its straight beside the platform: the bends either way are pieces of their own. The stop and the exit signal
        // are on it; on the bend back to the line track, past their end, the import set the station on the line track.
        let straight = pieces[pieces.len() / 2];
        let siding = straight;
        // A dwarf shunting signal (Sperrsignal) for moves back out of the side track, where its
        // straight begins.
        let dwarf = format!("{}{}", if side > 0.0 { "Ls" } else { "Lt" }, refs[1]);
        net.signal(straight, f.at(u(-half + 4.0), side * outer), true, Signal::new(system, Role::Shunting, &dwarf));

        // Signals are named as on German plans: A and F the entry signals, N and P the exit signals by track.
        let (entry, exit) = if side > 0.0 { ("A", "N") } else { ("F", "P") };
        // A Zs 3 lit only for the route into the side track, at the speed of its switch.
        let entry_signal = Signal {
            speed: Some(sway_speed(switch, outer - HALF)),
            diverging: true,
            ..Signal::new(system, main_role("entry"), entry)
        };
        net.signal(main, f.at(u(-port + ENTRY_INSIDE), side * HALF), false, entry_signal);
        let (main_exit, siding_exit) = (format!("{exit}{}", refs[0]), format!("{exit}{}", refs[1]));
        // Out of the line track a route may take the crossover onto the other track: Zs 6, and a Zs 3 lit only for it.
        let main_exit_signal = Signal {
            wrong_road: true,
            speed: Some(sway_speed(crossover, TRACK_SPACING)),
            diverging: true,
            ..Signal::new(system, main_role("exit"), &main_exit)
        };
        net.signal(main, f.at(u(half + 2.0), side * HALF), false, main_exit_signal);
        // Out of the side track every route runs over its switch: a Zs 3 always lit.
        let siding_exit_signal = Signal { speed: Some(sway_speed(switch, outer - HALF)), ..Signal::new(system, main_role("exit"), &siding_exit) };
        net.signal(siding, f.at(u(half + 2.0), side * outer), false, siding_exit_signal);
        // Where the head of the train stops (Ne 5): near the platform's far end, so the train stands along it.
        if platforms == Platforms::Between {
            // The platform lies beyond the line track, toward the side track.
            net.stop(main, f.at(u(half - HEAD_CLEAR), side * HALF), false, name, refs[0], f.r.scale(side));
        }
        if platforms != Platforms::None {
            // Between the tracks the platform lies toward the line track; outside, beyond the side track.
            let doors = if platforms == Platforms::Between { -side } else { side };
            net.stop(siding, f.at(u(half - HEAD_CLEAR), side * outer), false, name, refs[1], f.r.scale(doors));
        }
    }
    // At each way out, past the switch where the side track joins, a crossover a departing train can take onto the
    // other line track: round a blockage ahead, or back onto its own track after running on the other.
    for side in [1.0, -1.0] {
        let u = |x: f64| side * x;
        let (from_track, to_track) = if side > 0.0 { (mains[0], mains[1]) } else { (mains[1], mains[0]) };
        let (a_id, b_id) = (net.id(), net.id());
        let (u0, u1) = (u(end + 8.0), u(end + 8.0 + crossover));
        net.node(from_track, a_id, f.at(u0, side * HALF));
        net.node(to_track, b_id, f.at(u1, -side * HALF));
        let pieces = f.sway(u0, side * HALF, u1, -side * HALF);
        for piece in &pieces {
            crate::works::ballast(w, piece);
        }
        net.chain(rail(&[("service", "crossover")]), pieces, a_id, b_id);
    }
    if platforms != Platforms::None {
        net.station(at, name);
    }
    // Roofed along their middle, where the trains' doors are.
    let roof = Some((-half + 20.0, half - 20.0));
    let islands = match platforms {
        Platforms::None => vec![],
        Platforms::Between => vec![Island::between(1.0, (-half, half), roof), Island::between(-1.0, (-half, half), roof)],
        Platforms::Outside => vec![Island::outside(1.0, outer, (-half, half), roof), Island::outside(-1.0, outer, (-half, half), roof)],
    };
    // The level ground reaches past the platforms beyond the side tracks.
    let reach = islands.iter().map(|i| i.v.1.abs().max(i.v.0.abs())).fold(outer, f64::max);
    let wide = (-reach - APRON, reach + APRON);
    f.ground(w, (-port, port), wide, wide, &islands);
    (back, front)
}

/// Across from a through station's middle, where a branch line's single track leaves its bay
/// platform: a whole number of lattice cells, so the line starts on the lattice.
pub const BAY_PORT_SIDE: f64 = 64.0;
/// Where the bay track lies beside the station: a platform's width and its clearances beyond the
/// outer track.
const BAY: f64 = OUTER + ISLAND + 2.0 * GAP;

/// A bay platform at the through station `at` along `a` (the one `through` built), for a branch
/// line leaving at its front (`end` +1) or back (-1) end: a track from a buffer in the station's
/// middle out to the branch's port, `through_port()` along and `BAY_PORT_SIDE` across, with a
/// platform between it and the station's outer track, on the `side` of the station toward the
/// branch (+1 right of `a`). Returns the node at the port.
#[allow(clippy::too_many_arguments)]
pub fn bay(net: &mut Net, w: &mut Works, at: V2, a: V2, h: i32, name: &str, end: f64, side: f64, system: System) -> u64 {
    let f = Frame::new(at, a, h);
    let (u, v) = (|x: f64| end * x, |y: f64| side * y);
    let half = platform() / 2.0;
    let (buffer, port) = (net.id(), net.id());
    let mut pieces = vec![f.straight(u(2.0), u(half + 4.0), v(BAY))];
    // A long bend out to the port, which lies clear of the corridor kept along the local line.
    pieces.extend(f.sway(u(half + 4.0), v(BAY), u(through_port() - 16.0), v(BAY_PORT_SIDE)));
    pieces.push(f.straight(u(through_port() - 16.0), u(through_port()), v(BAY_PORT_SIDE)));
    let platform = "5";
    let tracks = net.chain(rail(&[("service", "siding"), ("railway:track_ref", platform)]), pieces.clone(), buffer, port);
    let entry_name = format!("{}B", if end > 0.0 { "F" } else { "A" });
    net.signal(tracks[0], f.at(u(half + 2.0), v(BAY)), false, Signal::new(system, Role::Main("exit"), &format!("N{platform}")));
    net.signal(tracks[3], f.at(u(through_port() - ENTRY_INSIDE), v(BAY_PORT_SIDE)), true, Signal::new(system, Role::Main("entry"), &entry_name));
    // Trains off the branch run toward the buffer.
    // The platform lies between the bay track and the station's outer track.
    net.stop(tracks[0], f.at(u(2.0 + HEAD_CLEAR), v(BAY)), true, name, platform, f.r.scale(-side));
    // The platform between the outer track and the bay track, and level ground out to the port.
    let (lo, hi) = (OUTER + GAP + 0.6, BAY - GAP - 0.6);
    let wide = if side > 0.0 { (OUTER, BAY_PORT_SIDE + APRON) } else { (-BAY_PORT_SIDE - APRON, -OUTER) };
    let turned = |a: f64, b: f64| if end > 0.0 { (a, b) } else { (-b, -a) };
    let island = Island {
        u: turned(4.0, half),
        v: if side > 0.0 { (lo, hi) } else { (-hi, -lo) },
        roof: Some(turned(12.0, 36.0)),
    };
    f.ground(w, (-through_port(), through_port()), wide, wide, &[island]);
    for track in &pieces {
        crate::works::ballast(w, track);
    }
    port
}

/// Distance from a branch terminus' buffers to its port.
pub fn end_port() -> f64 {
    208.0 + longer(platform() - 96.0)
}
/// The two platform tracks of a branch terminus, either side of its platform.
const END_TRACK: f64 = (ISLAND + 2.0 * GAP) / 2.0;

/// The terminus of a single-track branch line, its buffers at lattice point `at` and the line
/// leaving toward `a`: two platform tracks, numbered from `first_ref`, with a platform between, joining into the one track
/// out. Returns the node at the port.
#[allow(clippy::too_many_arguments)]
pub fn branch_end(net: &mut Net, w: &mut Works, at: V2, a: V2, h: i32, name: &str, system: System, first_ref: u32) -> u64 {
    let f = Frame::new(at, a, h);
    let (stop, platform_end) = (2.0, 4.0 + platform());
    let fan = (platform_end + 4.0, platform_end + 4.0 + SWITCH);
    let (join, port) = (net.id(), net.id());
    let line = net.track(rail(&[("usage", "branch")]), f.straight(fan.1, end_port(), 0.0), join, port);
    net.signal(line, f.at(end_port() - ENTRY_INSIDE, 0.0), true, Signal::new(system, Role::Main("entry"), "A"));
    for (k, v) in [(0, -END_TRACK), (1, END_TRACK)] {
        let refs = (first_ref + k).to_string();
        let mut pieces = vec![f.straight(stop, fan.0, v)];
        pieces.extend(f.sway(fan.0, v, fan.1, 0.0));
        let buffer = net.id();
        // Trains are assembled on the second: it runs straight along an axis to the buffers.
        let tags = if k == 1 { rail(&[("railway:track_ref", &refs), ("assembly", "yes")]) } else { rail(&[("railway:track_ref", &refs)]) };
        let track = net.chain(tags, pieces.clone(), buffer, join)[0];
        net.signal(track, f.at(platform_end + 2.0, v), false, Signal::new(system, Role::Main("exit"), &format!("N{refs}")));
        // The platform lies between the two tracks.
        net.stop(track, f.at(stop + HEAD_CLEAR, v), true, name, &refs, f.r.scale(-v.signum()));
        for piece in &pieces {
            crate::works::ballast(w, piece);
        }
    }
    crate::works::ballast(w, &f.straight(fan.1, end_port(), 0.0));
    net.station(at.add(a.scale(stop + platform() / 2.0)), name);
    let wide = (-END_TRACK - APRON - 3.0, END_TRACK + APRON + 3.0);
    // One platform between the tracks, reaching back to the one across their ends.
    let across = END_TRACK - GAP - 0.6;
    let island = Island { u: (0.0, platform_end), v: (-across, across), roof: Some((20.0, 68.0)) };
    f.ground(w, (-12.0, end_port()), wide, wide, &[island, Island::head(END_TRACK + 3.0)]);
    port
}

/// A terminus with its buffers at lattice point `at` and the line leaving toward `a`: four
/// platform tracks, two crossovers so that every one of them is reached from the arriving track
/// and reaches the departing one, and two stabling tracks beside the platforms.
///
/// A terminus of two lines is two of these side by side, `TERMINUS_WIDTH` apart: its platform
/// tracks are numbered from `first_ref`, and `beside` is where the other one lies (to the right
/// positive, 0 for none).
///
/// Its platforms are `platform` long.
#[allow(clippy::too_many_arguments)]
pub fn terminus(net: &mut Net, w: &mut Works, at: V2, a: V2, h: i32, name: &str, first_ref: u32, beside: f64, platform: f64) -> Port {
    let refs: Vec<String> = (0..4).map(|k| (first_ref + k).to_string()).collect();
    let f = Frame::new(at, a, h);
    let (stop, platform_end) = (2.0, 4.0 + platform);
    // Along the way out: the outer tracks join the inner ones, then a crossover for departures
    // from the arriving side, then one for arrivals to the departing side.
    let fan = (platform_end + 4.0, platform_end + 4.0 + SWITCH);
    let leave = (fan.1 + 8.0, fan.1 + 8.0 + CROSSOVER);
    let arrive = (leave.1 + 8.0, leave.1 + 8.0 + CROSSOVER);
    let yard_join = arrive.1 + 12.0;
    let port_at = terminus_port_for(platform);
    let port = Port { out_id: net.id(), in_id: net.id() };
    let (yard_v, yard2_v) = (OUTER + 8.0, OUTER + 16.0);

    let out_start = net.id();
    let out = net.track(
        rail(&[("usage", "main"), ("railway:track_ref", &refs[1])]),
        f.straight(stop, port_at, HALF),
        out_start,
        port.out_id,
    );
    let in_end = net.id();
    let inn = net.track(
        rail(&[("usage", "main"), ("railway:track_ref", &refs[2])]),
        f.straight(port_at, stop, -HALF),
        port.in_id,
        in_end,
    );

    // Outer platform tracks.
    let (fan_out, fan_in) = (net.id(), net.id());
    net.node(out, fan_out, f.at(fan.1, HALF));
    net.node(inn, fan_in, f.at(fan.1, -HALF));
    let mut pieces = vec![f.straight(stop, fan.0, OUTER)];
    pieces.extend(f.sway(fan.0, OUTER, fan.1, HALF));
    let end = net.id();
    let outer_out = net.chain(rail(&[("service", "siding"), ("railway:track_ref", &refs[0])]), pieces, end, fan_out)[0];
    let mut pieces = f.sway(fan.1, -HALF, fan.0, -OUTER);
    pieces.push(f.straight(fan.0, stop, -OUTER));
    let end = net.id();
    let outer_in = net.chain(rail(&[("service", "siding"), ("railway:track_ref", &refs[3])]), pieces, fan_in, end)[2];

    // Crossovers, each drawn the way trains take it.
    for (from, to) in [(leave.0, leave.1), (arrive.1, arrive.0)] {
        let (a_id, b_id) = (net.id(), net.id());
        net.node(inn, a_id, f.at(from, -HALF));
        net.node(out, b_id, f.at(to, HALF));
        net.chain(rail(&[("service", "crossover")]), f.sway(from, -HALF, to, HALF), a_id, b_id);
    }

    // Stabling tracks: dead ends pointing at free, level ground beside the platforms, where the
    // importer adds the straight track trains are assembled on.
    let (join, branch) = (net.id(), net.id());
    net.node(out, join, f.at(yard_join, HALF));
    let yard_start = yard_join - 64.0;
    let mut pieces = vec![f.straight(platform_end + 4.0, yard_start, yard_v)];
    pieces.extend(f.sway(yard_start, yard_v, yard_join, HALF));
    let end = net.id();
    // The first of them is where trains are assembled: it leads straight out onto the line.
    let yard = net.chain(rail(&[("service", "yard"), ("assembly", "yes")]), pieces, end, join)[0];
    net.node(yard, branch, f.at(yard_start - 4.0, yard_v));
    let mut pieces = vec![f.straight(platform_end + 4.0, yard_start - 4.0 - SWITCH, yard2_v)];
    pieces.extend(f.sway(yard_start - 4.0 - SWITCH, yard2_v, yard_start - 4.0, yard_v));
    let end = net.id();
    let yard2 = net.chain(rail(&[("service", "yard")]), pieces, end, branch)[0];
    // Shunting signals where the stabling tracks lead out toward the running lines.
    net.signal(yard, f.at(yard_start - 12.0, yard_v), false, Signal::new(System::Ks, Role::Shunting, &format!("{}X", refs[0])));
    net.signal(yard2, f.at(yard_start - 12.0 - SWITCH, yard2_v), false, Signal::new(System::Ks, Role::Shunting, &format!("{}Y", refs[0])));

    // Platform tracks carry trains both ways: a signal for each way at the platform's end.
    for (track, v, platform, outward) in
        [(outer_out, OUTER, &refs[0], true), (out, HALF, &refs[1], true), (inn, -HALF, &refs[2], false), (outer_in, -OUTER, &refs[3], false)]
    {
        for departing in [true, false] {
            // "Backward" is against the way the track is drawn.
            let function = if departing { "exit" } else { "entry" };
            // The exit signals hang from one signal bridge across all four tracks.
            let sign_name = format!("{}{platform}", if departing { "N" } else { "ZU" });
            let sign = Signal { bridge: departing, ..Signal::new(System::Ks, Role::Main(function), &sign_name) };
            net.signal(track, f.at(platform_end + 2.0, v), departing != outward, sign);
        }
        // Trains arrive running toward the buffers.
        // The platforms lie between each inner track and the outer one beside it.
        let doors = if v.abs() > HALF { -v.signum() } else { v.signum() };
        net.stop(track, f.at(stop + HEAD_CLEAR, v), outward, name, platform, f.r.scale(doors));
    }
    net.signal(out, f.at(yard_join + 8.0, HALF), false, Signal::new(System::Ks, Role::Main("exit"), &format!("ZA{}", refs[0])));
    // Every train into a terminus takes a turnout or stops at the buffers: 40 from here.
    let entry_name = format!("A{}", refs[0]);
    let entry = Signal { speed: Some(40), ..Signal::new(System::Ks, Role::Main("entry"), &entry_name) };
    net.signal(inn, f.at(port_at - ENTRY_INSIDE, -HALF), false, entry);
    if first_ref == 1 {
        net.station(at.add(a.scale(stop + platform / 2.0)), name);
    }
    // A spawn on the head platform across the buffers, which has no roof over it: standing on its top, a block
    // over the rails.
    let head = f.at(-4.0, 0.0);
    net.spawns.push(([block(head[0]), h + 2, block(head[2])], name.to_string()));
    // A chest of timetables before each track's buffers, on the head platform, clear of its lamps down the middle.
    for (k, v) in [OUTER, HALF, -HALF, -OUTER].into_iter().enumerate() {
        let desk = f.at(-6.0, v);
        net.desks.push(([block(desk[0]), h + 2, block(desk[2])], name.to_string(), first_ref + k as u32));
    }
    let wide = (-OUTER - APRON, TERMINUS_WIDTH - OUTER - APRON);
    let level = (wide.0 + beside.min(0.0), wide.1 + beside.max(0.0));

    // Two platforms between the tracks and one across their ends; roofed from the buffers out, as a terminus is.
    let (along, roof) = ((0.0, platform_end), Some((4.0, 60.0)));
    let islands = [Island::between(1.0, along, roof), Island::between(-1.0, along, roof), Island::head(OUTER + 3.0)];
    f.ground(w, (-12.0, port_at), wide, level, &islands);
    port
}

/// The level ground a station takes up, as a box the lines of other stations keep out of:
/// (min x, min z, max x, max z).
pub fn footprint(at: V2, a: V2, terminus: bool) -> [f64; 4] {
    if terminus {
        return footprint_terminus(at, a, terminus_port());
    }
    // A through station is wide enough for a bay platform's track out to its port.
    footprint_between(at, a, 1.0 - through_port(), through_port() - 1.0, BAY_PORT_SIDE + 8.0)
}

/// The same for a terminus' half with its port `port` from its buffers.
pub fn footprint_terminus(at: V2, a: V2, port: f64) -> [f64; 4] {
    footprint_between(at, a, -40.0, port - 1.0, 48.0)
}

/// The same for an overtaking station with its ports `port` from its middle.
pub fn footprint_of(at: V2, a: V2, port: f64, across: f64) -> [f64; 4] {
    footprint_between(at, a, 1.0 - port, port - 1.0, across)
}

/// The same for a branch terminus.
pub fn footprint_end(at: V2, a: V2) -> [f64; 4] {
    footprint_between(at, a, -40.0, end_port() - 1.0, 48.0)
}

fn footprint_between(at: V2, a: V2, u0: f64, u1: f64, across: f64) -> [f64; 4] {
    let r = a.right();
    let corners: Vec<V2> = [(u0, -across), (u0, across), (u1, -across), (u1, across)]
        .iter()
        .map(|&(u, v)| at.add(a.scale(u)).add(r.scale(v)))
        .collect();
    [
        corners.iter().map(|c| c.x).fold(f64::MAX, f64::min),
        corners.iter().map(|c| c.z).fold(f64::MAX, f64::min),
        corners.iter().map(|c| c.x).fold(f64::MIN, f64::max),
        corners.iter().map(|c| c.z).fold(f64::MIN, f64::max),
    ]
}

/// Distance from a through station's middle to its ports, and from a terminus' buffers to its:
/// multiples of the lattice lines are routed on. Drawn for platforms of 96 blocks; longer ones
/// move the ports out as far.
pub fn through_port() -> f64 {
    208.0 + longer((platform() - 96.0) / 2.0)
}
pub fn terminus_port() -> f64 {
    terminus_port_for(platform())
}
/// The same for a terminus' half with platforms `platform` long.
pub fn terminus_port_for(platform: f64) -> f64 {
    336.0 + longer(platform - 96.0)
}
/// Platforms of the terminus' half the high-speed line ends at: as long as at its own stations, for the same trains.
pub fn fast_terminus_platform() -> f64 {
    lengths().fast_platform.max(platform())
}
/// How far inside its port a station's entry signal stands.
pub const ENTRY_INSIDE: f64 = 12.0;
// From an entry signal to the first switch behind it: on German lines a median 370 m (measured on OpenStreetMap,
// lines 5919 and 6340); the map is built at about a quarter of that, 96 blocks, whatever the platforms' length.
/// Width of a terminus' level ground, and so the distance between two side by side: a multiple of
/// the lattice lines are routed on, with room beside the stabling tracks.
pub const TERMINUS_WIDTH: f64 = 64.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_longer_sway_is_taken_faster() {
        // The high-speed line's crossover: about 420 blocks of radius.
        assert_eq!(sway_speed(LINE_CROSSOVER, TRACK_SPACING), 50);
        // A side track's switch, tight: the lowest Zs 3.
        // The loop of an overtaking station leaving the high-speed line.
        assert_eq!(sway_speed(LINE_SWITCH, TRACK_SPACING), 50);
        // A side track at a through station of a local line, tight: the lowest Zs 3.
        assert_eq!(sway_speed(SWITCH, OUTER - HALF), 20);
        // A crossover of 1:18.5 switches, 1200 m of radius, at 90 km/h and more: the highest digit.
        assert_eq!(sway_speed(240.0, TRACK_SPACING), 90);
    }

    #[test]
    fn the_entry_signals_of_a_station_show_a_zs_3_for_the_side_track_alone() {
        let (mut net, mut works) = (Net::default(), Works::default());
        overtaking(&mut net, &mut works, V2::new(0.0, 0.0), V2::new(1.0, 0.0), 64, OVERTAKING_HALF + 16.0);
        let entries: Vec<_> = net
            .features
            .iter()
            .filter(|f| f.tags.iter().any(|(k, v)| *k == "railway:signal:combined:function" && v == "entry"))
            .collect();
        assert_eq!(entries.len(), 2);
        for f in entries {
            assert!(f.tags.iter().any(|(k, v)| *k == "cmr:zs3" && v == "diverging"));
        }
        let exits: Vec<_> = net
            .features
            .iter()
            .filter(|f| f.tags.iter().any(|(k, v)| *k == "railway:signal:combined:function" && v == "exit"))
            .collect();
        // One out of each line track, onto the other track as well, and one out of each side track, always slow.
        assert_eq!(exits.len(), 4);
        let has = |f: &&crate::net::Feature, key: &str| f.tags.iter().any(|(k, _)| *k == key);
        assert_eq!(exits.iter().filter(|f| has(f, "railway:signal:wrong_road") && has(f, "cmr:zs3")).count(), 2);
        assert_eq!(exits.iter().filter(|f| has(f, "railway:signal:speed_limit") && !has(f, "cmr:zs3")).count(), 2);
    }
}

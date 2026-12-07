//! From a survey to a network: where stations stand, which line joins them, and everything
//! that is built for it.

use crate::geom::{tangents, V2};
use crate::line::{self, Kind, Profile};
use crate::net::{tags, Net, Role, Signal, System, TRACK_SPACING};
use crate::route;
use crate::station::{self, Port};
use crate::survey::Survey;
use crate::works::{self, Works};

/// The lattice stations stand on and lines are routed over, in blocks.
const CELL: i32 = 16;
/// Steepest gradient of a line.
const GRADE: f64 = 0.03;
/// Radius of a line's curves where there is room, in blocks. Measured on German lines
/// (OpenStreetMap, 2026-12): an old main line bends no tighter than about 1 km, a high-speed
/// line no tighter than about 4 km; the map is built at about a quarter of that.
const RADIUS: f64 = 240.0;
/// How far a line looks either way to even out the ground under it.
const WINDOW: usize = 48;
/// Blocks between the points of a track as written.
const POINT_SPACING: usize = 4;
/// The strip of ground a station is looked for on: half its length and half its width.
const SITE_LENGTH: i32 = 144;
const SITE_WIDTH: i32 = 32;
/// Most the ground may rise and fall across a station's site; the rest is cut and filled.
const SITE_RELIEF: i32 = 20;
/// How far a station keeps from the edge of the surveyed area.
const MARGIN: f64 = 420.0;

const NAMES: [&str; 36] = [
    "Neustadt", "Steinbach", "Waldheim", "Lindenau", "Rosenthal", "Eichfeld", "Hohenberg", "Altenau", "Birkenfeld",
    "Kirchberg", "Talheim", "Seedorf", "Bergfelde", "Mühlhausen", "Erlenbach", "Grünau", "Hasselfeld", "Kaltenbrunn",
    "Lauterbach", "Marienthal", "Oberhof", "Ilmenrode", "Rabenstein", "Sonnewalde", "Tannroda", "Ulrichshall",
    "Wiesenau", "Zellbach", "Buchholz", "Dornstedt", "Falkenried", "Gernrode", "Hainichen", "Ostermark", "Pfaffroda",
    "Schwarzbach",
];

pub struct Options {
    pub stations: usize,
    /// Least distance between two stations.
    pub spacing: f64,
    /// Places beyond the stations of the main network that get a branch line each, ending there:
    /// the main network is the same with them or without.
    pub branches: usize,
    /// Stations with platforms on the high-speed line between its termini (as Montabaur or Limburg Süd), in place
    /// of some of its overtaking stations.
    pub fast_stations: usize,
}

/// Names of the high-speed line's own stations, which stand away from the towns of the other lines.
const FAST_NAMES: [&str; 8] = ["Hohenau Süd", "Kammerforst", "Rabenhain", "Sonnenfeld", "Weidenthal", "Fichtenberg", "Auental", "Steinfurt"];

/// What further place names are put together from, once the lists above are used up: a first part and an ending.
const FIRST_PARTS: [&str; 48] = [
    "Wald", "Stein", "Linden", "Eichen", "Birken", "Kirch", "Mühl", "Hohen", "Alten", "Neuen", "Ober", "Unter", "Groß",
    "Klein", "Schön", "Weißen", "Schwarzen", "Roten", "Grün", "Falken", "Raben", "Adlers", "Hirsch", "Wolfs", "Bären",
    "Fuchs", "Buchen", "Tannen", "Erlen", "Weiden", "Ulmen", "Königs", "Herzogs", "Grafen", "Bischofs", "Kloster",
    "Markt", "Sonnen", "Winter", "Sommer", "Lauter", "Kalten", "Silber", "Gold", "Eisen", "Kupfer", "Wiesen", "Rosen",
];
const ENDINGS: [&str; 25] = [
    "berg", "bach", "feld", "heim", "hausen", "dorf", "stedt", "rode", "au", "tal", "burg", "brunn", "furt", "hain",
    "walde", "see", "stein", "kirchen", "hofen", "ried", "brück", "leben", "born", "eck", "hagen",
];

/// Every place name the planner has, each once: the fixed list first, as networks planned before were named, then
/// each first part with each ending, in an order that changes both from one name to the next. Names of the
/// high-speed line's stations are left out, with or without their "Süd".
fn place_names() -> &'static [&'static str] {
    static ALL: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    ALL.get_or_init(|| {
        let mut all: Vec<&'static str> = NAMES.to_vec();
        let mut taken: std::collections::HashSet<String> = NAMES.iter().map(|n| n.to_string()).collect();
        taken.extend(FAST_NAMES.iter().map(|n| n.trim_end_matches(" Süd").to_string()));
        let (parts, endings) = (FIRST_PARTS.len(), ENDINGS.len());
        for k in 0..parts * endings {
            let (first, ending) = (FIRST_PARTS[k % parts], ENDINGS[(k / parts + k % parts) % endings]);
            // No "Steinstein" or "Kirchkirchen".
            if first.to_lowercase().starts_with(&ending[..ending.len().min(4)]) {
                continue;
            }
            let name = format!("{first}{ending}");
            if taken.insert(name.clone()) {
                all.push(name.leak());
            }
        }
        all
    })
}

/// The `i`th station's name. No two differ only in their number: past the last name the planner has, which takes
/// over a thousand stations, a name comes again with a number that no earlier one bears.
fn place_name(i: usize) -> &'static str {
    let all = place_names();
    match i / all.len() {
        0 => all[i],
        round => format!("{} {}", all[i % all.len()], round + 1).leak(),
    }
}

/// The name of the high-speed line's `i`th own station. Past the fixed list they are place names from the far end
/// of the planner's, with "Süd", which no other station's name ends in.
fn fast_name(i: usize) -> String {
    let all = place_names();
    match i.checked_sub(FAST_NAMES.len()) {
        None => FAST_NAMES[i].to_string(),
        Some(j) if j < all.len() - NAMES.len() => format!("{} Süd", all[all.len() - 1 - j]),
        Some(j) => format!("{} Süd {}", all[all.len() - 1 - j % all.len()], j / all.len() + 2),
    }
}

pub struct Summary {
    pub stations: Vec<(String, i32, i32, i32)>,
    /// Per line: what it joins, length, bridges as (blocks, count), tunnels as (blocks, count).
    pub lines: Vec<(String, usize, (usize, usize), (usize, usize))>,
    /// What the plan had to leave out, and why.
    pub notes: Vec<String>,
    /// Bridges (true) and tunnels: length, middle, and both ends as (x, z).
    pub structures: Vec<(bool, usize, (i32, i32, i32), [(i32, i32); 2])>,
}

#[derive(Clone)]
struct Site {
    name: &'static str,
    at: V2,
    /// The axis the site's strip of level ground lies along.
    along: V2,
    h: i32,
    relief: i32,
}

/// The strip of ground along `along` through `at` as a station's site, if it is dry and level
/// enough.
fn strip(s: &Survey, at: V2, along: V2) -> Option<Site> {
    let across = along.right();
    let (mut lo, mut hi, mut sum, mut n) = (f64::MAX, f64::MIN, 0.0, 0);
    for u in (-SITE_LENGTH..=SITE_LENGTH).step_by(16) {
        for v in (-SITE_WIDTH..=SITE_WIDTH).step_by(16) {
            let p = at.add(along.scale(u as f64)).add(across.scale(v as f64));
            if !s.contains(p.x, p.z, 0.0) || s.water(p.x, p.z) {
                return None;
            }
            let g = s.ground(p.x, p.z);
            lo = lo.min(g);
            hi = hi.max(g);
            sum += g;
            n += 1;
        }
    }
    let relief = (hi - lo) as i32;
    (relief <= SITE_RELIEF).then(|| Site { name: "", at, along, h: (sum / n as f64).round() as i32, relief })
}

/// The site turned the way the line passes it, where the ground allows that as well: a line
/// that meets a station across its tracks has to loop around to enter it.
fn turned(s: &Survey, site: Site, dir: V2) -> Site {
    let across = site.along.right();
    if dir.dot(across).abs() <= dir.dot(site.along).abs() {
        return site;
    }
    match strip(s, site.at, V2::new(across.x.abs(), across.z.abs())) {
        // Its height stays: the stations were chosen to be within a gradient's reach of each other.
        Some(other) => Site { h: site.h, name: site.name, ..other },
        None => site,
    }
}

/// The flattest dry places for stations, at least `spacing` apart and close enough in height
/// for a line between any two.
fn sites(s: &Survey, o: &Options) -> Vec<Site> {
    let mut all = Vec::new();
    let first = |min: i32| (min as f64 + MARGIN).div_euclid(32.0) as i32 * 32 + 32;
    let mut z = first(s.min_z);
    while s.contains(s.min_x as f64 + MARGIN, z as f64, MARGIN) {
        let mut x = first(s.min_x);
        while s.contains(x as f64, z as f64, MARGIN) {
            // A station is a long strip; it may lie along either axis.
            for along in [V2::new(1.0, 0.0), V2::new(0.0, 1.0)] {
                all.extend(strip(s, V2::new(x as f64, z as f64), along));
            }
            x += 32;
        }
        z += 32;
    }
    all.sort_by(|a, b| a.relief.cmp(&b.relief).then(a.at.x.total_cmp(&b.at.x)).then(a.at.z.total_cmp(&b.at.z)));
    let mut chosen: Vec<Site> = Vec::new();
    for site in all {
        let fits = chosen.iter().all(|c| {
            let d = c.at.sub(site.at).len();
            d >= o.spacing && ((c.h - site.h).abs() as f64) <= 0.5 * GRADE * (d - 500.0)
        });
        if fits {
            chosen.push(site);
            if chosen.len() == o.stations {
                break;
            }
        }
    }
    chosen
}

/// Orders `sites` for a line from `start` to `end` through all of them: turns stretches around
/// as long as that shortens it, so it neither doubles back nor crosses itself.
fn untangle(sites: &mut [Site], start: V2, end: V2) {
    let at = |s: &[Site], i: isize| if i < 0 { start } else if i as usize >= s.len() { end } else { s[i as usize].at };
    let leg = |s: &[Site], i: isize, j: isize| at(s, i).sub(at(s, j)).len();
    let mut shorter = true;
    while shorter {
        shorter = false;
        for a in 0..sites.len() as isize {
            for b in a + 1..sites.len() as isize {
                let before = leg(sites, a - 1, a) + leg(sites, b, b + 1);
                let after = leg(sites, a - 1, b) + leg(sites, a, b + 1);
                if after + 1e-6 < before {
                    sites[a as usize..=b as usize].reverse();
                    shorter = true;
                }
            }
        }
    }
}

fn across(mut sites: Vec<Site>) -> Vec<Site> {
    let mut far = (0, 0, -1.0);
    for i in 0..sites.len() {
        for j in i + 1..sites.len() {
            let d = sites[i].at.sub(sites[j].at).len();
            if d > far.2 {
                far = (i, j, d);
            }
        }
    }
    let (from, dir) = (sites[far.0].at, sites[far.1].at.sub(sites[far.0].at).norm());
    sites.sort_by(|a, b| a.at.sub(from).dot(dir).total_cmp(&b.at.sub(from).dot(dir)));
    sites
}

/// `axis`, turned to point the way `dir` goes.
fn facing(axis: V2, dir: V2) -> V2 {
    if axis.dot(dir) < 0.0 {
        axis.scale(-1.0)
    } else {
        axis
    }
}

fn snap(p: V2) -> V2 {
    let c = CELL as f64;
    V2::new((p.x / c).round() * c, (p.z / c).round() * c)
}

/// The two tracks of a line along `pts`, from one station's port to the next one's, with
/// block and distant signals.
/// `etcs_ends`: whether ETCS ends at `from`, at `to`: where the line runs into a terminus, the trains go back to PZB.
#[allow(clippy::too_many_arguments)]
fn tracks(net: &mut Net, pts: &[V2], prof: &Profile, from: &Port, to: &Port, line_ref: &str, class: &Class, etcs_ends: [bool; 2]) {
    let n = pts.len();
    let tan = tangents(pts);
    for forward in [true, false] {
        // The track on the right of each direction of travel.
        let side = if forward { 1.0 } else { -1.0 };
        let point = |i: usize| {
            let p = pts[i].add(tan[i].right().scale(side * TRACK_SPACING / 2.0));
            [p.x, prof.y[i], p.z]
        };
        // One track from station to station, over its bridges and through its tunnels: a joint
        // on a gradient would get an anchor off the track's height, and a kink with it.
        let mut order: Vec<usize> = (0..n).step_by(POINT_SPACING).collect();
        if *order.last().unwrap() != n - 1 {
            order.push(n - 1);
        }
        if !forward {
            order.reverse();
        }
        let (start, end) = if forward { (from.out_id, to.in_id) } else { (to.out_id, from.in_id) };
        let course = order.iter().map(|&i| point(i)).collect();
        let track = net.track(tags(&[("railway", "rail"), ("usage", "main"), ("ref", line_ref)]), course, start, end);
        // Main signals by distance travelled: block signals, then the entry signal of the station
        // ahead, which stands a little inside it.
        let entry = n as f64 + station::ENTRY_INSIDE;
        let mains: Vec<f64> =
            (1..).map(|k| k as f64 * class.block).take_while(|&d| d < n as f64 - class.block / 2.0).collect();
        let index = |d: f64| {
            let i = (d.max(0.0) as usize).min(n - 1);
            if forward { i } else { n - 1 - i }
        };
        let at = |d: f64| point(index(d));
        // Numbered as block signals are: odd one way, even the other.
        let number = |k: usize| format!("{}", 2 * k + if forward { 1 } else { 2 });
        let mut before = 0.0;
        for (k, &d) in mains.iter().chain([&entry]).enumerate() {
            let block = k < mains.len();
            if block {
                // A signal announces the next one when that stands within braking distance.
                let next = mains.get(k + 1).copied().unwrap_or(entry);
                let role = if next - d <= class.braking + 1.0 { Role::Combined("block") } else { Role::Main("block") };
                // Closer to it than the braking distance, as the short blocks of a line under ETCS: a white light says so.
                let shortened = matches!(role, Role::Combined(_)) && next - d < 0.95 * class.braking;
                net.signal(track, at(d), false, Signal { shortened, ..Signal::new(class.system, role, &number(k)) });
            }
            // Otherwise a distant signal of its own does, a braking distance before.
            if d - before > class.braking + 1.0 && d - class.braking > 16.0 {
                let name = if block { format!("V{}", number(k)) } else { "Va".to_string() };
                net.signal(track, at(d - class.braking), false, Signal::new(class.system, Role::Distant, &name));
                // Its beacons, at 100, 175 and 250 m in life.
                for (sign, back) in NE3 {
                    if d - class.braking - back > 8.0 {
                        net.board(track, at(d - class.braking - back), false, "railway:signal:distant", sign, None);
                    }
                }
            }
            // Where the main signal cannot be seen from half a braking distance, round a tight bend or out of a tunnel,
            // a distant signal repeater shows the driver again what is coming, that far before it. Not in the short
            // blocks of the high-speed line: the signal before stands close enough to be read again.
            let repeat = d - class.braking / 2.0;
            if d - before >= REPEAT_FROM * class.braking && !in_sight(&at, &|d: f64| prof.kind[index(d)] == Kind::Tunnel, d, class.braking / 2.0) {
                let name = if block { format!("V{}", number(k)) } else { "Va".to_string() };
                net.signal(track, at(repeat), false, Signal::new(class.system, Role::Repeater, &name));
            }
            before = d;
        }
        if class.etcs {
            // ETCS level 1: a balise group a little before each main signal gives a train its authority from there.
            // The first, just out of the station behind, gives it to a train leaving there; into a terminus, one before
            // its entry signal ends ETCS.
            let ends_ahead = etcs_ends[if forward { 1 } else { 0 }];
            net.balise(track, at(BALISE_OUT), false, false);
            for &d in &mains {
                net.balise(track, at(d - BALISE_BEFORE), false, false);
            }
            net.balise(track, at(n as f64 - BALISE_BEFORE), false, ends_ahead);
            // ETCS level 2 over it: radio block centres beside the one track, so close that their areas overlap across
            // the stations between the legs. Under them the signals go dark for trains in full supervision.
            if forward {
                let count = (n as f64 / RBC_SPACING).ceil().max(1.0);
                for k in 0..count as usize {
                    net.rbc(track, at((k as f64 + 0.5) * n as f64 / count));
                }
            }
        }
        boards(net, track, n, line_ref, class, forward, &at);
    }
}

/// Blocks a balise group lies before the main signal it gives the authority at.
const BALISE_BEFORE: f64 = 6.0;
/// Blocks out of the station behind of the first balise group of a high-speed leg.
const BALISE_OUT: f64 = 12.0;
/// Most blocks along a high-speed leg between its radio block centres. Each serves 1024 blocks around it in CMR: half
/// this, and half a station on the high-speed line beyond the leg's end, stay inside that.
const RBC_SPACING: f64 = 1200.0;

/// Share of the braking distance a block must have at least for a distant signal repeater in it.
const REPEAT_FROM: f64 = 0.75;

/// How far beside the track ahead a driver's view of a signal may pass: over the bed and its slopes; further out,
/// a cutting's side or the trees hide it.
const SIGHT_CLEAR: f64 = 6.0;

/// Whether a signal at `d` along a track (`at` its point by distance) is in sight from `far` before it: the line of
/// sight passes no further than `SIGHT_CLEAR` from the track between, and that does not run through a tunnel.
fn in_sight(at: &dyn Fn(f64) -> [f64; 3], tunnel: &dyn Fn(f64) -> bool, d: f64, far: f64) -> bool {
    let flat = |p: [f64; 3]| V2::new(p[0], p[2]);
    let (from, signal) = (flat(at(d - far)), flat(at(d)));
    let along = signal.sub(from);
    if along.len() < 1.0 {
        return true;
    }
    let dir = along.norm();
    let mut y = 4.0;
    while y < far {
        let q = flat(at(d - y)).sub(from);
        if q.cross(dir).abs() > SIGHT_CLEAR || tunnel(d - y) {
            return false;
        }
        y += 4.0;
    }
    true
}

/// The beacons before a distant signal standing on its own (Ne 3), blocks before it.
const NE3: [(&str, f64); 3] = [("ne3_1", 25.0), ("ne3_2", 44.0), ("ne3_3", 62.0)];
/// Blocks between hectometre posts: 100 m.
const HECTOMETRE: f64 = 25.0;
/// The open line long enough for the network's neutral section or slow zone, in blocks.
const LONG_LEG: usize = 900;

/// The line a track of `line_ref` belongs to, for its kilometres: the legs of a line count on
/// from one another, each branch line from its own start.
fn line_of(line_ref: &str) -> String {
    if line_ref.starts_with('3') { line_ref.to_string() } else { line_ref[..1].to_string() }
}

/// The boards of a leg of open line of `n` blocks, along one of its tracks, the point `d` blocks
/// on given by `at`: hectometre posts on the right of the first track; once in the network a
/// neutral section of the overhead line (El 1v, El 1, El 2) on the high-speed line and one where
/// pantographs come down (El 3, El 4, El 5) on a local line; an LZB board where the high-speed
/// line begins; and a slow zone (Lf 1, start and end board) on a local line.
fn boards(net: &mut Net, track: usize, n: usize, line_ref: &str, class: &Class, forward: bool, at: &dyn Fn(f64) -> [f64; 3]) {
    let electricity = "railway:signal:electricity";
    if forward {
        let line = line_of(line_ref);
        let km0 = *net.chainage.get(&line).unwrap_or(&0.0);
        let mut d = HECTOMETRE - km0 % HECTOMETRE;
        while d < n as f64 - 2.0 {
            // Kilometre and hectometre, 4 m to the block.
            let hm = ((km0 + d) * 4.0 / 100.0).round() as i64;
            net.board(track, at(d), false, "railway:signal:milestone", "hekto", Some(&format!("{} {}", hm / 10, hm % 10)));
            d += HECTOMETRE;
        }
        net.chainage.insert(line, km0 + n as f64);
    }
    let mid = n as f64 / 2.0;
    let fast = class.braking == FAST.braking && class.system == FAST.system && class.radius == FAST.radius;
    if fast && forward && net.once.insert("lzb") {
        net.board(track, at(30.0), false, "railway:signal:train_protection", "lzb", Some("LZB"));
    }
    if n > LONG_LEG {
        // The first long leg gets it, for either way: the second way follows right after the first.
        let mut mine = |first: &'static str, second: &'static str| {
            if forward { net.once.insert(first) } else { net.once.contains(first) && net.once.insert(second) }
        };
        let zone: Option<[(&str, f64); 3]> = if fast && mine("neutral", "neutral back") {
            Some([("el1v", -60.0), ("el1", 0.0), ("el2", 20.0)])
        } else if !fast && class.system == System::Hv && mine("pantograph", "pantograph back") {
            Some([("el3", -60.0), ("el4", 0.0), ("el5", 20.0)])
        } else {
            None
        };
        if let Some(zone) = zone {
            // The same stretch of the leg for either way: d counts along the way of travel.
            let mid = if forward { mid } else { n as f64 - mid };
            for (sign, off) in zone {
                net.board(track, at(mid + off), false, electricity, sign, None);
            }
        } else if !fast && class.system == System::Ks && forward && net.once.insert("slow") {
            let start = mid - 40.0;
            net.board(track, at(start - class.braking), false, "railway:signal:speed_limit", "lf1", Some("6"));
            net.board(track, at(start), false, "railway:signal:speed_limit", "lf5", Some("A"));
            net.board(track, at(start + 80.0), false, "railway:signal:speed_limit", "lf5", Some("E"));
        }
    }
}

/// The ends of tracks no other track goes on from: a buffer stop with its Sh 2, and an El 6 a
/// little before it where the contact wire ends.
pub fn buffers(net: &mut Net) {
    let mut uses: std::collections::HashMap<u64, usize> = std::collections::HashMap::new();
    for t in &net.tracks {
        for (id, _) in &t.nodes {
            *uses.entry(*id).or_default() += 1;
        }
    }
    for k in 0..net.tracks.len() {
        let t = &net.tracks[k];
        let len: f64 = t.pts.windows(2).map(|w| ((w[1][0] - w[0][0]).powi(2) + (w[1][2] - w[0][2]).powi(2)).sqrt()).sum();
        let ends = [(t.nodes[0].0, false), (t.nodes[1].0, true)];
        for (id, at_end) in ends {
            if uses.get(&id) != Some(&1) || len < 24.0 {
                continue;
            }
            let pts = &net.tracks[k].pts;
            let (end, before) = if at_end { (pts[pts.len() - 1], pts[pts.len() - 2]) } else { (pts[0], pts[1]) };
            let dir = [end[0] - before[0], end[2] - before[2]];
            let l = (dir[0] * dir[0] + dir[1] * dir[1]).sqrt().max(1e-9);
            let past = [end[0] + dir[0] / l, end[1], end[2] + dir[1] / l];
            // Trains run toward the end: the way the track is drawn at its last point, against it at its first.
            let backward = !at_end;
            net.board(k, past, backward, "railway:signal:minor", "sh2", None);
            if let Some(f) = net.features.last_mut() {
                for (key, value) in f.tags.iter_mut() {
                    if *key == "railway:signal:position" {
                        *value = "in_track".to_string();
                    }
                }
            }
            let end = if at_end { len } else { 0.0 };
            let first = net.tracks[k].pts[0];
            if let Some(p) = net.along_track(k, &first, if at_end { end - 10.0 } else { 10.0 }) {
                net.board(k, p, backward, "railway:signal:electricity", "el6", None);
            }
        }
    }
}

/// What sets one kind of line apart from another.
struct Class {
    radius: f64,
    grade: f64,
    /// How far the line looks either way to even out the ground under it.
    window: usize,
    /// What bridges, tunnels and water cost the route, against open line on level ground.
    structure_cost: f64,
    water_cost: f64,
    /// What a change of heading costs the route, in lattice cells of open line: a high-speed line
    /// would rather run on straight, for its stations.
    turn_cost: f64,
    /// Whether the line has noise barriers where it passes a station's town.
    barriers: bool,
    system: System,
    /// Whether the line has ETCS level 1: a balise group before each of its main signals.
    etcs: bool,
    /// Blocks between block signals, and from a distant signal to its main signal.
    block: f64,
    braking: f64,
}

/// The line from station to station: it follows the ground and bends where that saves building.
/// An older line: H/V signals, blocks of 2 km in life and distant signals of their own 1 km
/// before each main signal, as measured.
const LOCAL: Class = Class { radius: RADIUS, grade: GRADE, window: WINDOW, structure_cost: 4.0, water_cost: 2.0, turn_cost: 0.3, barriers: false, system: System::Hv, etcs: false, block: 512.0, braking: 256.0 };
/// A second local line, on the far side of the high-speed line: Ks signals, so that the map has
/// areas of both systems.
const LOCAL_KS: Class = Class { system: System::Ks, ..LOCAL };
/// A branch line: one track, tighter curves.
const BRANCH: Class = Class { radius: 160.0, ..LOCAL };
/// The high-speed line between the two termini: wide curves, gentle gradients, and it would
/// rather bridge and tunnel than turn. Ks signals, each announcing the next.
const FAST: Class = Class { radius: 800.0, grade: 0.02, window: 128, structure_cost: 1.5, water_cost: 1.0, turn_cost: 4.0, barriers: true, system: System::Ks, etcs: true, block: 128.0, braking: 256.0 };
/// How far from a station a high-speed line is walled against its noise.
const EARSHOT: f64 = 700.0;
/// How far one line keeps from another, in lattice cells.
const CLEAR: i32 = 2;

/// Where a line ends: the middle between its tracks, the way out of the station, its height.
type End = (V2, V2, i32);

/// A line's course and heights from one end to the other, keeping out of `blocked`.
fn course(s: &Survey, from: End, to: End, class: &Class, blocked: &dyn Fn(f64, f64) -> bool) -> Result<(Vec<V2>, Profile), String> {
    let path = path_of(s, from, to, class, blocked)?;
    shape(s, &path, from.2, to.2, class)
}

/// The lattice points a line passes from one end to the other.
fn path_of(s: &Survey, from: End, to: End, class: &Class, blocked: &dyn Fn(f64, f64) -> bool) -> Result<Vec<V2>, String> {
    // Straights between two bends long enough for both to take the full radius.
    let min_run = (0.4 * class.radius / CELL as f64).ceil() as u32;
    let cfg = route::Cfg {
        cell: CELL,
        min_run,
        grade: class.grade,
        structure_cost: class.structure_cost,
        water_cost: class.water_cost,
        turn_cost: class.turn_cost,
    };
    let lattice = |p: V2| (p.x as i32, p.z as i32);
    let (h0, h1) = (route::heading(from.1), route::heading(to.1.scale(-1.0)));
    route::route(s, lattice(from.0), h0, lattice(to.0), h1, &cfg, blocked).ok_or_else(|| "no way through the terrain".to_string())
}

/// A line's course along lattice points `path`, and its heights from `h0` to `h1`.
fn shape(s: &Survey, path: &[V2], h0: i32, h1: i32, class: &Class) -> Result<(Vec<V2>, Profile), String> {
    let pts = line::centreline(path, class.radius);
    let prof = line::profile(s, &pts, h0 as f64, h1 as f64, class.grade, class.window)?;
    Ok((pts, prof))
}

/// A station on a high-speed line: what it is, its middle, the way the line runs, its height,
/// and how far its ports lie from the middle.
struct Stop {
    kind: StopKind,
    at: V2,
    dir: V2,
    h: i32,
    port: f64,
    /// Which of the places along the line, every `STOP_EVERY`, it stands for.
    place: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum StopKind {
    Overtaking,
    Crossover,
    /// A station with platforms, which trains may stop at or pass.
    Station,
}

impl StopKind {
    fn name(self) -> &'static str {
        match self {
            StopKind::Overtaking => "Überholbahnhof",
            StopKind::Crossover => "Überleitstelle",
            StopKind::Station => "Bahnhof",
        }
    }

    /// From its middle to the far end of its switches.
    fn half(self) -> f64 {
        match self {
            StopKind::Overtaking => station::OVERTAKING_HALF,
            StopKind::Crossover => station::CROSSOVER_HALF,
            StopKind::Station => station::fast_station_half(),
        }
    }
}

/// Blocks along a high-speed line from one of its stations to the next: a crossover station about every 5 km in
/// life (Köln–Rhein/Main, Nürnberg–Ingolstadt), at the map's quarter scale.
const STOP_EVERY: f64 = 800.0;
/// Every so many of them is an overtaking station, every 3200 blocks as before; the others are crossover stations.
const OVERTAKING_EVERY: usize = 4;
/// Straight track at least between the ports of two stations on a high-speed line, for the heights between.
const STOP_GAP: f64 = 200.0;

/// The high-speed line from `from` to `to`, kept out of `boxes`, in legs between stations on the
/// way: every `STOP_EVERY` blocks along it a crossover station, every `OVERTAKING_EVERY`th an overtaking station.
/// The line is routed once; each station takes one of its straights near where it is due, long
/// enough for the station and for the curves either side, on dry ground near the line's height
/// there. The legs between are the routed line cut at the stations, so the line keeps its course.
fn fast_line(
    s: &Survey,
    from: End,
    to: End,
    boxes: &[[f64; 4]],
    fast_stations: usize,
    notes: &mut Vec<String>,
) -> Result<(Vec<(Vec<V2>, Profile)>, Vec<Stop>), String> {
    let blocked = |x: f64, z: f64| !s.contains(x, z, 64.0) || boxes.iter().any(|b| x > b[0] && z > b[1] && x < b[2] && z < b[3]);
    let path = path_of(s, from, to, &FAST, &blocked)?;
    let whole = shape(s, &path, from.2, to.2, &FAST)?;
    // The straights of the path: first and last point of each, and how far along the path its
    // middle lies.
    let mut along = vec![0.0];
    for w in path.windows(2) {
        along.push(along.last().unwrap() + w[1].sub(w[0]).len());
    }
    let length = *along.last().unwrap();
    let mut straights: Vec<(usize, usize)> = Vec::new();
    let mut start = 0;
    for i in 1..path.len() {
        let same = i + 1 < path.len() && path[i + 1].sub(path[i]).sub(path[i].sub(path[i - 1])).len() < 1e-6;
        if !same {
            straights.push((start, i));
            start = i;
        }
    }
    let count = (length / STOP_EVERY).floor() as usize;
    // Which of the places along the line get a station with platforms: spread evenly over them. More than there
    // are places makes every place one.
    let wanted = fast_stations.min(count);
    let stations: std::collections::HashSet<usize> =
        (1..=wanted).map(|i| ((i as f64 * (count + 1) as f64 / (wanted + 1) as f64).round() as usize).clamp(1, count)).collect();
    if fast_stations > count {
        notes.push(format!("the high-speed line has room for {count} station(s) on the way, not {fast_stations}"));
    }
    // Each kind in turn takes the straights it needs near where it is due: the stations with platforms first, which
    // need the longest, then the overtaking stations, then the crossover stations in the gaps; none closer to another
    // than `STOP_GAP`. A station looks along all the line, the straights nearest where it is due first: it needs a
    // long one on level ground, which a line may have in only a few places.
    let index_at = |target: f64| along.partition_point(|&d| d < target).min(path.len() - 1);
    let reach = length / (2 * (count + 1)) as f64;
    // Placed so far: the stop, the path's index at its back and front port, and the reach of its straight track
    // either way (its ports and the bends), which another keeps clear of.
    let mut placed: Vec<(Stop, usize, usize)> = Vec::new();
    let mut taken: Vec<(usize, usize)> = Vec::new();
    let mut owed = 0;
    for phase in [StopKind::Station, StopKind::Overtaking, StopKind::Crossover] {
        for j in 1..=count {
            let kind = if stations.contains(&j) {
                StopKind::Station
            } else if j % OVERTAKING_EVERY == 2 {
                StopKind::Overtaking
            } else {
                StopKind::Crossover
            };
            // A station or overtaking station that found no room is made up by a crossover station there.
            let due = kind == phase || phase == StopKind::Crossover && owed_at(&placed, j, &stations, OVERTAKING_EVERY);
            if !due || placed_at(&placed, j) {
                continue;
            }
            let target = length * j as f64 / (count + 1) as f64;
            let reach = if phase == StopKind::Station { f64::INFINITY } else { reach };
            let half = phase.half();
            let bend = if phase == StopKind::Crossover { CROSSOVER_BEND } else { STOP_BEND };
            let mut near: Vec<&(usize, usize)> = straights
                .iter()
                .filter(|(a, b)| ((along[*a] + along[*b]) / 2.0 - target).abs() <= reach + (along[*b] - along[*a]) / 2.0)
                .collect();
            near.sort_by(|x, y| ((along[x.0] + along[x.1]) / 2.0 - target).abs().total_cmp(&((along[y.0] + along[y.1]) / 2.0 - target).abs()));
            let mut found = None;
            let mut why = "no straight long enough";
            for &&(a, b) in &near {
                let step = path[a + 1].sub(path[a]);
                let port_steps = ((half + 32.0) / step.len()).ceil() as usize;
                let bend_steps = (bend / step.len()).ceil() as usize;
                let gap_steps = (STOP_GAP / step.len()).ceil() as usize;
                if b - a < 2 * (port_steps + bend_steps) {
                    continue;
                }
                // As near where it is due as the straight allows, else in its middle; clear of the others.
                let (lo, hi) = (a + port_steps + bend_steps, b - port_steps - bend_steps);
                for k in [index_at(target).clamp(lo, hi), (lo + hi) / 2] {
                    if taken.iter().any(|&(s0, s1)| k + port_steps + gap_steps > s0 && s1 + gap_steps > k - port_steps) {
                        why = "too near another station";
                        continue;
                    }
                    let (at, dir, port) = (path[k], step.norm(), port_steps as f64 * step.len());
                    let near_pt = (0..whole.0.len()).min_by(|x, y| whole.0[*x].sub(at).len().total_cmp(&whole.0[*y].sub(at).len())).unwrap();
                    match overtaking_ground(s, at, dir, port, whole.1.y[near_pt]) {
                        Some(h) => {
                            found = Some((Stop { kind: phase, at, dir, h, port, place: j }, k - port_steps, k + port_steps));
                            break;
                        }
                        None => why = "no dry ground near the line's height on its straights",
                    }
                }
                if found.is_some() {
                    break;
                }
            }
            match found {
                Some(stop) => {
                    taken.push((stop.1, stop.2));
                    placed.push(stop);
                }
                None if phase == StopKind::Station => owed += 1,
                None if phase == StopKind::Crossover => {
                    notes.push(format!("no station on the high-speed line near {target:.0} blocks along: {why}"))
                }
                None => {}
            }
        }
    }
    if owed > 0 {
        notes.push(format!("{owed} of the high-speed line's stations found no straight long and level enough"));
    }
    placed.sort_by_key(|(_, back, _)| *back);
    // The legs: the path cut at the stations, each with its heights. A station whose leg has no heights that fit (too
    // steep to reach it) is left out; so is the last one where the leg from it to the end has none.
    let mut legs = Vec::new();
    let mut kept: Vec<(Stop, usize)> = Vec::new();
    let (mut from_idx, mut from_h) = (0, from.2);
    for (stop, back, front) in placed {
        match shape(s, &path[from_idx..=back], from_h, stop.h, &FAST) {
            Ok(leg) => {
                legs.push(leg);
                (from_idx, from_h) = (front, stop.h);
                kept.push((stop, front));
            }
            Err(e) => notes.push(format!("no {} at {:.0} {:.0}: {e}", stop.kind.name(), stop.at.x, stop.at.z)),
        }
    }
    loop {
        match shape(s, &path[from_idx..], from_h, to.2, &FAST) {
            Ok(leg) => {
                legs.push(leg);
                break;
            }
            Err(e) => {
                let Some((stop, _)) = kept.pop() else {
                    notes.push(format!("the high-speed line runs without its stations: {e}"));
                    return Ok((vec![whole], Vec::new()));
                };
                legs.pop();
                notes.push(format!("no {} at {:.0} {:.0}: the line from it to its end: {e}", stop.kind.name(), stop.at.x, stop.at.z));
                (from_idx, from_h) = kept.last().map_or((0, from.2), |(stop, front)| (*front, stop.h));
            }
        }
    }
    for (stop, _) in &kept {
        notes.push(format!("{} at {:.0} {} {:.0}", stop.kind.name(), stop.at.x, stop.h, stop.at.z));
    }
    Ok((legs, kept.into_iter().map(|(stop, _)| stop).collect()))
}

/// Whether a station or overtaking station is due at place `j` but none found room: a crossover station goes there.
fn owed_at(placed: &[(Stop, usize, usize)], j: usize, stations: &std::collections::HashSet<usize>, every: usize) -> bool {
    (stations.contains(&j) || j % every == 2) && !placed_at(placed, j)
}

/// Whether a stop stands for place `j` already.
fn placed_at(placed: &[(Stop, usize, usize)], j: usize) -> bool {
    placed.iter().any(|(stop, _, _)| stop.place == j)
}

/// How long a straight is beyond a station either way, at least, for the curves before and after.
const STOP_BEND: f64 = 180.0;
/// The same for a crossover station, short and without platforms: it takes the straights between gentler bends. Where
/// the bend beyond needs more, the leg to it finds no course and the crossover station is left out.
const CROSSOVER_BEND: f64 = 64.0;

/// The height of an overtaking station at `at` along `dir`, on a line at `line` there, if the ground is dry and near
/// enough out to `port` either way.
fn overtaking_ground(s: &Survey, at: V2, dir: V2, port: f64, line: f64) -> Option<i32> {
    // At the height the line has there, on an embankment or in a cutting no deeper than
    // `STOP_FILL` or `STOP_CUT`.
    // The line's own height where the ground allows it, else the middle of the ground there: the
    // line through it is routed anew and finds its way to that height.
    let mut ground = Vec::new();
    let mut wet = 0;
    let mut u = -port;
    while u <= port {
        for v in [-16.0, 0.0, 16.0] {
            let p = at.add(dir.scale(u)).add(dir.right().scale(v));
            if !s.contains(p.x, p.z, 64.0) {
                return None;
            }
            // A brook under it is filled; a lake is not.
            wet += usize::from(s.water(p.x, p.z));
            ground.push(s.ground(p.x, p.z));
        }
        u += 16.0;
    }
    if wet * 3 > ground.len() {
        if std::env::var("RAILGEN_DEBUG").is_ok() {
            eprintln!("stop at {:.0} {:.0}: wet {wet} of {}", at.x, at.z, ground.len());
        }
        return None;
    }
    ground.sort_by(f64::total_cmp);
    let middle = ground[ground.len() / 2];
    // On an embankment up to `STOP_FILL` high, in a cutting up to `STOP_CUT` deep.
    let fits = |h: f64| ground.iter().all(|g| h - g <= STOP_FILL && g - h <= STOP_CUT);
    let (lo, hi) = (ground[0], ground[ground.len() - 1]);
    let h = [line.round(), middle.round(), (hi - STOP_CUT).ceil(), (lo + STOP_FILL).floor()].into_iter().find(|&h| fits(h));
    if h.is_none() && std::env::var("RAILGEN_DEBUG").is_ok() {
        eprintln!("stop at {:.0} {:.0}: ground {:.0}..{:.0}, line {line:.0}", at.x, at.z, ground[0], ground[ground.len() - 1]);
    }
    h.map(|h| h as i32)
}

/// How far an overtaking or crossover station may lie above the ground and below it.
const STOP_FILL: f64 = 30.0;
const STOP_CUT: f64 = 20.0;

/// Where a line leaves a through station toward the far terminus.
fn front_of(site: &Site) -> End {
    (site.at.add(site.along.scale(station::through_port())), site.along, site.h)
}

fn cell(v: f64) -> i32 {
    (v / CELL as f64).round() as i32
}

/// Marks the lattice cells along `pts` as taken, the ends left free: there the line meets its
/// station, and the next line leaves it.
fn occupy(taken: &mut std::collections::HashSet<(i32, i32)>, pts: &[V2]) {
    // Only the last cell before a station stays free, for the next line to join there. With four cells free, the
    // next leg of the same line, looping back out of a station it had to turn sharply at, passed under the end of
    // the one before three blocks lower: no train fits under that, and the end is level, so it cannot be raised.
    let ends = CELL as usize;
    for p in pts[ends..pts.len() - ends].iter().step_by(8) {
        for dx in -CLEAR..=CLEAR {
            for dz in -CLEAR..=CLEAR {
                taken.insert((cell(p.x) + dx, cell(p.z) + dz));
            }
        }
    }
}

/// Builds a line along `pts` between two ports and notes it in the summary.
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
fn lay(
    net: &mut Net,
    w: &mut Works,
    summary: &mut Summary,
    name: String,
    pts: &[V2],
    prof: &Profile,
    (from, to): (&Port, &Port),
    line_ref: &str,
    class: &Class,
    towns: &[V2],
    etcs_ends: [bool; 2],
) {
    // Fast trains are loud: barriers wherever the line passes within earshot of a station.
    // On the line measured, half of all barriers stand on its viaducts.
    let barrier: Vec<bool> = (0..pts.len())
        .map(|i| class.barriers && (prof.kind[i] == Kind::Bridge || towns.iter().any(|t| t.sub(pts[i]).len() < EARSHOT)))
        .collect();
    let fast = class.braking == FAST.braking && class.system == FAST.system && class.radius == FAST.radius;
    works::line(w, pts, prof, &barrier, works::BED, fast);
    tracks(net, pts, prof, from, to, line_ref, class, etcs_ends);
    note_line(summary, name, pts, prof);
}

/// Notes a line in the summary: its length, its bridges and tunnels.
fn note_line(summary: &mut Summary, name: String, pts: &[V2], prof: &Profile) {
    let count = |kind: Kind| {
        let runs: Vec<_> = prof.runs().into_iter().filter(|r| r.2 == kind).collect();
        (runs.iter().map(|r| r.1 - r.0 + 1).sum::<usize>(), runs.len())
    };
    summary.lines.push((name, pts.len(), count(Kind::Bridge), count(Kind::Tunnel)));
    for (a, b, kind) in prof.runs() {
        if kind != Kind::Open {
            let mid = (a + b) / 2;
            let at = (pts[mid].x as i32, prof.y[mid] as i32, pts[mid].z as i32);
            let ends = [a, b].map(|i| (pts[i].x as i32, pts[i].z as i32));
            summary.structures.push((kind == Kind::Bridge, b - a + 1, at, ends));
        }
    }
}

pub fn plan(s: &Survey, o: &Options) -> Result<(Net, Works, Summary), String> {
    // The sites are taken flattest first, each kept apart from those before: the first ones are
    // the same however many are asked for, so the extra ones leave the main network as it is.
    let mut found = sites(s, &Options { stations: o.stations + o.branches, ..*o });
    let extra = found.split_off(o.stations.min(found.len()));
    if found.len() < 2 {
        return Err(format!(
            "found only {} place(s) level and dry enough for a station; survey a wider area or lower the spacing",
            found.len()
        ));
    }
    // The termini are the two stations farthest apart; the others lie between or beyond.
    let mut found = across(found);
    for (i, site) in found.iter_mut().enumerate() {
        site.name = place_name(i);
    }
    let last = found.len() - 1;
    let mut net = Net::default();
    let mut w = Works::default();
    let mut summary = Summary { stations: Vec::new(), lines: Vec::new(), structures: Vec::new(), notes: Vec::new() };

    // The termini at the ends, facing the middle of all the other stations: the lines leave toward
    // them, and one that came from the side would have to loop around to enter. The stations
    // between lie along the line from one terminus to the other until their own line is known:
    // their sites were judged for that.
    let toward_rest = |k: usize| {
        let rest: Vec<V2> = found.iter().enumerate().filter(|&(i, _)| i != k).map(|(_, site)| site.at).collect();
        let middle = rest.iter().fold(V2::new(0.0, 0.0), |a, &p| a.add(p)).scale(1.0 / rest.len() as f64);
        middle.sub(found[k].at)
    };
    let termini = [(0, toward_rest(0)), (last, toward_rest(last))]
        .map(|(i, way)| {
            let site = turned(s, found[i].clone(), way);
            let out = facing(site.along, way);
            (snap(site.at.sub(out.scale(station::terminus_port() / 2.0))), out, site.h, site)
        });
    let chord = termini[1].0.sub(termini[0].0);
    let middle: Vec<Site> = found[1..last].iter().map(|site| turned(s, site.clone(), chord)).collect();
    let hbf = |k: usize| format!("{} Hbf", termini[k].3.name);

    // A terminus has a half for each line: the local line on one side, the high-speed line in the
    // middle, a second local line beyond it, so that none crosses another. The high-speed line's
    // half lies toward the side with fewer stations. +1 is on the right going from the first
    // terminus to the last; looking out of the last, the right of that journey is on the left.
    let on_right = middle.iter().filter(|p| p.at.sub(termini[0].0).dot(chord.right()) > 0.0).count();
    let side = if 2 * on_right > middle.len() { -1.0 } else { 1.0 };
    let beside = [side * station::TERMINUS_WIDTH, -side * station::TERMINUS_WIDTH];
    let half_at = |k: usize, n: f64| termini[k].0.add(termini[k].1.right().scale(n * beside[k]));
    // The high-speed line's half (1) has platforms as long as at its own stations, and so its port further out.
    let half_platform = |n: f64| if n == 1.0 { station::fast_terminus_platform() } else { station::platform() };
    let half_port = |n: f64| station::terminus_port_for(half_platform(n));
    let port_of = |k: usize, n: f64| -> End { (half_at(k, n).add(termini[k].1.scale(half_port(n))), termini[k].1, termini[k].2) };
    let mut boxes: Vec<[f64; 4]> = (0..2)
        .flat_map(|k| (0..3).map(move |n| (k, n as f64)))
        .map(|(k, n)| station::footprint_terminus(half_at(k, n), termini[k].1, half_port(n)))
        .collect();
    // Beyond the first local line's half, on the far side from the high-speed line, room for the
    // platforms of a branch line.
    boxes.extend((0..2).flat_map(|k| BRANCH_HALVES.map(|n| station::footprint(half_at(k, n), termini[k].1, true))));
    boxes.extend(middle.iter().map(|site| station::footprint(site.at, site.along, false)));

    // The high-speed line first: it takes the straightest way, the local lines keep clear of it.
    let mut fast = fast_line(s, port_of(0, 1.0), port_of(1, 1.0), &boxes, o.fast_stations, &mut summary.notes);
    if let Err(e) = &fast {
        summary.notes.push(format!("no high-speed line: {e}"));
    }
    let mut taken = std::collections::HashSet::new();
    let fast_pts: Vec<V2> = match &fast {
        Ok((legs, stops)) => {
            for (pts, _) in legs {
                occupy(&mut taken, pts);
            }
            // The stations' ground, which other lines keep out of (the legs leave it free between their ports). A
            // station keeps its box; crossover and overtaking stations, narrow and many, take the cells along them as
            // the legs do: boxes are square to the axes, and round one lying aslant they took so much ground that
            // eight local stations found no line.
            for o in stops {
                if o.kind == StopKind::Station {
                    boxes.push(station::footprint_of(o.at, o.dir, o.port, 48.0));
                } else {
                    let reach = o.port + CELL as f64;
                    let n = (2.0 * reach) as usize;
                    let pts: Vec<V2> = (0..=n).map(|k| o.at.add(o.dir.scale(k as f64 - reach))).collect();
                    occupy(&mut taken, &pts);
                }
            }
            legs.iter().flat_map(|(pts, _)| pts.iter().copied()).collect()
        }
        Err(_) => Vec::new(),
    };

    // Each station between the termini to the local line on its side of the high-speed line. One
    // beyond a terminus, or close to the high-speed line, gets a branch line instead, as does one
    // a local line finds no way to.
    let mut sides: [Vec<Site>; 2] = [Vec::new(), Vec::new()];
    let mut spare: Vec<Site> = extra
        .into_iter()
        .enumerate()
        .map(|(j, site)| Site { name: place_name(last + 1 + j), ..site })
        .collect();
    for site in middle {
        let t = site.at.sub(termini[0].0).dot(chord) / chord.dot(chord);
        if !(BETWEEN..=1.0 - BETWEEN).contains(&t) {
            spare.push(site);
            continue;
        }
        let across = if fast_pts.len() < 3 {
            -1.0 * side * 1000.0
        } else {
            let near = |k: &usize| fast_pts[*k].sub(site.at).len();
            let k = (1..fast_pts.len() - 1).min_by(|a, b| near(a).total_cmp(&near(b))).unwrap();
            site.at.sub(fast_pts[k]).dot(fast_pts[k + 1].sub(fast_pts[k - 1]).norm().right()) * side
        };
        if across < -200.0 {
            sides[0].push(site);
        } else if across > 200.0 && fast.is_ok() {
            sides[1].push(site);
        } else {
            spare.push(site);
        }
    }

    // Route each local line, station to station, in the order they lie between the termini.
    let classes = [&LOCAL, &LOCAL_KS];
    let mut lines: Vec<(usize, Vec<Site>, Vec<(Vec<V2>, Profile)>)> = Vec::new();
    for (n, mut stations) in sides.into_iter().enumerate() {
        if n == 1 && stations.is_empty() {
            continue;
        }
        stations.sort_by(|a, b| a.at.sub(termini[0].0).dot(chord).total_cmp(&b.at.sub(termini[0].0).dot(chord)));
        untangle(&mut stations, termini[0].0, termini[1].0);
        // The half of the terminus this line ends at: next to the high-speed line's, either side.
        let half = if n == 0 { 0.0 } else { 2.0 };
        let leg = |from: End, to: End, taken: &std::collections::HashSet<(i32, i32)>| {
            let blocked = |x: f64, z: f64| {
                !s.contains(x, z, 64.0)
                    || taken.contains(&(cell(x), cell(z)))
                    || boxes.iter().any(|b| x > b[0] && z > b[1] && x < b[2] && z < b[3])
            };
            course(s, from, to, classes[n], &blocked)
        };
        // Station by station; one the line finds no way to gets a branch line instead.
        let mut kept: Vec<Site> = Vec::new();
        let mut legs: Vec<(Vec<V2>, Profile)> = Vec::new();
        let mut line_taken = taken.clone();
        let next_of: Vec<V2> = (0..stations.len()).map(|i| stations.get(i + 1).map_or(termini[1].0, |s| s.at)).collect();
        for (i, site) in stations.into_iter().enumerate() {
            // Facing the way from the station before it to the one after, so the line runs straight in.
            let prev = kept.last().map_or(termini[0].0, |s: &Site| s.at);
            let way = next_of[i].sub(prev);
            // One the line would have to turn sharply at, off to the side of its way, gets a branch.
            if site.at.sub(prev).norm().dot(next_of[i].sub(site.at).norm()) < SHARP {
                spare.push(site);
                continue;
            }
            // Along either axis where the ground allows it and it keeps clear of the lines so far:
            // the one the line gets there shorter by, with the way on to the next one.
            let clear = |site: &Site| {
                let b = station::footprint(site.at, site.along, false);
                let mut z = b[1];
                let mut free = true;
                while z <= b[3] && free {
                    let mut x = b[0];
                    while x <= b[2] && free {
                        free = !line_taken.contains(&(cell(x), cell(z)));
                        x += CELL as f64;
                    }
                    z += CELL as f64;
                }
                free
            };
            let across = V2::new(site.along.z.abs(), site.along.x.abs());
            let options: Vec<Site> = [Some(site.clone()), strip(s, site.at, across).map(|o| Site { h: site.h, name: site.name, ..o })]
                .into_iter()
                .flatten()
                .filter(|o| clear(o))
                .map(|mut o| {
                    o.along = facing(o.along, way);
                    o
                })
                .collect();
            let from = kept.last().map_or(port_of(0, half), front_of);
            let best = options
                .into_iter()
                .filter_map(|o| {
                    let back = (o.at.sub(o.along.scale(station::through_port())), o.along.scale(-1.0), o.h);
                    let found = leg(from, back, &line_taken).ok()?;
                    let on = front_of(&o).0.sub(next_of[i]).len();
                    Some((found.0.len() as f64 + on, o, found))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0));
            match best {
                Some((_, o, found)) => {
                    occupy(&mut line_taken, &found.0);
                    legs.push(found);
                    kept.push(o);
                }
                None => spare.push(site),
            }
        }
        // Into the far terminus; where there is no way, the stations before it go one by one.
        let done = loop {
            let from = kept.last().map_or(port_of(0, half), front_of);
            match leg(from, port_of(1, half), &line_taken) {
                Ok(found) => {
                    occupy(&mut line_taken, &found.0);
                    legs.push(found);
                    break Ok(());
                }
                Err(e) => match kept.pop() {
                    Some(site) => {
                        spare.push(site);
                        legs.pop();
                        line_taken = taken.clone();
                        for (pts, _) in &legs {
                            occupy(&mut line_taken, pts);
                        }
                    }
                    None => break Err(e),
                },
            }
        };
        match done {
            Ok(()) => {
                taken = line_taken;
                lines.push((n, kept, legs));
            }
            Err(e) if n == 0 => return Err(format!("local line {} to {}: {e}", hbf(0), hbf(1))),
            Err(e) => {
                summary.notes.push(format!("no second local line: {e}"));
                spare.extend(kept);
            }
        }
    }

    // A branch line to each station left: one track from a bay platform at the nearest station of
    // a local line, or double track from a half of its own beside a terminus to a terminus of its
    // own; each junction takes one at most.
    let mut branches: Vec<Branch> = Vec::new();
    // The ends of the lines next to their stations, which `occupy` leaves free for the next line
    // to join: a branch may not cross them, or it runs over the station's throat.
    let mut throats = std::collections::HashSet::new();
    let line_legs = fast.iter().flat_map(|(legs, _)| legs.iter()).chain(lines.iter().flat_map(|(_, _, legs)| legs.iter()));
    for (pts, _) in line_legs {
        let ends = (4 * CELL as usize).min(pts.len() / 2);
        for p in pts[..ends].iter().chain(&pts[pts.len() - ends..]).step_by(4) {
            for dx in -1..=1 {
                for dz in -1..=1 {
                    throats.insert((cell(p.x) + dx, cell(p.z) + dz));
                }
            }
        }
    }
    spare.sort_by(|a, b| a.name.cmp(b.name));
    let junction_at = |j: Junction| match j {
        Junction::Through(l, i) => lines[l].1[i].at,
        Junction::Terminus(k, _) => termini[k].3.at,
    };
    for site in spare {
        let mut junctions: Vec<Junction> = lines
            .iter()
            .enumerate()
            .flat_map(|(l, (_, stations, _))| (0..stations.len()).map(move |i| Junction::Through(l, i)))
            .chain((0..2).flat_map(|k| (0..BRANCH_HALVES.len()).map(move |n| Junction::Terminus(k, n))))
            // A through station takes a branch at each end, a terminus one at each of its branch halves.
            .filter(|j| matches!(j, Junction::Through(..)) || !branches.iter().any(|b| b.junction == *j))
            .collect();
        junctions.sort_by(|a, b| junction_at(*a).sub(site.at).len().total_cmp(&junction_at(*b).sub(site.at).len()));
        let mut joined = false;
        let mut why = Vec::new();
        for junction in junctions.into_iter().take(6) {
            let double = matches!(junction, Junction::Terminus(..));
            let (name, end, side, from) = match junction {
                Junction::Through(l, i) => {
                    let j = &lines[l].1[i];
                    let end = if site.at.sub(j.at).dot(j.along) >= 0.0 { 1.0 } else { -1.0 };
                    let out_of = j.along.scale(end);
                    // On the side of the station the branch goes to, so it need not cross the line.
                    let side = if site.at.sub(j.at).dot(j.along.right()) >= 0.0 { 1.0 } else { -1.0 };
                    let port = j.at.add(out_of.scale(station::through_port())).add(j.along.right().scale(side * station::BAY_PORT_SIDE));
                    (j.name.to_string(), end, side, (port, out_of, j.h))
                }
                Junction::Terminus(k, n) => {
                    let (_, out, h, _) = termini[k];
                    (hbf(k), 1.0, 1.0, (half_at(k, BRANCH_HALVES[n]).add(out.scale(station::terminus_port())), out, h))
                }
            };
            if branches.iter().any(|b| b.junction == junction && b.end == end) {
                continue;
            }
            if junction_at(junction).sub(site.at).len() > BRANCH_REACH {
                why.push(format!("{name} and the others are more than {BRANCH_REACH} away"));
                break;
            }
            let out = facing(site.along, from.0.sub(site.at));
            // A double-track branch ends at a terminus like the main ones, a single track at a
            // small one.
            let port = if double { station::terminus_port() } else { station::end_port() };
            let at = snap(site.at.sub(out.scale(port / 2.0)));
            let to = (at.add(out.scale(port)), out, site.h);
            // Without the room kept for it as a through station: it is a branch terminus now.
            let centre = |b: &[f64; 4]| V2::new((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
            let mut more: Vec<[f64; 4]> = boxes.iter().copied().filter(|b| centre(b).sub(site.at).len() > 1.0).collect();
            more.push(if double { station::footprint(at, out, true) } else { station::footprint_end(at, out) });
            let start = from.0;
            let blocked = |x: f64, z: f64| {
                let throat = throats.contains(&(cell(x), cell(z))) && V2::new(x, z).sub(start).len() > 2.0 * CELL as f64;
                !s.contains(x, z, 64.0)
                    || taken.contains(&(cell(x), cell(z)))
                    || throat
                    || more.iter().any(|b| x > b[0] && z > b[1] && x < b[2] && z < b[3])
            };
            let tried = course(s, from, to, if double { &LOCAL } else { &BRANCH }, &blocked);
            if let Err(e) = &tried {
                why.push(format!("from {name}: {e}"));
            }
            if let Ok(leg) = tried {
                occupy(&mut taken, &leg.0);
                boxes = more;
                branches.push(Branch { junction, end, side, site: site.clone(), at, out, leg });
                joined = true;
                break;
            }
        }
        if !joined {
            summary.notes.push(format!("{} is left out: no line reaches it ({})", site.name, why.join("; ")));
        }
    }

    // Now the stations, then the lines between them.
    let second = lines.iter().any(|(n, _, _)| *n == 1);
    let mut terminus_ports: [[Option<Port>; 3]; 2] = Default::default();
    for k in 0..2 {
        let (_, out, h, _) = termini[k];
        let name = hbf(k);
        // Each outer half levels the ground up to the middle one.
        terminus_ports[k][0] = Some(station::terminus(&mut net, &mut w, half_at(k, 0.0), out, h, &name, 1, beside[k], half_platform(0.0)));
        if fast.is_ok() {
            terminus_ports[k][1] = Some(station::terminus(&mut net, &mut w, half_at(k, 1.0), out, h, &name, 5, 0.0, half_platform(1.0)));
        }
        if second {
            terminus_ports[k][2] = Some(station::terminus(&mut net, &mut w, half_at(k, 2.0), out, h, &name, 9, -beside[k], half_platform(2.0)));
        }
        let site = &termini[k].3;
        summary.stations.push((name, site.at.x as i32, site.h, site.at.z as i32));
    }
    let fast_from = net.tracks.len();
    let mut fast_named = 0;
    let mut fast_used: Vec<String> = Vec::new();
    let fast_stops: Vec<(Port, Port, String)> = match &fast {
        Ok((_, stops)) => stops
            .iter()
            .map(|o| {
                // The high-speed line's stations lie on slab track like the line.
                w.slab = true;
                let mut name = o.kind.name().to_string();
                let (back, front) = match o.kind {
                    StopKind::Overtaking => station::overtaking(&mut net, &mut w, o.at, o.dir, o.h, o.port),
                    StopKind::Crossover => station::crossover(&mut net, &mut w, o.at, o.dir, o.h, o.port),
                    StopKind::Station => {
                        name = fast_name(fast_named);
                        fast_used.push(name.clone());
                        fast_named += 1;
                        summary.stations.push((name.clone(), o.at.x as i32, o.h, o.at.z as i32));
                        station::fast_station(&mut net, &mut w, o.at, o.dir, o.h, &name, o.port)
                    }
                };
                w.slab = false;
                (back, front, name)
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    let fast_tracks = fast_from..net.tracks.len();
    let mut line_ports: Vec<Vec<(Port, Port)>> = Vec::new();
    for (n, stations, _) in &lines {
        let mut ports = Vec::new();
        for site in stations {
            ports.push(station::through(&mut net, &mut w, site.at, site.along, site.h, site.name, classes[*n].system));
            summary.stations.push((site.name.to_string(), site.at.x as i32, site.h, site.at.z as i32));
        }
        line_ports.push(ports);
    }
    // The branch lines' platforms at both ends.
    // Light signals first: H/V on the single-track branch lines, but the easternmost still has
    // the Reichsbahn's Hl and the westernmost its semaphores.
    let mut xs: Vec<f64> = branches.iter().filter(|b| matches!(b.junction, Junction::Through(..))).map(|b| b.site.at.x).collect();
    xs.sort_by(f64::total_cmp);
    let (west, east) = if xs.len() >= 3 { (xs[0], xs[xs.len() - 1]) } else { (f64::NAN, f64::NAN) };
    let branch_system = |b: &Branch| match b.junction {
        Junction::Through(..) if b.site.at.x == east => System::Hl,
        Junction::Through(..) if b.site.at.x == west => System::Form,
        Junction::Through(..) => System::Hv,
        Junction::Terminus(..) => LOCAL.system,
    };
    let junction_system = |b: &Branch| match b.junction {
        Junction::Through(l, _) => classes[lines[l].0].system,
        Junction::Terminus(..) => LOCAL.system,
    };
    let mut branch_ports: Vec<BranchEnds> = Vec::new();
    for b in &branches {
        let system = branch_system(b);
        let ends = match b.junction {
            Junction::Through(l, i) => {
                let j = &lines[l].1[i];
                let from = station::bay(&mut net, &mut w, j.at, j.along, j.h, j.name, b.end, b.side, junction_system(b));
                let to = station::branch_end(&mut net, &mut w, b.at, b.out, b.site.h, b.site.name, system, 1);
                BranchEnds::Single(from, to)
            }
            Junction::Terminus(k, n) => {
                let (_, out, h, _) = termini[k];
                let first_ref = 13 + 4 * n as u32;
                let from = station::terminus(&mut net, &mut w, half_at(k, BRANCH_HALVES[n]), out, h, &hbf(k), first_ref, 0.0, station::platform());
                let to = station::terminus(&mut net, &mut w, b.at, b.out, b.site.h, &format!("{} Hbf", b.site.name), 1, 0.0, station::platform());
                BranchEnds::Double(from, to)
            }
        };
        summary.stations.push((b.site.name.to_string(), b.site.at.x as i32, b.site.h, b.site.at.z as i32));
        branch_ports.push(ends);
    }
    // So far every track is a station's: they lie on levelled ground and get their ballast here.
    for (k, track) in net.tracks.iter().enumerate() {
        // The high-speed line's stations on slab track, as the line.
        w.slab = fast_tracks.contains(&k);
        works::ballast(&mut w, &track.pts);
    }
    w.slab = false;
    w.ballast_between();

    // Where two lines cross, one passes over the other with room for a train and its overhead line under it.
    {
        let mut all: Vec<(&[V2], &mut Profile, f64)> = Vec::new();
        if let Ok((legs, _)) = &mut fast {
            for (pts, prof) in legs.iter_mut() {
                all.push((&pts[..], prof, FAST.grade));
            }
        }
        for (n, _, legs) in lines.iter_mut() {
            for (pts, prof) in legs.iter_mut() {
                all.push((&pts[..], prof, classes[*n].grade));
            }
        }
        for b in branches.iter_mut() {
            let (pts, prof) = &mut b.leg;
            all.push((&pts[..], prof, BRANCH.grade));
        }
        separate(&mut all, &mut summary.notes);
    }

    let towns: Vec<V2> = found.iter().map(|site| site.at).collect();
    if let Ok((legs, _)) = &fast {
        let [first, last] = [0, 1].map(|k| terminus_ports[k][1].as_ref().unwrap());
        let mut stops = vec![(None, Some(first))];
        let mut names = vec![hbf(0)];
        for (back, front, name) in &fast_stops {
            stops.push((Some(back), Some(front)));
            names.push(name.to_string());
        }
        stops.push((Some(last), None));
        names.push(hbf(1));
        for (k, (pts, prof)) in legs.iter().enumerate() {
            let (from, to) = (stops[k].1.unwrap(), stops[k + 1].0.unwrap());
            let label = format!("high-speed line {} to {}", names[k], names[k + 1]);
            lay(&mut net, &mut w, &mut summary, label, pts, prof, (from, to), &format!("{}", 5000 + k), &FAST, &towns, [k == 0, k + 1 == legs.len()]);
        }
    }
    for ((n, stations, legs), ports) in lines.iter().zip(&line_ports) {
        let half = if *n == 0 { 0 } else { 2 };
        for (i, (pts, prof)) in legs.iter().enumerate() {
            let from = if i == 0 { terminus_ports[0][half].as_ref().unwrap() } else { &ports[i - 1].1 };
            let to = if i == stations.len() { terminus_ports[1][half].as_ref().unwrap() } else { &ports[i].0 };
            let name = |j: usize| if j == 0 { hbf(0) } else if j == stations.len() + 1 { hbf(1) } else { stations[j - 1].name.to_string() };
            let label = format!("line {} to {}", name(i), name(i + 1));
            let line_ref = format!("{}", 1000 * (n + 1) + i);
            lay(&mut net, &mut w, &mut summary, label, pts, prof, (from, to), &line_ref, classes[*n], &towns, [false; 2]);
        }
    }
    for (k, (b, ends)) in branches.iter().zip(&branch_ports).enumerate() {
        let (pts, prof) = &b.leg;
        let from_name = match b.junction {
            Junction::Through(l, i) => lines[l].1[i].name.to_string(),
            Junction::Terminus(k, _) => hbf(k),
        };
        let line_ref = format!("{}", 3000 + k);
        match ends {
            BranchEnds::Single(from, to) => {
                works::line(&mut w, pts, prof, &vec![false; pts.len()], works::BED_SINGLE, false);
                single_track(&mut net, pts, prof, *from, *to, &line_ref, branch_system(b), BRANCH.block);
                note_line(&mut summary, format!("branch line {from_name} to {}", b.site.name), pts, prof);
            }
            BranchEnds::Double(from, to) => {
                let label = format!("double-track branch {from_name} to {} Hbf", b.site.name);
                lay(&mut net, &mut w, &mut summary, label, pts, prof, (from, to), &line_ref, &LOCAL, &towns, [false; 2]);
            }
        }
    }
    // The trains between termini, for the timetables laid out at them. A station's axis faces toward hbf(1): going out
    // trains stop at track 2 of a through station and 1 of a high-speed one, coming back at 3 and 4.
    let between = |names: Vec<String>, out: &str, back: &str| {
        let outward: Vec<(String, String)> = names.iter().map(|n| (n.clone(), out.to_string())).collect();
        let back: Vec<(String, String)> = names.iter().rev().map(|n| (n.clone(), back.to_string())).collect();
        (outward, back)
    };
    if fast.is_ok() {
        let stations = fast_stops.iter().map(|s| s.2.clone()).filter(|n| fast_used.contains(n)).collect();
        let (outward, back) = between(stations, "1", "4");
        net.services.push(crate::net::Service { name: "ICE 1".into(), ends: [(hbf(0), 5), (hbf(1), 5)], outward, back });
    }
    for (n, stations, _) in &lines {
        let (outward, back) = between(stations.iter().map(|s| s.name.to_string()).collect(), "2", "3");
        let first = if *n == 0 { 1 } else { 9 };
        net.services.push(crate::net::Service { name: format!("RE {}", n + 1), ends: [(hbf(0), first), (hbf(1), first)], outward, back });
    }
    for (k, b) in branches.iter().enumerate() {
        if let Junction::Terminus(end, n) = b.junction {
            let ends = [(hbf(end), 13 + 4 * n as u32), (format!("{} Hbf", b.site.name), 1)];
            net.services.push(crate::net::Service { name: format!("RB {}", 10 + k), ends, outward: Vec::new(), back: Vec::new() });
        }
    }
    buffers(&mut net);
    // GSM-R masts along all lines, for the trains' radio.
    net.radio_masts();
    Ok((net, w, summary))
}

/// Height from the lower line's rails to the upper's where two lines cross: a train, its overhead line and the
/// bridge's deck.
const CROSSING_CLEAR: f64 = 10.0;
/// How far from a crossing, across the lower line, the upper line keeps that height: the lower line's bed and its
/// masts beside it.
const CROSSING_WIDTH: f64 = works::BED + 4.0;
/// How many points along one line two of its points must lie to be a crossing of the line with itself: no curve
/// a line may take brings it back across itself sooner.
const SELF_APART: usize = 200;

/// Makes every crossing of two lines one over the other with `CROSSING_CLEAR` between their rails: the line that
/// moves least is raised or lowered there, as steeply as it may, and bridges the other. Lines meeting at a station
/// run side by side, not across, and are left alone; a crossing too close to a station to move either line there is
/// noted. A line that loops back across itself crosses like two.
fn separate(all: &mut [(&[V2], &mut Profile, f64)], notes: &mut Vec<String>) {
    // Every point by its cell of 4 blocks, to find the points of other lines near one.
    let key = |p: V2| ((p.x / 4.0).floor() as i32, (p.z / 4.0).floor() as i32);
    let mut grid: std::collections::HashMap<(i32, i32), Vec<(usize, usize)>> = std::collections::HashMap::new();
    for (k, (pts, _, _)) in all.iter().enumerate() {
        for (i, &p) in pts.iter().enumerate() {
            grid.entry(key(p)).or_default().push((k, i));
        }
    }
    let heading = |pts: &[V2], i: usize| pts[(i + 3).min(pts.len() - 1)].sub(pts[i.saturating_sub(3)]).norm();
    // The crossings, each once: a pair of lines and where on each they meet, with the sine of their angle.
    let mut crossings: Vec<(usize, usize, usize, usize, f64)> = Vec::new();
    for (a, (pts, _, _)) in all.iter().enumerate() {
        for (i, &p) in pts.iter().enumerate() {
            let (cx, cz) = key(p);
            for dx in -1..=1 {
                for dz in -1..=1 {
                    for &(b, j) in grid.get(&(cx + dx, cz + dz)).into_iter().flatten() {
                        // Each pair once; a line that loops back across itself (out of a station the wrong way,
                        // around and past it) with itself, far enough along not to be its own next point.
                        if b < a || (b == a && j < i + SELF_APART) || all[b].0[j].sub(p).len() > 1.0 {
                            continue;
                        }
                        let sine = heading(pts, i).cross(heading(all[b].0, j)).abs();
                        // Side by side into a station, or one line joining another: no crossing.
                        if sine < 0.3 {
                            continue;
                        }
                        let near = crossings.iter().any(|&(ca, ci, cb, cj, _)| ca == a && cb == b && ci.abs_diff(i) < 40 && cj.abs_diff(j) < 40);
                        if !near {
                            crossings.push((a, i, b, j, sine));
                        }
                    }
                }
            }
        }
    }
    // RAILGEN_NEAR=x,z: every line passing within 40 blocks of there, nearest point and height.
    if let Some((x, z)) = std::env::var("RAILGEN_NEAR").ok().and_then(|v| v.split_once(',').and_then(|(x, z)| Some((x.parse::<f64>().ok()?, z.parse::<f64>().ok()?)))) {
        let at = V2::new(x, z);
        for (k, (pts, prof, _)) in all.iter().enumerate() {
            if let Some((i, d)) = pts.iter().enumerate().map(|(i, p)| (i, p.sub(at).len())).min_by(|a, b| a.1.total_cmp(&b.1)) {
                if d < 40.0 {
                    eprintln!("near: leg {k} of {} points, point {i} at {:.0} {:.0}, {d:.1} away, height {:.1}", pts.len(), pts[i].x, pts[i].z, prof.y[i]);
                }
            }
        }
    }
    if std::env::var("RAILGEN_DEBUG").is_ok() {
        for &(a, i, b, j, sine) in &crossings {
            let p = all[a].0[i];
            eprintln!("crossing at {:.0} {:.0}: heights {:.1} and {:.1}, angle sine {sine:.2}", p.x, p.z, all[a].1.y[i], all[b].1.y[j]);
        }
    }
    for (a, i, b, j, sine) in crossings {
        let (ya, yb) = (all[a].1.y[i], all[b].1.y[j]);
        if (ya - yb).abs() >= CROSSING_CLEAR {
            // Far enough apart already; the upper still bridges the lower.
            let (up, at) = if ya > yb { (a, i) } else { (b, j) };
            let half = (CROSSING_WIDTH / sine).ceil() as usize;
            if all[up].1.y[at] - all[up].1.ground[at] > 0.0 {
                all[up].1.bridge(at.saturating_sub(half), at + half);
            }
            continue;
        }
        // Raise the upper line, or lower the lower one, whichever moves less; the other where the first cannot.
        let (up, ui, down, di) = if ya >= yb { (a, i, b, j) } else { (b, j, a, i) };
        let (high, low) = (all[up].1.y[ui], all[down].1.y[di]);
        let half = (CROSSING_WIDTH / sine).ceil() as usize;
        let need = CROSSING_CLEAR - (high - low);
        let raise = |all: &mut [(&[V2], &mut Profile, f64)]| {
            let step = all[up].2;
            all[up].1.bend(ui, half, low + CROSSING_CLEAR, true, step)
        };
        let lower = |all: &mut [(&[V2], &mut Profile, f64)]| {
            let step = all[down].2;
            all[down].1.bend(di, half, high - CROSSING_CLEAR, false, step)
        };
        // Lowering the lower line digs a cut, raising the upper builds a bridge: the bridge first, unless the
        // lower line runs high over the ground anyway.
        let lower_first = all[down].1.y[di] - all[down].1.ground[di] > need;
        let done = if lower_first { lower(all) || raise(all) } else { raise(all) || lower(all) };
        if done {
            all[up].1.bridge(ui.saturating_sub(half), ui + half);
        } else {
            let p = all[a].0[i];
            notes.push(format!("lines cross at {:.0} {:.0} only {:.0} blocks apart in height: too close to a station to part them", p.x, p.z, (ya - yb).abs()));
        }
    }
}

/// Where a branch line leaves the rest of the network: a local line's station (the line and the
/// station on it), with a bay platform, or a terminus, with platforms of its own beside it.
#[derive(Clone, Copy, PartialEq)]
enum Junction {
    Through(usize, usize),
    /// A terminus and which of its branch halves.
    Terminus(usize, usize),
}

/// The ports a branch line runs between: nodes of its one track, or ports of two termini.
enum BranchEnds {
    Single(u64, u64),
    Double(Port, Port),
}

/// Where beside a terminus double-track branch lines get halves of their own, in terminus widths
/// toward the high-speed line's half: outside the local lines' halves on either side.
const BRANCH_HALVES: [f64; 2] = [-1.0, 3.0];

/// A branch line: from its `junction` (at the `end` of a through station, +1 its front) to its
/// own terminus at `at`, the way out `out`.
struct Branch {
    junction: Junction,
    end: f64,
    /// Which side of the through station its bay lies on, +1 right of the station's axis.
    side: f64,
    site: Site,
    at: V2,
    out: V2,
    leg: (Vec<V2>, Profile),
}

/// The cosine of the sharpest turn a local line takes at a station: sharper, it would loop around
/// to enter it.
const SHARP: f64 = 0.3;
/// How far a station may lie from the one its branch line leaves.
const BRANCH_REACH: f64 = 4500.0;
/// The part of the way between the termini near either end that stations of a local line keep
/// out of: a station there would make the line double back.
const BETWEEN: f64 = 0.12;

/// The one track of a branch line along `pts`, from node `start` to node `end`, with block
/// signals for both ways back to back.
#[allow(clippy::too_many_arguments)]
fn single_track(net: &mut Net, pts: &[V2], prof: &Profile, start: u64, end: u64, line_ref: &str, system: System, block: f64) {
    let n = pts.len();
    let point = |i: usize| [pts[i].x, prof.y[i], pts[i].z];
    let mut order: Vec<usize> = (0..n).step_by(POINT_SPACING).collect();
    if *order.last().unwrap() != n - 1 {
        order.push(n - 1);
    }
    let course = order.iter().map(|&i| point(i)).collect();
    let track = net.track(tags(&[("railway", "rail"), ("usage", "branch"), ("ref", line_ref)]), course, start, end);
    let mut k = 1;
    let mut blocks = Vec::new();
    while (k as f64) * block < n as f64 - block / 2.0 {
        let at = point(k * block as usize);
        let (out, back) = (format!("{}", 2 * k - 1), format!("{}", 2 * k));
        net.signal(track, at, false, Signal::new(system, Role::Main("block"), &out));
        net.signal(track, at, true, Signal::new(system, Role::Main("block"), &back));
        blocks.push(k as f64 * block);
        k += 1;
    }
    // A distant signal a braking distance before each block signal and before the entry signal of
    // the station ahead, which stands a little inside it; with its beacons. Both ways.
    for forward in [true, false] {
        let along = |d: f64| {
            let i = (d.max(0.0) as usize).min(n - 1);
            point(if forward { i } else { n - 1 - i })
        };
        let mut mains: Vec<(f64, String)> = if forward {
            blocks.iter().enumerate().map(|(j, &d)| (d, format!("V{}", 2 * j + 1))).collect()
        } else {
            blocks.iter().enumerate().rev().map(|(j, &d)| (n as f64 - 1.0 - d, format!("V{}", 2 * j + 2))).collect()
        };
        mains.push((n as f64 + station::ENTRY_INSIDE, "Va".to_string()));
        let mut before = 0.0;
        for (d, name) in mains {
            if d - before > BRANCH.braking + 1.0 && d - BRANCH.braking > 16.0 {
                net.signal(track, along(d - BRANCH.braking), !forward, Signal::new(system, Role::Distant, &name));
                for (sign, back) in NE3 {
                    if d - BRANCH.braking - back > 8.0 {
                        net.board(track, along(d - BRANCH.braking - back), !forward, "railway:signal:distant", sign, None);
                    }
                }
            }
            before = d;
        }
    }
    let at = |d: f64| point((d as usize).min(n - 1));
    boards(net, track, n, line_ref, &BRANCH, true, &at);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn no_two_stations_share_a_name() {
        assert!(place_names().len() > 1000, "only {} place names", place_names().len());
        assert_eq!(&place_names()[..NAMES.len()], &NAMES[..], "networks planned before keep their names");
        let mut seen = std::collections::HashSet::new();
        for i in 0..3000 {
            assert!(seen.insert(place_name(i).to_string()), "station {i} is a second {}", place_name(i));
        }
        for i in 0..3000 {
            assert!(seen.insert(fast_name(i)), "high-speed station {i} is a second {}", fast_name(i));
        }
    }

    fn demo() -> (Net, Works, Summary) {
        plan(&Survey::synthetic(4096, 8), &Options { stations: 3, spacing: 900.0, branches: 0, fast_stations: 0 }).expect("a network")
    }

    #[test]
    fn three_stations_are_joined_by_a_high_speed_line_a_local_line_and_a_branch() {
        let (net, works, summary) = demo();
        assert_eq!(summary.stations.len(), 3);
        assert_eq!(summary.lines.len(), 3);
        assert!(summary.lines[0].0.starts_with("high-speed"), "{:?}", summary.notes);
        // Each terminus a station, the branch's own one too.
        assert_eq!(net.stations.len(), 3);
        assert!(summary.lines.iter().any(|l| l.0.starts_with("double-track branch")), "{:?}", summary.lines);
        assert!(works.len() > 10_000);
    }

    #[test]
    fn every_track_joins_the_network_at_both_ends_or_ends_at_a_buffer() {
        let (net, _, _) = demo();
        let mut uses: HashMap<u64, usize> = HashMap::new();
        for t in &net.tracks {
            for (id, _) in &t.nodes {
                *uses.entry(*id).or_default() += 1;
            }
        }
        let mut dead_ends = 0;
        for t in &net.tracks {
            for (id, _) in [t.nodes[0], t.nodes[1]] {
                if uses[&id] == 1 {
                    dead_ends += 1;
                }
            }
        }
        // Four buffers and two stabling tracks at each half of a terminus: two halves at each of the
        // two main termini, and one at each end of the double-track branch.
        assert_eq!(dead_ends, 36);
    }

    fn has(tags: &crate::net::Tags, key: &str) -> bool {
        tags.iter().any(|(k, _)| *k == key)
    }

    #[test]
    fn two_lines_crossing_level_are_parted() {
        let s = Survey::synthetic(4096, 8);
        // One east-west, one north-south, crossing at the middle, both at about the same height.
        let a: Vec<V2> = (0..1200).map(|i| V2::new(-600.0 + i as f64, 200.0)).collect();
        let b: Vec<V2> = (0..1200).map(|i| V2::new(0.0, -400.0 + i as f64)).collect();
        let mut pa = line::profile(&s, &a, 80.0, 80.0, 0.03, 48).unwrap();
        let mut pb = line::profile(&s, &b, 82.0, 82.0, 0.03, 48).unwrap();
        let (ia, ib) = (600, 600);
        assert!((pa.y[ia] - pb.y[ib]).abs() < CROSSING_CLEAR, "the test needs lines close in height");
        let mut notes = Vec::new();
        {
            let mut all: Vec<(&[V2], &mut Profile, f64)> = vec![(&a[..], &mut pa, 0.03), (&b[..], &mut pb, 0.03)];
            separate(&mut all, &mut notes);
        }
        assert!(notes.is_empty(), "{notes:?}");
        let apart = (pa.y[ia] - pb.y[ib]).abs();
        assert!(apart >= CROSSING_CLEAR - 1e-6, "{apart}");
        let upper = if pa.y[ia] > pb.y[ib] { &pa } else { &pb };
        assert_eq!(upper.kind[600], Kind::Bridge);
        for p in [&pa, &pb] {
            assert!(p.steepest() <= 0.03 + 1e-9, "{}", p.steepest());
        }
    }

    #[test]
    fn signals_round_tight_bends_and_out_of_tunnels_are_out_of_sight() {
        let no_tunnel = |_: f64| false;
        // Straight on: in sight.
        let straight = |d: f64| [d, 70.0, 0.0];
        assert!(in_sight(&straight, &no_tunnel, 400.0, 128.0));
        // Along a bend of radius 800, as the high-speed line's widest: still in sight.
        let wide = |d: f64| [800.0 * (d / 800.0).sin(), 70.0, 800.0 * (1.0 - (d / 800.0).cos())];
        assert!(in_sight(&wide, &no_tunnel, 400.0, 128.0));
        // Round a bend of radius 150: hidden.
        let tight = |d: f64| [150.0 * (d / 150.0).sin(), 70.0, 150.0 * (1.0 - (d / 150.0).cos())];
        assert!(!in_sight(&tight, &no_tunnel, 400.0, 128.0));
        // Straight, but just out of a tunnel: hidden.
        assert!(!in_sight(&straight, &|d: f64| d < 350.0, 400.0, 128.0));
    }

    #[test]
    fn a_line_looping_across_itself_is_parted() {
        // A loop like an alpha: out east, around and back across its own start at right angles, a block a point.
        let curve = |t: f64| V2::new(300.0 * (t * t - 1.0), 300.0 * (t * t * t - t));
        let mut a: Vec<V2> = vec![curve(-1.6)];
        let mut t = -1.6;
        while t < 1.6 {
            t += 1e-5;
            if curve(t).sub(*a.last().unwrap()).len() >= 1.0 {
                a.push(curve(t));
            }
        }
        // Both passes through the origin, where it crosses: one in either half of the loop.
        let half = a.len() / 2;
        let nearest = |r: std::ops::Range<usize>| r.min_by(|&i, &j| a[i].len().total_cmp(&a[j].len())).unwrap();
        let (i, j) = (nearest(0..half), nearest(half..a.len()));
        assert!(j > i + SELF_APART);
        // Level on level ground, so both passes meet at one height.
        let n = a.len();
        let mut pa = Profile { y: vec![80.0; n], kind: vec![Kind::Open; n], ground: vec![80.0; n], wet: vec![false; n] };
        let mut notes = Vec::new();
        {
            let mut all: Vec<(&[V2], &mut Profile, f64)> = vec![(&a[..], &mut pa, 0.03)];
            separate(&mut all, &mut notes);
        }
        assert!(notes.is_empty(), "{notes:?}");
        let apart = (pa.y[i] - pa.y[j]).abs();
        assert!(apart >= CROSSING_CLEAR - 1e-6, "{apart}");
        assert_eq!(pa.kind[if pa.y[i] > pa.y[j] { i } else { j }], Kind::Bridge);
        assert!(pa.steepest() <= 0.03 + 1e-9, "{}", pa.steepest());
    }

    #[test]
    fn the_two_lines_never_cross() {
        let (net, _, summary) = demo();
        let line = |fast: bool| -> Vec<V2> {
            net.tracks
                .iter()
                .filter(|t| t.tags.iter().any(|(k, v)| *k == "ref" && (v == "5000") == fast))
                .flat_map(|t| t.pts.iter().map(|p| V2::new(p[0], p[2])))
                .collect()
        };
        let termini: Vec<V2> =
            [0, summary.stations.len() - 1].iter().map(|&i| V2::new(summary.stations[i].1 as f64, summary.stations[i].3 as f64)).collect();
        let local = line(false);
        // Away from the termini, where they run side by side into the station.
        for p in line(true).iter().filter(|p| termini.iter().all(|t| t.sub(**p).len() > 400.0)) {
            let nearest = local.iter().map(|q| q.sub(*p).len()).fold(f64::MAX, f64::min);
            assert!(nearest > 16.0, "the lines meet at {} {}", p.x, p.z);
        }
    }

    #[test]
    fn radio_block_centres_cover_the_whole_high_speed_line() {
        let (net, _, _) = demo();
        let rbcs: Vec<V2> = net.features.iter().filter(|f| f.tags.iter().any(|(k, v)| *k == "cmr:etcs" && v == "rbc")).map(|f| V2::new(f.pos[0], f.pos[2])).collect();
        assert!(!rbcs.is_empty());
        // Every point of the high-speed line's tracks within the 1024 blocks a CMR radio block centre serves.
        for t in net.tracks.iter().filter(|t| t.tags.iter().any(|(k, v)| *k == "ref" && v == "5000")) {
            for p in &t.pts {
                let nearest = rbcs.iter().map(|r| r.sub(V2::new(p[0], p[2])).len()).fold(f64::MAX, f64::min);
                assert!(nearest <= 1024.0, "no radio block centre near {} {}: {nearest:.0}", p[0], p[2]);
            }
        }
    }

    #[test]
    fn each_line_is_signalled_in_its_system() {
        let (net, _, _) = demo();
        let count = |key: &str, value: &str| net.features.iter().filter(|f| f.tags.iter().any(|(k, v)| *k == key && v == value)).count();
        // The high-speed line and the termini in Ks, each signal announcing the next.
        assert!(count("railway:signal:combined", "DE-ESO:ks") > 0);
        // The high-speed line's short blocks: its signals stand closer than a braking distance, with the white light.
        assert!(count("railway:signal:combined:shortened", "yes") > 0);
        // The local line in H/V, with distant signals of their own.
        assert!(count("railway:signal:main", "DE-ESO:hp") > 0);
        let alone = net.features.iter().filter(|f| has(&f.tags, "railway:signal:distant") && !has(&f.tags, "railway:signal:main")).count();
        assert!(alone > 0);
        // Two stabling tracks with a shunting signal each, at each of the six terminus halves.
        assert_eq!(count("railway:signal:minor", "DE-ESO:sh"), 12);
        // The four exit signals of each half hang from a signal bridge.
        assert_eq!(count("railway:signal:position", "bridge"), 24);
    }

    #[test]
    fn routes_onto_the_other_track_show_a_zs_3_for_that_route_alone() {
        let (mut net, mut works) = (Net::default(), Works::default());
        crate::station::crossover(&mut net, &mut works, V2::new(0.0, 0.0), V2::new(1.0, 0.0), 64, 200.0);
        let value = |f: &crate::net::Feature, key: &str| f.tags.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone());
        let wrong_road: Vec<_> = net.features.iter().filter(|f| has(&f.tags, "railway:signal:wrong_road")).collect();
        assert_eq!(wrong_road.len(), 2);
        for f in wrong_road {
            assert_eq!(value(f, "railway:signal:speed_limit:speed").as_deref(), Some("50"));
            assert_eq!(value(f, "cmr:zs3").as_deref(), Some("diverging"));
        }
    }

    #[test]
    fn the_high_speed_line_has_balises_and_every_line_radio() {
        let (net, _, _) = demo();
        let way_of = |f: &crate::net::Feature| net.tracks.iter().find(|t| t.id == f.way).unwrap();
        let line_ref = |f: &crate::net::Feature| way_of(f).tags.iter().find(|(k, _)| *k == "ref").map(|(_, v)| v.clone());
        let balises: Vec<_> = net.features.iter().filter(|f| has(&f.tags, "cmr:etcs")).collect();
        assert!(!balises.is_empty());
        // Only on the high-speed line, and ETCS ends into each terminus: once each way.
        assert!(balises.iter().all(|f| line_ref(f).is_some_and(|r| r.starts_with('5'))));
        let ends = balises.iter().filter(|f| f.tags.iter().any(|(k, v)| *k == "cmr:etcs" && v == "level_0")).count();
        assert_eq!(ends, 2);
        // A balise group before every block signal of the line.
        let blocks = net
            .features
            .iter()
            .filter(|f| f.tags.iter().any(|(k, v)| k.ends_with(":function") && v == "block"))
            .filter(|f| line_ref(f).is_some_and(|r| r.starts_with('5')))
            .count();
        assert!(balises.len() >= blocks, "{} balises for {blocks} block signals", balises.len());
        // Masts on all lines, no two closer than their spacing.
        let masts: Vec<_> = net.features.iter().filter(|f| has(&f.tags, "communication:gsm-r")).collect();
        assert!(masts.len() > 2);
        assert!(masts.iter().any(|f| line_ref(f).is_some_and(|r| !r.starts_with('5'))));
        for (i, a) in masts.iter().enumerate() {
            for b in &masts[i + 1..] {
                assert!((a.pos[0] - b.pos[0]).hypot(a.pos[2] - b.pos[2]) >= 1199.0);
            }
        }
    }

    #[test]
    fn shared_nodes_lie_at_one_place_on_every_track() {
        let (net, _, _) = demo();
        let mut seen: HashMap<u64, [i32; 3]> = HashMap::new();
        for t in &net.tracks {
            for (id, p) in &t.nodes {
                let cell = [crate::geom::block(p[0]), crate::geom::block(p[1]), crate::geom::block(p[2])];
                let first = *seen.entry(*id).or_insert(cell);
                assert_eq!(first, cell, "node {id} of track {}", t.id);
            }
        }
    }

    #[test]
    fn tracks_never_climb_steeper_than_the_line_allows() {
        let (net, _, _) = demo();
        for t in &net.tracks {
            for w in t.pts.windows(2) {
                let run = (w[1][0] - w[0][0]).hypot(w[1][2] - w[0][2]);
                // The inner track of a curve is a little shorter than the line's middle, so a little steeper.
                assert!((w[1][1] - w[0][1]).abs() <= 1.1 * GRADE * run + 1e-6, "track {}", t.id);
            }
        }
    }
}

//! The network as it is written to `create_rails.json`: tracks as polylines with the nodes they
//! share (switches, joints), signals and stops on them, and station names. The same shape arnis
//! writes from OpenStreetMap, so one importer lays both.

use crate::geom::{block, V2};
use serde_json::{json, Map, Value};
use std::path::Path;

pub const FILE_NAME: &str = "create_rails.json";
/// Distance between the middles of two tracks of a line, in blocks: two trains three blocks wide
/// pass with three blocks between them, and a signal mast between the tracks stands a block clear
/// of both (the user's rule, 2026-12-02). Even, so both tracks lie in block columns about a middle
/// on the lattice.
pub const TRACK_SPACING: f64 = 6.0;

pub type Tags = Vec<(&'static str, String)>;

/// How far inside its entry signal a station's shunting limit (Ra 10) stands.
const RA10_INSIDE: f64 = 12.0;

pub fn tags(pairs: &[(&'static str, &str)]) -> Tags {
    pairs.iter().map(|&(k, v)| (k, v.to_string())).collect()
}

pub struct Track {
    pub id: u64,
    pub tags: Tags,
    /// The course in travel direction, x, rail height, z.
    pub pts: Vec<[f64; 3]>,
    pub nodes: Vec<(u64, [f64; 3])>,
}

pub struct Feature {
    pub id: u64,
    pub pos: [f64; 3],
    pub tags: Tags,
    pub way: u64,
}

/// The German signal systems a line or station can have.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum System {
    /// Ks: one screen is main and distant signal. New lines and big stations.
    Ks,
    /// H/V: main signals (Hp) and distant signals (Vr) of their own. Older lines.
    Hv,
    /// Hl: the light signals of the Deutsche Reichsbahn, still on lines in the east.
    Hl,
    /// Semaphores (Formsignale) of H/V: arms and discs, on old branch lines.
    Form,
}

#[derive(Clone, Copy)]
pub enum Role<'a> {
    /// A main signal, with its function: entry, exit, block.
    Main(&'a str),
    /// A main signal that also announces the next one.
    Combined(&'a str),
    /// A distant signal on its own, a braking distance before a main signal.
    Distant,
    /// A distant signal repeater (Vorsignalwiederholer): between a distant signal and its main signal where that cannot
    /// be seen from far enough, it shows again what the distant signal shows, with a white additional light.
    Repeater,
    /// A dwarf shunting signal (Sperrsignal), where stabling tracks join running lines.
    Shunting,
}

#[derive(Clone, Copy)]
pub struct Signal<'a> {
    pub system: System,
    pub role: Role<'a>,
    pub name: &'a str,
    /// A speed indicator (Zs 3) on its mast, in km/h.
    pub speed: Option<u32>,
    /// The speed holds only for routes over a switch's diverging branch, as onto the other track at a crossover: lit
    /// and enforced only for those (not an OSM tag: cmr:zs3=diverging).
    pub diverging: bool,
    /// On a signal bridge over the tracks instead of a mast beside its track.
    pub bridge: bool,
    /// Leads onto the other track of a double line, with a Zs 6 on its mast.
    pub wrong_road: bool,
    /// Stands closer to the main signal it announces than the braking distance: a white light above its screen.
    pub shortened: bool,
}

impl<'a> Signal<'a> {
    pub fn new(system: System, role: Role<'a>, name: &'a str) -> Self {
        Self { system, role, name, speed: None, diverging: false, bridge: false, wrong_road: false, shortened: false }
    }
}

pub struct Station {
    pub id: u64,
    pub at: V2,
    pub name: String,
}

#[derive(Default)]
pub struct Net {
    pub tracks: Vec<Track>,
    pub features: Vec<Feature>,
    pub stations: Vec<Station>,
    next: u64,
    /// Blocks counted so far along each line, for its hectometre posts.
    pub chainage: std::collections::HashMap<String, f64>,
    /// Things a network has once: its neutral section, its slow zone.
    pub once: std::collections::HashSet<&'static str>,
    /// Where players could first come into the world: the head platform of each Hbf, with its name.
    pub spawns: Vec<([i32; 3], String)>,
    /// A chest for timetables on a terminus' head platform before each platform track: where, the station, the track.
    pub desks: Vec<([i32; 3], String, u32)>,
    /// The trains that run between two termini, each a timetable from every platform track of either end.
    pub services: Vec<Service>,
}

/// Trains of one line between two termini, `ends[0]` and `ends[1]`: each end's name and the first of its four
/// platform tracks; the stations between with the track a train stops at going out (toward `ends[1]`) and back.
pub struct Service {
    pub name: String,
    pub ends: [(String, u32); 2],
    pub outward: Vec<(String, String)>,
    pub back: Vec<(String, String)>,
}

/// How long trains wait at a terminus and at a station between, in seconds.
const WAIT_END: u32 = 30;
const WAIT_STOP: u32 = 10;

impl Net {
    /// The timetables for the chests on the termini's head platforms: in each, one for every line leaving from that
    /// track, a round trip from it to the far end, onto the track there of the same place among four, and back.
    fn timetables(&self) -> Vec<serde_json::Value> {
        let go = |station: &str, track: &str, wait: u32| json!({"go": format!("{station} Gleis {track}"), "wait": wait});
        let title = |s: &Service, to: &str| json!({"title": format!("{} → {to}", s.name)});
        self.desks
            .iter()
            .map(|(pos, station, track)| {
                let mut schedules = Vec::new();
                for s in &self.services {
                    for e in 0..2 {
                        let (home, first) = &s.ends[e];
                        if home != station || !(*first..*first + 4).contains(track) {
                            continue;
                        }
                        let (far, far_first) = &s.ends[1 - e];
                        let far_track = far_first + (track - first);
                        // Out from here, then back: the stations between in the order this end's trains meet them.
                        let (there, home_again) = if e == 0 { (&s.outward, &s.back) } else { (&s.back, &s.outward) };
                        let mut steps = vec![go(home, &track.to_string(), WAIT_END), title(s, far)];
                        steps.extend(there.iter().map(|(name, t)| go(name, t, WAIT_STOP)));
                        steps.push(go(far, &far_track.to_string(), WAIT_END));
                        steps.push(title(s, home));
                        steps.extend(home_again.iter().map(|(name, t)| go(name, t, WAIT_STOP)));
                        schedules.push(json!({"name": format!("{} {home} – {far}", s.name), "steps": steps}));
                    }
                }
                json!({"x": pos[0], "y": pos[1], "z": pos[2], "name": format!("Fahrpläne {station} Gleis {track}"), "schedules": schedules})
            })
            .filter(|t| t["schedules"].as_array().is_some_and(|s| !s.is_empty()))
            .collect()
    }
}

impl Net {
    pub fn id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    /// Adds a track from node `start` to node `end`; returns its index.
    pub fn track(&mut self, tags: Tags, pts: Vec<[f64; 3]>, start: u64, end: u64) -> usize {
        let id = self.id();
        let nodes = vec![(start, pts[0]), (end, *pts.last().unwrap())];
        self.tracks.push(Track { id, tags, pts, nodes });
        self.tracks.len() - 1
    }

    /// Adds one track in several pieces, end to end, joined at nodes of their own; returns the
    /// pieces' indices. The importer gives every such node an anchor, so a piece ends where the
    /// track's bend changes.
    pub fn chain(&mut self, tags: Tags, pieces: Vec<Vec<[f64; 3]>>, start: u64, end: u64) -> Vec<usize> {
        let last = pieces.len() - 1;
        let mut from = start;
        pieces
            .into_iter()
            .enumerate()
            .map(|(i, pts)| {
                let to = if i == last { end } else { self.id() };
                let track = self.track(tags.clone(), pts, from, to);
                from = to;
                track
            })
            .collect()
    }

    /// Marks a point on a track as a node shared with other tracks: a switch.
    pub fn node(&mut self, track: usize, id: u64, pos: [f64; 3]) {
        self.tracks[track].nodes.push((id, pos));
    }

    fn feature(&mut self, track: usize, pos: [f64; 3], tags: Tags) {
        let id = self.id();
        self.tracks[track].nodes.push((id, pos));
        let way = self.tracks[track].id;
        self.features.push(Feature { id, pos, tags, way });
    }

    /// A board beside a track for trains running the way it is drawn, or against it: `key` is
    /// the OpenRailwayMap key of its kind, `sign` the sign as DE-ESO names it ("el1", "ne3_2"),
    /// `text` what it reads, if anything. Not a node of the track: the importer lays no anchor
    /// for it.
    pub fn board(&mut self, track: usize, pos: [f64; 3], backward: bool, key: &'static str, sign: &str, text: Option<&str>) {
        let value = format!("DE-ESO:{sign}");
        let mut t = tags(&[
            ("railway", "signal"),
            (key, &value),
            ("railway:signal:direction", if backward { "backward" } else { "forward" }),
            ("railway:signal:position", "right"),
        ]);
        if let Some(text) = text {
            t.push(("railway:signal:text", text.to_string()));
        }
        let id = self.id();
        let way = self.tracks[track].id;
        self.features.push(Feature { id, pos, tags: t, way });
    }

    /// The point `distance` blocks on from `pos` along a track as it is drawn (back for a
    /// negative distance), or `None` past either end.
    pub fn along_track(&self, track: usize, pos: &[f64; 3], distance: f64) -> Option<[f64; 3]> {
        let pts = &self.tracks[track].pts;
        let mut want = along(pts, pos) + distance;
        if want < 0.0 {
            return None;
        }
        for w in pts.windows(2) {
            let len = ((w[1][0] - w[0][0]).powi(2) + (w[1][2] - w[0][2]).powi(2)).sqrt();
            if want <= len {
                let t = if len > 0.0 { want / len } else { 0.0 };
                return Some([0, 1, 2].map(|k| w[0][k] + (w[1][k] - w[0][k]) * t));
            }
            want -= len;
        }
        None
    }

    /// A signal for trains running the way the track is drawn, or against it, tagged as
    /// OpenRailwayMap tags German signals.
    pub fn signal(&mut self, track: usize, pos: [f64; 3], backward: bool, signal: Signal) {
        let mut t = tags(&[
            ("railway", "signal"),
            ("railway:signal:direction", if backward { "backward" } else { "forward" }),
            ("railway:signal:position", if signal.bridge { "bridge" } else { "right" }),
            ("ref", signal.name),
        ]);
        let ks = signal.system == System::Ks;
        let (main_sign, distant_sign) = match signal.system {
            System::Ks => ("DE-ESO:ks", "DE-ESO:ks"),
            System::Hl => ("DE-ESO:hl", "DE-ESO:hl"),
            System::Hv | System::Form => ("DE-ESO:hp", "DE-ESO:vr"),
        };
        let form = if signal.system == System::Form { "semaphore" } else { "light" };
        let main = |t: &mut Tags, function: &str| {
            t.extend(tags(&[
                ("railway:signal:main", main_sign),
                ("railway:signal:main:form", form),
                ("railway:signal:main:function", function),
            ]));
            if signal.system == System::Form {
                // An entry signal has the second arm for a diverging route.
                let states = if function == "entry" { "DE-ESO:hp0;DE-ESO:hp1;DE-ESO:hp2" } else { "DE-ESO:hp0;DE-ESO:hp1" };
                t.push(("railway:signal:main:states", states.to_string()));
            }
        };
        let distant = |t: &mut Tags| {
            t.extend(tags(&[("railway:signal:distant", distant_sign), ("railway:signal:distant:form", form)]));
        };
        match signal.role {
            Role::Main(function) => main(&mut t, function),
            // Ks shows both on one screen, so does Hl; H/V hangs a distant signal under the main one.
            Role::Combined(function) if ks => t.extend(tags(&[
                ("railway:signal:combined", "DE-ESO:ks"),
                ("railway:signal:combined:form", "light"),
                ("railway:signal:combined:function", function),
            ])),
            Role::Combined(function) if signal.system == System::Hl => main(&mut t, function),
            Role::Combined(function) => {
                main(&mut t, function);
                distant(&mut t);
            }
            Role::Distant => distant(&mut t),
            Role::Repeater => {
                distant(&mut t);
                t.push(("railway:signal:distant:repeated", "yes".to_string()));
            }
            Role::Shunting => t.extend(tags(&[
                ("railway:signal:minor", "DE-ESO:sh"),
                ("railway:signal:minor:form", "light"),
                ("railway:signal:minor:height", "dwarf"),
                // The importer gives only main signals a Create signal unless told to.
                ("create:signal", "yes"),
            ])),
        }
        if let Some(speed) = signal.speed {
            t.extend(tags(&[
                ("railway:signal:speed_limit", "DE-ESO:zs3"),
                ("railway:signal:speed_limit:form", "light"),
                ("railway:signal:speed_limit:speed", &speed.to_string()),
            ]));
            if signal.diverging {
                t.push(("cmr:zs3", "diverging".to_string()));
            }
        }
        // No substitute signals (Zs 1, Zs 7, Zs 8): their boxes under the head only clutter the
        // mast. A route onto the other track shows its Zs 6.
        let function = match signal.role {
            Role::Main(f) | Role::Combined(f) => f,
            _ => "",
        };
        if signal.shortened {
            let key = if matches!(signal.role, Role::Combined(_)) && ks { "railway:signal:combined:shortened" } else { "railway:signal:distant:shortened" };
            t.push((key, "yes".to_string()));
        }
        if signal.wrong_road {
            t.push(("railway:signal:wrong_road", "DE-ESO:zs6".to_string()));
        }
        let ra10 = function == "entry" && !signal.wrong_road;
        self.feature(track, pos, t);
        // Shunting moves leaving the station halt at an Ra 10 a little inside its entry signal.
        if ra10 {
            let inside = if backward { -RA10_INSIDE } else { RA10_INSIDE };
            if let Some(at) = self.along_track(track, &pos, inside) {
                self.board(track, at, !backward, "railway:signal:shunting", "ra10", None);
            }
        }
    }

    /// A balise group (ETCS level 1) in the track at `pos`, for trains running the way it is drawn or against it: it
    /// gives them their movement authority from there, or with `end` ends ETCS. Not a node of the track.
    pub fn balise(&mut self, track: usize, pos: [f64; 3], backward: bool, end: bool) {
        let t = tags(&[
            ("railway", "balise"),
            ("railway:signal:direction", if backward { "backward" } else { "forward" }),
            ("railway:signal:position", "right"),
            ("cmr:etcs", if end { "level_0" } else { "signal" }),
        ]);
        let id = self.id();
        let way = self.tracks[track].id;
        self.features.push(Feature { id, pos, tags: t, way });
    }

    /// A radio block centre (RBC) beside the track at `pos`: ETCS level 2 in its area.
    pub fn rbc(&mut self, track: usize, pos: [f64; 3]) {
        let t = tags(&[("railway", "rbc"), ("railway:signal:direction", "forward"), ("railway:signal:position", "right"), ("cmr:etcs", "rbc")]);
        let id = self.id();
        let way = self.tracks[track].id;
        self.features.push(Feature { id, pos, tags: t, way });
    }

    /// GSM-R masts beside the line tracks, one every `RADIO_SPACING` along them: each one's cell (`RADIO_RANGE`
    /// across) reaches the next.
    pub fn radio_masts(&mut self) {
        let mut masts: Vec<[f64; 3]> = Vec::new();
        let mut found = Vec::new();
        for (k, track) in self.tracks.iter().enumerate() {
            let line = track.tags.iter().any(|(key, v)| *key == "usage" && (v == "main" || v == "branch"))
                && track.tags.iter().any(|(key, _)| *key == "ref");
            if !line {
                continue;
            }
            for p in &track.pts {
                if masts.iter().all(|m| (m[0] - p[0]).hypot(m[2] - p[2]) >= RADIO_SPACING) {
                    masts.push(*p);
                    found.push((k, *p));
                }
            }
        }
        for (k, pos) in found {
            let t = tags(&[
                ("man_made", "mast"),
                ("tower:type", "communication"),
                ("communication:gsm-r", "yes"),
                ("railway:signal:direction", "forward"),
                ("railway:signal:position", "right"),
                ("cmr:radio_range", &RADIO_RANGE.to_string()),
            ]);
            let id = self.id();
            let way = self.tracks[k].id;
            self.features.push(Feature { id, pos, tags: t, way });
        }
    }

    /// Where trains halt at a platform, with an Ne 5 board for those running the way the track is
    /// drawn, or against it.
    /// Where trains stop at a platform: `doors` is the way from the track to the platform, the side whose doors open.
    pub fn stop(&mut self, track: usize, pos: [f64; 3], backward: bool, station: &str, platform: &str, doors: V2) {
        let stop = tags(&[
            ("public_transport", "stop_position"),
            ("railway", "stop"),
            ("train", "yes"),
            ("name", station),
            // The importer names the Create station after it: "Neustadt Hbf Gleis 5".
            ("local_ref", &format!("Gleis {platform}")),
            // The importer sets the Create station to open the doors on that side alone.
            ("cor:doors", cardinal(doors)),
        ]);
        self.feature(track, pos, stop);
        let board = tags(&[
            ("railway", "signal"),
            ("railway:signal:stop", "DE-ESO:ne5"),
            ("railway:signal:stop:form", "sign"),
            ("railway:signal:direction", if backward { "backward" } else { "forward" }),
            ("railway:signal:position", "right"),
        ]);
        self.feature(track, pos, board);
    }

    pub fn station(&mut self, at: V2, name: &str) {
        let id = self.id();
        self.stations.push(Station { id, at, name: name.to_string() });
    }

    pub fn write(&self, dir: &Path) -> std::io::Result<()> {
        // The true line, to a hundredth of a block: the importer puts its anchors on the blocks.
        let cell = |p: &[f64; 3]| p.map(|v| (v * 100.0).round() / 100.0);
        let map = |t: &Tags| -> Value {
            Value::Object(t.iter().map(|(k, v)| (k.to_string(), json!(v))).collect::<Map<_, _>>())
        };
        let (mut lo, mut hi) = ([i32::MAX; 2], [i32::MIN; 2]);
        let mut tracks = Vec::new();
        for t in &self.tracks {
            let mut pts: Vec<[f64; 3]> = t.pts.iter().map(cell).collect();
            pts.dedup();
            for p in &pts {
                lo = [lo[0].min(block(p[0])), lo[1].min(block(p[2]))];
                hi = [hi[0].max(block(p[0])), hi[1].max(block(p[2]))];
            }
            // Nodes in the order the track passes them.
            let mut nodes: Vec<(f64, u64, [f64; 3])> = t.nodes.iter().map(|(id, p)| (along(&t.pts, p), *id, cell(p))).collect();
            nodes.sort_by(|a, b| a.0.total_cmp(&b.0));
            tracks.push(json!({
                "way": t.id,
                "tags": map(&t.tags),
                "segments": [pts],
                "nodes": nodes.iter().map(|(_, id, p)| json!({"id": id, "x": p[0], "y": p[1], "z": p[2]})).collect::<Vec<_>>(),
            }));
        }
        let features: Vec<Value> = self
            .features
            .iter()
            .map(|f| {
                let p = cell(&f.pos);
                let track = self.tracks.iter().find(|t| t.id == f.way).unwrap();
                let mut order: Vec<(f64, u64)> = track.nodes.iter().map(|(id, p)| (along(&track.pts, p), *id)).collect();
                order.sort_by(|a, b| a.0.total_cmp(&b.0));
                let on = match order.iter().position(|&(_, id)| id == f.id) {
                    Some(index) => json!([{"way": f.way, "index": index}]),
                    None => json!([{"way": f.way}]),
                };
                json!({"id": f.id, "x": p[0], "y": p[1], "z": p[2], "tags": map(&f.tags), "on": on})
            })
            .collect();
        let stations: Vec<Value> = self
            .stations
            .iter()
            .map(|s| json!({"id": s.id, "x": block(s.at.x), "z": block(s.at.z), "tags": {"railway": "station", "name": s.name}}))
            .collect();
        let root = json!({
            "format": "arnis-create-rails",
            "version": 1,
            "generator": "railgen",
            // The courses are the tracks' true lines, not the rail blocks of a world.
            "exact": true,
            "scale": 1.0,
            "bbox": {"min_lat": 0.0, "min_lon": 0.0, "max_lat": 0.0, "max_lon": 0.0,
                     "min_x": lo[0], "min_z": lo[1], "max_x": hi[0], "max_z": hi[1]},
            "tracks": tracks,
            "features": features,
            "stations": stations,
        });
        let mut root = root;
        root["timetables"] = json!(self.timetables());
        // The world's spawn: the Hbf nearest the middle of the network.
        let middle = [(lo[0] + hi[0]) as f64 / 2.0, (lo[1] + hi[1]) as f64 / 2.0];
        let off = |p: &[i32; 3]| (p[0] as f64 - middle[0]).hypot(p[2] as f64 - middle[1]);
        if let Some((p, name)) = self.spawns.iter().min_by(|a, b| off(&a.0).total_cmp(&off(&b.0))) {
            root["spawn"] = json!({"x": p[0], "y": p[1], "z": p[2], "name": name});
        }
        let file = std::io::BufWriter::new(std::fs::File::create(dir.join(FILE_NAME))?);
        serde_json::to_writer(file, &root).map_err(std::io::Error::other)
    }
}

impl Net {
    /// The tracks and features of a `create_rails.json` written earlier: enough to plan the
    /// overhead line of a network already built.
    pub fn load(dir: &Path) -> Result<Net, String> {
        let text = std::fs::read_to_string(dir.join(FILE_NAME)).map_err(|e| format!("{FILE_NAME}: {e}"))?;
        let root: Value = serde_json::from_str(&text).map_err(|e| format!("{FILE_NAME}: {e}"))?;
        let tags_of = |v: &Value| -> Tags {
            v.as_object()
                .map(|o| {
                    o.iter()
                        .map(|(k, v)| (&*Box::leak(k.clone().into_boxed_str()), v.as_str().unwrap_or_default().to_string()))
                        .collect()
                })
                .unwrap_or_default()
        };
        let mut net = Net::default();
        for t in root["tracks"].as_array().ok_or("no tracks")? {
            let pts: Vec<[f64; 3]> = t["segments"][0]
                .as_array()
                .ok_or("a track without points")?
                .iter()
                .map(|p| [p[0].as_f64().unwrap_or(0.0), p[1].as_f64().unwrap_or(0.0), p[2].as_f64().unwrap_or(0.0)])
                .collect();
            if pts.len() < 2 {
                continue;
            }
            let id = t["way"].as_u64().unwrap_or(0);
            net.tracks.push(Track { id, tags: tags_of(&t["tags"]), pts, nodes: Vec::new() });
        }
        for f in root["features"].as_array().ok_or("no features")? {
            let pos = [f["x"].as_f64().unwrap_or(0.0), f["y"].as_f64().unwrap_or(0.0), f["z"].as_f64().unwrap_or(0.0)];
            net.features.push(Feature { id: f["id"].as_u64().unwrap_or(0), pos, tags: tags_of(&f["tags"]), way: 0 });
        }
        Ok(net)
    }
}

/// How far along a course the point nearest to `p` lies.
pub fn along(pts: &[[f64; 3]], p: &[f64; 3]) -> f64 {
    let (mut best, mut at, mut walked) = (f64::MAX, 0.0, 0.0);
    for w in pts.windows(2) {
        let (a, b) = (V2::new(w[0][0], w[0][2]), V2::new(w[1][0], w[1][2]));
        let ab = b.sub(a);
        let len = ab.len();
        let t = if len < 1e-12 { 0.0 } else { (V2::new(p[0], p[2]).sub(a).dot(ab) / (len * len)).clamp(0.0, 1.0) };
        let d = a.add(ab.scale(t)).sub(V2::new(p[0], p[2])).len();
        if d < best {
            best = d;
            at = walked + t * len;
        }
        walked += len;
    }
    at
}

/// Blocks along the lines between GSM-R masts.
const RADIO_SPACING: f64 = 1200.0;
/// The radius of a GSM-R mast's cell, in blocks: one of the ranges a CMR mast can be set to.
const RADIO_RANGE: u32 = 1024;

/// The compass direction nearest to `d` (x east, z south), as Create names the sides doors open to.
fn cardinal(d: V2) -> &'static str {
    if d.x.abs() > d.z.abs() {
        if d.x > 0.0 { "east" } else { "west" }
    } else if d.z > 0.0 {
        "south"
    } else {
        "north"
    }
}

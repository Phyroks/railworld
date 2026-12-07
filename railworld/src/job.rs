//! One world to generate: its parameters, the steps it goes through and its status, kept in `job.json` in its
//! folder so that whoever started it (the command line, later the app) can follow it.

use crate::{datapack, server, strips};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// What the world is to be like.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Params {
    pub name: String,
    pub seed: i64,
    /// Half the side of the surveyed square around 0 0, in blocks: the network stays in it.
    pub size: u32,
    /// Distance between surveyed points.
    pub survey_step: u32,
    pub stations: u32,
    /// Least distance between two stations, in blocks.
    pub spacing: u32,
    /// Branch lines ending beyond the main network.
    pub branches: u32,
    /// The server's memory.
    pub memory_gb: u32,
    /// Whether the job waits after planning until someone has looked at the plan and approved it; else it builds
    /// straight on.
    #[serde(default)]
    pub review: bool,
    /// Stations with platforms on the high-speed line between its termini.
    #[serde(default)]
    pub fast_stations: u32,
    /// Platform length at local and main line stations, and at the high-speed line's own, in blocks.
    #[serde(default = "default_platform")]
    pub platform: u32,
    #[serde(default = "default_fast_platform")]
    pub fast_platform: u32,
}

fn default_platform() -> u32 {
    96
}

fn default_fast_platform() -> u32 {
    192
}

impl Params {
    /// Parameters from a JSON object, what it leaves out at its default; checked against what the steps take.
    pub fn from_json(v: &serde_json::Value, id: &str) -> Result<Params, String> {
        let number = |key: &str, default: i64, min: i64, max: i64| -> Result<i64, String> {
            let n = match v.get(key) {
                None | Some(serde_json::Value::Null) => default,
                Some(x) => x.as_i64().or_else(|| x.as_str().and_then(|s| s.parse().ok())).ok_or(format!("{key} needs a whole number"))?,
            };
            if n < min || n > max {
                return Err(format!("{key} must be from {min} to {max}"));
            }
            Ok(n)
        };
        let name = match v.get("name").and_then(|n| n.as_str()).map(str::trim) {
            Some(n) if !n.is_empty() => n.to_string(),
            _ => format!("railworld-{id}"),
        };
        // The name becomes a folder and a zip's name: nothing that leaves or breaks them.
        if name.chars().any(|c| !(c.is_alphanumeric() || " -_.".contains(c))) || name.starts_with('.') {
            return Err("name may only hold letters, digits, spaces, - _ and .".into());
        }
        Ok(Params {
            name,
            seed: number("seed", random_seed(), i64::MIN, i64::MAX)?,
            size: number("size", 8192, 512, 16384)? as u32,
            survey_step: number("survey_step", 16, 4, 32)? as u32,
            stations: number("stations", 20, 2, 200)? as u32,
            spacing: number("spacing", 1400, 200, 10000)? as u32,
            branches: number("branches", 8, 0, 100)? as u32,
            // 0: a share of this machine's memory, decided when the job starts.
            memory_gb: number("memory_gb", 0, 0, 512)? as u32,
            review: v.get("review").map_or(Ok(true), |r| r.as_bool().or_else(|| r.as_str().map(|s| s == "yes" || s == "true")).ok_or("review is yes or no"))?,
            fast_stations: number("fast_stations", 0, 0, 8)? as u32,
            platform: number("platform", 96, 48, 512)? as u32,
            fast_platform: number("fast_platform", 192, 96, 768)? as u32,
        })
    }
}

/// A seed from the clock: different for every job, as Minecraft's own would be.
fn random_seed() -> i64 {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    (nanos as i64).wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407)
}

/// A new job's folder under `root` with its job.json, waiting to run; returns its id.
pub fn create(root: &Path, params_json: &serde_json::Value) -> Result<(String, PathBuf), String> {
    // Ids sort by time; two in the same second get a suffix.
    let jobs = root.join("jobs");
    std::fs::create_dir_all(&jobs).map_err(|e| format!("{}: {e}", jobs.display()))?;
    let base = now().to_string();
    let mut id = base.clone();
    let mut n = 1;
    while jobs.join(&id).exists() {
        id = format!("{base}-{n}");
        n += 1;
    }
    let params = Params::from_json(params_json, &id)?;
    let dir = jobs.join(&id);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Status::new(id.clone(), params).save(&dir);
    Ok((id, dir))
}

/// Where and with what jobs run.
pub struct Env {
    pub root: PathBuf,
    pub java: String,
    pub mods: PathBuf,
    pub railgen: PathBuf,
    /// How many jobs run at a time: they share the machine's memory.
    pub parallel: usize,
}

/// This machine's memory in GB, as far as it can be learnt; 16 where not.
fn total_memory_gb() -> u32 {
    #[cfg(target_os = "linux")]
    if let Ok(info) = std::fs::read_to_string("/proc/meminfo") {
        if let Some(kb) = info.lines().find(|l| l.starts_with("MemTotal:")).and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok()) {
            return (kb / (1 << 20)) as u32;
        }
    }
    #[cfg(target_os = "macos")]
    if let Ok(out) = std::process::Command::new("sysctl").args(["-n", "hw.memsize"]).output() {
        if let Ok(bytes) = String::from_utf8_lossy(&out.stdout).trim().parse::<u64>() {
            return (bytes >> 30) as u32;
        }
    }
    #[cfg(windows)]
    if let Ok(out) = server::command("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", "(Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory"])
        .output()
    {
        if let Ok(bytes) = String::from_utf8_lossy(&out.stdout).trim().parse::<u64>() {
            return (bytes >> 30) as u32;
        }
    }
    // Unknown: as little as a usual machine has, so a server is not given more than there is.
    8
}

/// The least memory a strip's server gets: below it the build runs out of memory.
const STRIP_GB: u32 = 6;

/// The memory a job's server gets: what was asked, or with none 60 % of the machine's shared by the jobs at a time,
/// from 4 to 96 GB. More of it spares the build its pauses for the server to save chunks and free memory.
fn memory_for(asked: u32, parallel: usize) -> u32 {
    if asked > 0 {
        return asked;
    }
    (total_memory_gb() * 6 / 10 / parallel.max(1) as u32).clamp(4, 96)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Waiting,
    Running,
    /// Planned and waiting for the plan to be approved (or a new seed): no server runs for it meanwhile.
    Review,
    Done,
    Failed,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Step {
    pub name: String,
    pub state: State,
    /// Percent, where the step reports it.
    pub progress: Option<u32>,
    /// What came of it, or why it failed.
    pub detail: Option<String>,
    pub started: Option<u64>,
    pub finished: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Status {
    pub id: String,
    pub params: Params,
    pub state: State,
    pub steps: Vec<Step>,
    pub error: Option<String>,
    /// The world as a zip and the mods to play it with, once done.
    pub world_zip: Option<PathBuf>,
    pub mods: Option<PathBuf>,
}

/// The file in a job's folder that cancels it.
pub const CANCEL: &str = "cancel";

/// The steps in order.
pub const STEPS: [&str; 8] = ["server", "survey", "plan", "works", "tracks", "signals", "catenary", "package"];

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Status {
    pub fn new(id: String, params: Params) -> Status {
        let steps = STEPS
            .iter()
            .map(|n| Step { name: n.to_string(), state: State::Waiting, progress: None, detail: None, started: None, finished: None })
            .collect();
        Status { id, params, state: State::Waiting, steps, error: None, world_zip: None, mods: None }
    }

    pub fn load(dir: &Path) -> Result<Status, String> {
        let text = std::fs::read_to_string(dir.join("job.json")).map_err(|e| format!("{}: {e}", dir.display()))?;
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", dir.display()))
    }

    pub fn save(&self, dir: &Path) {
        // Written beside and moved over, so a reader never sees half a file.
        let tmp = dir.join("job.json.tmp");
        if std::fs::write(&tmp, serde_json::to_string_pretty(self).unwrap()).is_ok() {
            let _ = std::fs::rename(tmp, dir.join("job.json"));
        }
    }
}

/// Runs the job in `dir` (made by the caller, with its job.json) to its end; the status is kept up to date there.
pub fn run(dir: &Path, env: &Env) -> Result<(), String> {
    let mut status = Status::load(dir)?;
    // Cancelled while it waited its turn.
    if dir.join(CANCEL).exists() {
        status.state = State::Failed;
        status.error = Some("cancelled".into());
        status.save(dir);
        return Err("cancelled".into());
    }
    status.state = State::Running;
    status.save(dir);
    let mut job = Job { dir: dir.to_path_buf(), status, step: 0 };
    let result = job.steps(env);
    match &result {
        Ok(Outcome::Built) => job.status.state = State::Done,
        Ok(Outcome::Review) => job.status.state = State::Review,
        Err(e) => {
            job.status.state = State::Failed;
            job.status.error = Some(e.clone());
            let step = &mut job.status.steps[job.step];
            step.state = State::Failed;
            step.detail = Some(e.clone());
            step.finished = Some(now());
        }
    }
    job.status.save(dir);
    result.map(|_| ())
}

/// Approves a planned job: it waits to be built. Returns whether it was waiting for that.
pub fn approve(dir: &Path) -> Result<bool, String> {
    let mut status = Status::load(dir)?;
    if status.state != State::Review {
        return Ok(false);
    }
    status.state = State::Waiting;
    status.save(dir);
    Ok(true)
}

/// Sets a job aside for good: cancelled (or discarded for another seed), its unbuilt world taken away; what it
/// planned stays for a look back. A job running is only told to stop, which it does within seconds.
pub fn discard(dir: &Path, why: &str) -> Result<(), String> {
    let _ = std::fs::write(dir.join(CANCEL), "");
    let mut status = Status::load(dir)?;
    if matches!(status.state, State::Waiting | State::Review) {
        status.state = State::Failed;
        status.error = Some(why.into());
        status.save(dir);
        if why == "discarded" {
            // The world of a plan not taken is of no more use; its picture is kept beside the job.
            let world = dir.join("server/world");
            let _ = std::fs::copy(world.join("rail_preview.json"), dir.join("rail_preview.json"));
            let _ = std::fs::remove_dir_all(dir.join("server"));
        }
    }
    Ok(())
}

struct Job {
    dir: PathBuf,
    status: Status,
    /// The step under way.
    step: usize,
}

impl Job {
    fn begin(&mut self, name: &str) {
        self.step = STEPS.iter().position(|s| *s == name).unwrap();
        let step = &mut self.status.steps[self.step];
        step.state = State::Running;
        step.started = Some(now());
        self.status.save(&self.dir);
    }

    fn end(&mut self, detail: impl Into<String>) {
        let step = &mut self.status.steps[self.step];
        step.state = State::Done;
        step.progress = Some(100);
        step.detail = Some(detail.into());
        step.finished = Some(now());
        self.status.save(&self.dir);
    }

    /// Takes a server log line of the mods' progress: its first percentage is the step's progress (a later one may be
    /// the memory in use).
    fn line(&mut self, line: &str) {
        if let Some(percent) = percent(line) {
            self.progress(percent);
        }
    }

    fn progress(&mut self, percent: u32) {
        let step = &mut self.status.steps[self.step];
        if step.progress != Some(percent) {
            step.progress = Some(percent);
            self.status.save(&self.dir);
        }
    }

    /// Starts the job's server again on its world, as it was set up, and waits until it is up.
    fn restart(&mut self, env: &Env, dir: &Path) -> Result<server::Server, String> {
        let installed = server::install(&env.root.join("cache"), &env.java, &mut |_| {})?;
        let p = &self.status.params;
        let ports = server::prepare(&server::Setup {
            installed: &installed,
            dir,
            seed: p.seed,
            memory_gb: memory_for(p.memory_gb, env.parallel),
            mods: &env.mods,
        })?;
        let mut srv = server::Server::start(dir, &env.java, &ports, self.dir.join(CANCEL))?;
        self.wait(&mut srv, "Done (", 1)?;
        Ok(srv)
    }

    /// Builds the works in strips, a server for each on a copy of the world (the job's own server stopped
    /// meanwhile), and takes each strip's regions back into the world.
    fn strips(&mut self, env: &Env, strips: &[strips::Strip], world: &Path) -> Result<(), String> {
        let p = self.status.params.clone();
        let installed = server::install(&env.root.join("cache"), &env.java, &mut |_| {})?;
        let memory = (memory_for(p.memory_gb, env.parallel) / strips.len() as u32).max(STRIP_GB);
        let (tx, rx) = std::sync::mpsc::channel::<(usize, Result<Option<u32>, String>)>();
        let mut threads = Vec::new();
        for (k, strip) in strips.iter().enumerate() {
            let dir = self.dir.join(format!("strip{k}"));
            let _ = std::fs::remove_dir_all(&dir);
            strips::copy_world(world, &dir.join("world"))?;
            let ports = server::prepare(&server::Setup { installed: &installed, dir: &dir, seed: p.seed, memory_gb: memory, mods: &env.mods })?;
            let (java, cancel, file, tx) = (env.java.clone(), self.dir.join(CANCEL), strip.file.clone(), tx.clone());
            threads.push(std::thread::spawn(move || {
                let result = strip_server(&dir, &java, &ports, cancel, &file, &mut |percent| {
                    let _ = tx.send((k, Ok(Some(percent))));
                });
                let _ = tx.send((k, result.map(|_| None)));
            }));
        }
        drop(tx);
        let mut percents = vec![0u64; strips.len()];
        let all = strips.iter().map(|s| s.ops as u64).sum::<u64>().max(1);
        let mut failed: Option<String> = None;
        // Ends when every strip's thread has ended.
        for (k, message) in rx {
            match message {
                Ok(percent) => {
                    percents[k] = percent.unwrap_or(100) as u64;
                    let done: u64 = percents.iter().zip(strips).map(|(p, s)| p * s.ops as u64).sum();
                    self.progress((done / all) as u32);
                }
                Err(e) if failed.is_none() => {
                    // Cancelled by whoever ordered the job, or one strip failed and the others are stopped too.
                    failed = Some(if self.dir.join(CANCEL).exists() { "cancelled".into() } else { format!("strip {}: {e}", k + 1) });
                    let _ = std::fs::write(self.dir.join(CANCEL), "");
                }
                Err(_) => {}
            }
        }
        for thread in threads {
            let _ = thread.join();
        }
        if let Some(e) = failed {
            return Err(e);
        }
        for (k, strip) in strips.iter().enumerate() {
            let dir = self.dir.join(format!("strip{k}"));
            strips::take_back(strip, &dir.join("world"), world)?;
            let _ = std::fs::remove_dir_all(&dir);
            let _ = std::fs::remove_file(world.join(&strip.file));
        }
        Ok(())
    }

    /// Waits for `marker` in the server's log, the job's progress following the log meanwhile.
    fn wait(&mut self, server: &mut server::Server, marker: &str, hours: u64) -> Result<String, String> {
        server.wait_for(marker, Duration::from_secs(hours * 3600), &mut |l| self.line(l)).map(|l| message(&l))
    }

    fn done(&self, name: &str) -> bool {
        self.status.steps.iter().any(|s| s.name == name && s.state == State::Done)
    }

    /// Runs the steps not done yet: from the start, or after an approved plan from the works on. Returns whether the
    /// job is built, or waits for its plan to be approved.
    fn steps(&mut self, env: &Env) -> Result<Outcome, String> {
        let p = self.status.params.clone();
        let server_dir = self.dir.join("server");
        let world = server_dir.join("world");
        let planned = self.done("plan");

        if !planned {
            self.begin("server");
        } else {
            // Back after the plan was approved: the server starts again on the world it surveyed.
            self.begin("works");
        }
        let installed = server::install(&env.root.join("cache"), &env.java, &mut |_| {})?;
        // Every start with ports free now, and the mods as they are now.
        let ports = server::prepare(&server::Setup {
            installed: &installed,
            dir: &server_dir,
            seed: p.seed,
            memory_gb: memory_for(p.memory_gb, env.parallel),
            mods: &env.mods,
        })?;
        if !planned {
            // Before the first start, so the world is created with it.
            datapack::write(&server::vanilla_jar(&installed)?, &world.join("datapacks").join(datapack::NAME))?;
        }
        let mut srv = server::Server::start(&server_dir, &env.java, &ports, self.dir.join(CANCEL))?;
        self.wait(&mut srv, "Done (", 1)?;
        if !planned {
            self.end(format!("NeoForge {} on port {}, seed {}", server::NEOFORGE, ports.game, p.seed));
            self.plan(env, &mut srv, &world)?;
            if p.review {
                // Nothing runs while someone looks at the plan, however long that takes.
                srv.stop(&mut |_| {})?;
                return Ok(Outcome::Review);
            }
        }
        let srv = self.build(env, srv, &server_dir, &world)?;
        self.package(srv, &server_dir, &world)?;
        Ok(Outcome::Built)
    }

    /// Surveys the terrain and plans the network on it.
    fn plan(&mut self, env: &Env, srv: &mut server::Server, world: &Path) -> Result<(), String> {
        let p = self.status.params.clone();
        self.begin("survey");
        srv.command(&format!("execute positioned 0 100 0 run cor survey {} {}", p.size, p.survey_step))?;
        let done = self.wait(srv, "Survey done", 6)?;
        self.end(done);

        self.begin("plan");
        let mut railgen = server::command(&env.railgen);
        railgen.arg(world).args(["--stations", &p.stations.to_string(), "--spacing", &p.spacing.to_string()]);
        railgen.args(["--platform", &p.platform.to_string(), "--fast-platform", &p.fast_platform.to_string()]);
        if p.fast_stations > 0 {
            railgen.args(["--fast-stations", &p.fast_stations.to_string()]);
        }
        // railgen takes only a positive number of branch lines; none is its default.
        if p.branches > 0 {
            railgen.args(["--branches", &p.branches.to_string()]);
        }
        let out = railgen.output().map_err(|e| format!("{}: {e}", env.railgen.display()))?;
        let text = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
        std::fs::write(self.dir.join("plan.txt"), &text).map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(format!("railgen: {}", String::from_utf8_lossy(&out.stderr).lines().next().unwrap_or("failed")));
        }
        self.end(text.lines().last().unwrap_or("").to_string());
        Ok(())
    }

    /// Builds the planned network: earthworks, tracks, signals, overhead line. The works step may have begun already
    /// (with the server's start after an approved plan).
    fn build(&mut self, env: &Env, mut srv: server::Server, server_dir: &Path, world: &Path) -> Result<server::Server, String> {
        if self.status.steps[self.step].name != "works" {
            self.begin("works");
        }
        // No more servers at once than each can have STRIP_GB: fewer and larger rather than out of memory.
        let room = (memory_for(self.status.params.memory_gb, env.parallel) / STRIP_GB).max(1) as usize;
        match strips::split(world, strips::count(env.parallel).min(room))? {
            Some(strips) => {
                srv.stop(&mut |_| {})?;
                self.strips(env, &strips, world)?;
                srv = self.restart(env, server_dir)?;
                // The works near the seams once more, now that both sides stand.
                srv.command(&format!("cor works {}", strips::SEAMS))?;
                self.wait(&mut srv, "Rail works done", 2)?;
                let ops: usize = strips.iter().map(|s| s.ops).sum();
                self.end(format!("Rail works done: {ops} operations in {} strips side by side", strips.len()));
            }
            None => {
                srv.command("cor works")?;
                let done = self.wait(&mut srv, "Rail works done", 12)?;
                self.end(done);
            }
        }
        for (step, command, marker, hours) in [
            ("tracks", "cor import arnis", "connections laid", 6),
            ("signals", "cmr signals arnis", "announcing the next", 6),
            ("catenary", "cor catenary", "Overhead line done", 6),
        ] {
            if self.status.steps[self.step].name != step {
                self.begin(step);
            }
            srv.command(command)?;
            let mut done = self.wait(&mut srv, marker, hours)?;
            if step == "signals" {
                // Create lets no train past a signal from its back: each signal that stands for one way gets one for
                // the other on the same boundary, so trains (and their schedules) can use every track both ways.
                srv.command("cor import twoway")?;
                done = format!("{done}; {}", self.wait(&mut srv, "for the other way set", 2)?);
                // One CRN station tag per station, its platforms with their numbers.
                srv.command("cmr crn tags")?;
                done = format!("{done}; {}", self.wait(&mut srv, "CRN station tags:", 1)?);
            }
            self.end(done);
            if step == "tracks" {
                // Create joins the laid track into its graph over the next ticks; signals need it there.
                std::thread::sleep(Duration::from_secs(30));
            }
        }
        // Players come into the world on the head platform of the Hbf railgen chose, not scattered around it.
        if let Some(spawn) = spawn(world) {
            srv.command(&format!("setworldspawn {} {} {}", spawn.0, spawn.1, spawn.2))?;
            srv.command("gamerule spawnRadius 0")?;
        }
        Ok(srv)
    }

    /// Stops the server and puts the world and the mods into zips.
    fn package(&mut self, srv: server::Server, server_dir: &Path, world: &Path) -> Result<(), String> {
        let p = self.status.params.clone();
        self.begin("package");
        srv.stop(&mut |_| {})?;
        let out_dir = self.dir.join("out");
        std::fs::create_dir_all(out_dir.join("mods")).map_err(|e| e.to_string())?;
        let zip_path = out_dir.join(format!("{}.zip", p.name));
        crate::pack::zip_world(world, &p.name, &zip_path)?;
        for entry in std::fs::read_dir(server_dir.join("mods")).map_err(|e| e.to_string())?.flatten() {
            std::fs::copy(entry.path(), out_dir.join("mods").join(entry.file_name())).map_err(|e| e.to_string())?;
        }
        crate::pack::zip_world(&out_dir.join("mods"), "mods", &out_dir.join("mods.zip"))?;
        self.status.world_zip = Some(zip_path.clone());
        self.status.mods = Some(out_dir.join("mods.zip"));
        let size = std::fs::metadata(&zip_path).map(|m| m.len() / (1 << 20)).unwrap_or(0);
        self.end(format!("{} ({size} MB) and the mods for Minecraft 1.21.1 with NeoForge {}", zip_path.display(), server::NEOFORGE));
        Ok(())
    }
}

/// The spawn railgen wrote into the world's `create_rails.json`: x, y, z.
fn spawn(world: &Path) -> Option<(i64, i64, i64)> {
    let text = std::fs::read_to_string(world.join("create_rails.json")).ok()?;
    let root: serde_json::Value = serde_json::from_str(&text).ok()?;
    let s = root.get("spawn")?;
    Some((s["x"].as_i64()?, s["y"].as_i64()?, s["z"].as_i64()?))
}

/// How far a run took a job.
enum Outcome {
    Built,
    Review,
}

/// A log line without its time, thread and logger: what the mod said.
fn message(line: &str) -> String {
    let line = line.trim();
    match line.rfind("]: ") {
        Some(at) => line[at + 3..].to_string(),
        None => line.to_string(),
    }
}

/// The percentage in a server log line of the mods' progress: its first one (a later one may be the memory in use).
fn percent(line: &str) -> Option<u32> {
    if !["terrain survey", "rail works", "arnis import", "overhead line"].iter().any(|k| line.contains(k)) {
        return None;
    }
    let at = line.find('%')?;
    let digits: String = line[..at].trim_end().chars().rev().take_while(|c| c.is_ascii_digit()).collect();
    digits.chars().rev().collect::<String>().parse::<u32>().ok().filter(|p| *p <= 100)
}

/// A strip's server: started on its copy of the world, its works built, saved and stopped.
fn strip_server(dir: &Path, java: &str, ports: &server::Ports, cancel: PathBuf, file: &str, progress: &mut dyn FnMut(u32)) -> Result<(), String> {
    let mut srv = server::Server::start(dir, java, ports, cancel)?;
    srv.wait_for("Done (", Duration::from_secs(3600), &mut |_| {})?;
    srv.command(&format!("cor works {file}"))?;
    srv.wait_for("Rail works done", Duration::from_secs(12 * 3600), &mut |l| {
        if let Some(p) = percent(l) {
            progress(p);
        }
    })?;
    srv.stop(&mut |_| {})
}

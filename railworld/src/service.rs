//! The generator as a service: jobs come in over HTTP, wait in a queue and run a few at a time, each on its own
//! server; their status and their worlds are fetched over HTTP as well. The same service runs on the machine of
//! whoever uses the app, or on a server with more power.
//!
//! GET  /health                   the service is up, and what it builds
//! GET  /jobs                     all jobs, newest first
//! POST /jobs                     a new job from parameters (JSON); answers its status
//! GET  /jobs/{id}                a job's status
//! DELETE /jobs/{id}              deletes a job that is not running, with all it made
//! POST /jobs/{id}/cancel         stops a job, waiting, running or waiting for approval
//! POST /jobs/{id}/approve        builds a job whose plan waited for approval (it was ordered with review)
//! POST /jobs/{id}/reroll         gives up that plan and orders the same world with another seed ({"seed": n} or random)
//! GET  /jobs/{id}/world.zip      the finished world
//! GET  /jobs/{id}/mods.zip       the mods to play it with
//! GET  /jobs/{id}/modpack.mrpack mods and world as a Modrinth pack, for a launcher (made on the first call)
//! GET  /jobs/{id}/modpack-mods.mrpack  the same without the world, to join a server that has it
//! GET  /jobs/{id}/server.zip     a ready NeoForge server with mods and world (made on the first call)
//! GET  /jobs/{id}/plan.txt       railgen's account of the network
//! GET  /jobs/{id}/log            the last lines of its Minecraft server's log, to follow a build
//! GET  /jobs/{id}/preview.json   railgen's picture of it: terrain, stations, tracks by kind, bridges and tunnels
//! POST /jobs/{id}/{file}/link    a link to one of the four downloads that works without the token for a while
//!                                ({"hours": n}, 24 when not given, at most 168): {"path", "expires"}
//! GET  /dl/{expires}/{signature}/{id}/{file}  that download, for a panel's "download from URL" or a browser
//!
//! GET    /mods                   the mod jars the servers load: name, size and hash of each
//! PUT    /mods/{name}.jar        adds or replaces one (the jar as the body)
//! DELETE /mods/{name}.jar        takes one away
//!
//! With a token every request needs `Authorization: Bearer <token>`.

use crate::job::{self, Env, State, Status};
use serde_json::json;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use tiny_http::{Header, Method, Request, Response, Server};

struct Queue {
    waiting: Mutex<VecDeque<String>>,
    ready: Condvar,
}

pub fn serve(env: Env, address: &str, parallel: usize, token: Option<String>, exit_with_stdin: bool) -> Result<(), String> {
    let env = Arc::new(env);
    let queue = Arc::new(Queue { waiting: Mutex::new(VecDeque::new()), ready: Condvar::new() });
    recover(&env.root, &queue)?;
    if exit_with_stdin {
        // Started by the app, which keeps our input open while it runs: when it ends, so does the service, and its
        // jobs are cancelled first so that no Minecraft server is left running without anyone to stop it.
        let root = env.root.clone();
        std::thread::spawn(move || {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            for id in ids(&root) {
                let dir = root.join("jobs").join(&id);
                if Status::load(&dir).is_ok_and(|s| s.state == State::Running || s.state == State::Waiting) {
                    let _ = std::fs::write(dir.join(job::CANCEL), "");
                }
            }
            // The jobs see the cancel within seconds and stop their servers, which takes up to a minute.
            for _ in 0..120 {
                let running = ids(&root).iter().any(|id| Status::load(&root.join("jobs").join(id)).is_ok_and(|s| s.state == State::Running));
                if !running {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
            std::process::exit(0);
        });
    }
    for _ in 0..parallel.max(1) {
        let (env, queue) = (env.clone(), queue.clone());
        std::thread::spawn(move || loop {
            let id = {
                let mut waiting = queue.waiting.lock().unwrap();
                loop {
                    if let Some(id) = waiting.pop_front() {
                        break id;
                    }
                    waiting = queue.ready.wait(waiting).unwrap();
                }
            };
            let dir = env.root.join("jobs").join(&id);
            if let Err(e) = job::run(&dir, &env) {
                eprintln!("job {id}: {e}");
            }
        });
    }
    let server = Server::http(address).map_err(|e| format!("{address}: {e}"))?;
    println!("railworld serves on http://{address}, {parallel} job(s) at a time, jobs in {}", env.root.join("jobs").display());
    // Each request on a thread of its own: a world or a pack of a few GB takes minutes to send, and every other request
    // (the app asks for the jobs every few seconds) waited for it, so the server looked unreachable meanwhile.
    for request in server.incoming_requests() {
        let (env, queue, token) = (env.clone(), queue.clone(), token.clone());
        std::thread::spawn(move || answer(request, &env, &queue, token.as_deref()));
    }
    Ok(())
}

fn answer(mut request: Request, env: &Env, queue: &Queue, token: Option<&str>) {
    {
        // Parameters are small; only a mod's jar, sent with the token, may be large.
        let authorized = authorized(&request, token) || (*request.method() == Method::Get && signed(request.url(), token));
        let upload = authorized && *request.method() == Method::Put && request.url().starts_with("/mods/");
        let limit = if upload { MOD_MAX } else { 64 * 1024 };
        let mut body = Vec::new();
        let _ = std::io::Read::read_to_end(&mut std::io::Read::take(request.as_reader(), limit + 1), &mut body);
        let reply = if !authorized {
            error(401, "a valid token is needed")
        } else if body.len() as u64 > limit {
            error(413, "too large")
        } else {
            handle(&request, &body, env, queue, token)
        };
        let _ = match reply {
            Reply::Json(code, body) => request.respond(with_headers(Response::from_string(body.to_string()).with_status_code(code), "application/json")),
            Reply::File(path, kind) => match std::fs::File::open(&path) {
                Ok(file) => {
                    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                    let disposition = Header::from_bytes("Content-Disposition", disposition(&name)).unwrap();
                    // The length once more in a header of our own: a proxy that passes the file on in pieces drops
                    // Content-Length, and the app could show neither a share of it nor the time left.
                    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
                    let length = Header::from_bytes("X-Railworld-Size", size.to_string()).unwrap();
                    request.respond(with_headers(Response::from_file(file), kind).with_header(disposition).with_header(length))
                }
                Err(e) => request.respond(with_headers(Response::from_string(json!({"error": e.to_string()}).to_string()).with_status_code(404), "application/json")),
            },
            Reply::Empty => request.respond(with_headers(Response::empty(204), "text/plain")),
        };
    }
}

/// Jobs left waiting when the service last stopped wait again; those it stopped in the middle failed.
fn recover(root: &Path, queue: &Queue) -> Result<(), String> {
    let jobs = root.join("jobs");
    std::fs::create_dir_all(&jobs).map_err(|e| format!("{}: {e}", jobs.display()))?;
    for id in ids(root) {
        let dir = jobs.join(&id);
        let Ok(mut status) = Status::load(&dir) else { continue };
        match status.state {
            State::Waiting => queue.waiting.lock().unwrap().push_back(id),
            State::Running => {
                status.state = State::Failed;
                status.error = Some("the service stopped while the job ran".into());
                status.save(&dir);
            }
            _ => {}
        }
    }
    Ok(())
}

/// The ids of all jobs, oldest first.
fn ids(root: &Path) -> Vec<String> {
    let mut ids: Vec<String> = std::fs::read_dir(root.join("jobs"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("job.json").exists())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    ids.sort();
    ids
}

/// Lines of a job's server log that GET /jobs/{id}/log gives.
const LOG_LINES: usize = 400;

enum Reply {
    Json(u16, serde_json::Value),
    File(PathBuf, &'static str),
    Empty,
}

fn with_headers<R: std::io::Read>(response: Response<R>, kind: &str) -> Response<R> {
    // The app's page, local or not, may call the service.
    response
        .with_header(Header::from_bytes("Content-Type", kind).unwrap())
        .with_header(Header::from_bytes("Access-Control-Allow-Origin", "*").unwrap())
        .with_header(Header::from_bytes("Access-Control-Allow-Headers", "Authorization, Content-Type").unwrap())
        .with_header(Header::from_bytes("Access-Control-Allow-Methods", "GET, POST, PUT, DELETE, OPTIONS").unwrap())
}

/// The Content-Disposition of a file to download. A header carries ASCII only, and a world's name may not (Württemberg):
/// the plain filename has the rest replaced, and filename* holds the whole name for those that read it (RFC 6266).
fn disposition(name: &str) -> String {
    let plain: String = name.chars().map(|c| if c.is_ascii_graphic() && c != '"' && c != '\\' || c == ' ' { c } else { '_' }).collect();
    let encoded: String = name
        .bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect();
    format!("attachment; filename=\"{plain}\"; filename*=UTF-8''{encoded}")
}

fn error(code: u16, message: impl Into<String>) -> Reply {
    Reply::Json(code, json!({"error": message.into()}))
}

/// A job's status as answered: with `cancelling` while a cancelled job still stops its server, which saves the world
/// first and takes up to a minute; without it the job would look as if the cancel had not been heard.
fn shown(dir: &Path, status: Status) -> serde_json::Value {
    let cancelling = status.state == State::Running && dir.join(job::CANCEL).exists();
    let mut value = serde_json::to_value(status).unwrap();
    value["cancelling"] = json!(cancelling);
    value
}

/// Held while a Modrinth pack or a server zip is being made.
static PACKING: Mutex<()> = Mutex::new(());

/// The largest mod jar taken.
const MOD_MAX: u64 = 128 << 20;

/// Whether the request may be answered: it carries the token, or none is needed. A browser's preflight needs none.
fn authorized(request: &Request, token: Option<&str>) -> bool {
    let Some(token) = token else { return true };
    if *request.method() == Method::Options {
        return true;
    }
    let given = request.headers().iter().find(|h| h.field.equiv("Authorization")).map(|h| h.value.as_str().to_string());
    given.as_deref() == Some(&format!("Bearer {token}"))
}

/// A jar's name as the mods folder takes it: a plain file name, nothing that reaches out of the folder.
fn jar_name(name: &str) -> Option<&str> {
    let ok = name.ends_with(".jar")
        && !name.starts_with('.')
        && name.len() <= 200
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.+%".contains(c));
    ok.then_some(name)
}

/// The files a temporary link may be made for.
const LINKABLE: [&str; 5] = ["world.zip", "mods.zip", "modpack.mrpack", "modpack-mods.mrpack", "server.zip"];

/// The signature of a temporary download link: HMAC-SHA256 under the token over its end, job and file, the first 32
/// hex digits. Whoever has the link gets that one file until then, and nothing else.
fn signature(token: &str, expires: u64, id: &str, file: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut key = [0u8; 64];
    if token.len() > 64 {
        key[..32].copy_from_slice(&Sha256::digest(token.as_bytes()));
    } else {
        key[..token.len()].copy_from_slice(token.as_bytes());
    }
    let pad = |b: u8| key.iter().map(|k| k ^ b).collect::<Vec<u8>>();
    let inner = Sha256::new().chain_update(pad(0x36)).chain_update(format!("{expires}/{id}/{file}")).finalize();
    let outer = Sha256::new().chain_update(pad(0x5c)).chain_update(inner).finalize();
    outer.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

/// Whether a URL is a temporary download link still good: /dl/{expires}/{signature}/{id}/{file}.
fn signed(url: &str, token: Option<&str>) -> bool {
    let path = url.split('?').next().unwrap_or("");
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    let ["dl", expires, sig, id, file] = parts.as_slice() else { return false };
    let Ok(expires) = expires.parse::<u64>() else { return false };
    if expires < job::now() || !LINKABLE.contains(file) {
        return false;
    }
    match token {
        None => true,
        // Compared byte by byte to the end, so the time taken tells nothing of how much was right.
        Some(token) => {
            let want = signature(token, expires, id, file);
            want.len() == sig.len() && want.bytes().zip(sig.bytes()).fold(0u8, |d, (a, b)| d | (a ^ b)) == 0
        }
    }
}

fn handle(request: &Request, bytes: &[u8], env: &Env, queue: &Queue, token: Option<&str>) -> Reply {
    if *request.method() == Method::Options {
        return Reply::Empty;
    }
    let body = String::from_utf8_lossy(bytes);
    let path = request.url().split('?').next().unwrap_or("").trim_end_matches('/').to_string();
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    // A temporary link (its signature checked before) is the download it names.
    let parts: Vec<&str> = match parts.as_slice() {
        ["dl", _, _, id, file] => vec!["jobs", id, file],
        _ => parts,
    };
    let jobs = env.root.join("jobs");
    // An id is digits and dashes only: nothing that reaches outside the jobs folder.
    let valid = |id: &str| !id.is_empty() && id.chars().all(|c| c.is_ascii_digit() || c == '-') && jobs.join(id).join("job.json").exists();
    match (request.method(), parts.as_slice()) {
        // What it is and which build: the app says when it is older than itself.
        (Method::Get, ["health"]) => Reply::Json(200, json!({
            "ok": true,
            "minecraft": "1.21.1",
            "neoforge": crate::server::NEOFORGE,
            "commit": env!("RAILWORLD_COMMIT"),
            "built": env!("RAILWORLD_BUILT").parse::<u64>().unwrap_or(0),
        })),
        // The mods the servers load: the app keeps them in step with its own folder.
        (Method::Get, ["mods"]) => Reply::Json(200, json!(crate::mods::list(&env.mods))),
        (Method::Put, ["mods", name]) => match jar_name(name) {
            Some(name) if !bytes.is_empty() => {
                let _ = std::fs::create_dir_all(&env.mods);
                // Written beside and moved over: a job copying the mods meanwhile gets the old jar or the new one.
                let tmp = env.mods.join(format!(".{name}.part"));
                match std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, env.mods.join(name))) {
                    Ok(()) => Reply::Json(200, json!(crate::mods::list(&env.mods))),
                    Err(e) => error(500, e.to_string()),
                }
            }
            _ => error(400, "a mod is a .jar with a plain name and content"),
        },
        (Method::Delete, ["mods", name]) => match jar_name(name) {
            Some(name) => {
                let _ = std::fs::remove_file(env.mods.join(name));
                Reply::Json(200, json!(crate::mods::list(&env.mods)))
            }
            None => error(400, "no such mod"),
        },
        (Method::Get, ["jobs"]) => {
            let list: Vec<serde_json::Value> = ids(&env.root)
                .iter()
                .rev()
                .filter_map(|id| Some(shown(&jobs.join(id), Status::load(&jobs.join(id)).ok()?)))
                .collect();
            Reply::Json(200, json!(list))
        }
        (Method::Post, ["jobs"]) => {
            let params: serde_json::Value = if body.trim().is_empty() {
                json!({})
            } else {
                match serde_json::from_str(&body) {
                    Ok(v) => v,
                    Err(e) => return error(400, format!("parameters are no JSON: {e}")),
                }
            };
            match job::create(&env.root, &params) {
                Ok((id, dir)) => {
                    queue.waiting.lock().unwrap().push_back(id);
                    queue.ready.notify_one();
                    Reply::Json(201, serde_json::to_value(Status::load(&dir).unwrap()).unwrap())
                }
                Err(e) => error(400, e),
            }
        }
        (Method::Get, ["jobs", id]) if valid(id) => Reply::Json(200, shown(&jobs.join(id), Status::load(&jobs.join(id)).unwrap())),
        (Method::Post, ["jobs", id, "cancel"]) if valid(id) => {
            let dir = jobs.join(id);
            // A job still waiting is taken out of the queue at once; one running stops within seconds.
            queue.waiting.lock().unwrap().retain(|w| w != id);
            if let Err(e) = job::discard(&dir, "cancelled") {
                return error(500, e);
            }
            Reply::Json(200, serde_json::to_value(Status::load(&dir).unwrap()).unwrap())
        }
        // Away with a job and all it made: its world, zips and packs. One running is to be cancelled first.
        (Method::Delete, ["jobs", id]) if valid(id) => {
            let dir = jobs.join(id);
            let status = Status::load(&dir).unwrap();
            if status.state == State::Running {
                return error(409, "the job is running: cancel it first");
            }
            queue.waiting.lock().unwrap().retain(|w| w != id);
            // A pack being made for it finishes first.
            let _packing = PACKING.lock().unwrap();
            match std::fs::remove_dir_all(&dir) {
                Ok(()) => Reply::Json(200, json!({"deleted": id})),
                Err(e) => error(500, e.to_string()),
            }
        }
        // The plan is fine: build it.
        (Method::Post, ["jobs", id, "approve"]) if valid(id) => match job::approve(&jobs.join(id)) {
            Ok(true) => {
                queue.waiting.lock().unwrap().push_back(id.to_string());
                queue.ready.notify_one();
                Reply::Json(200, serde_json::to_value(Status::load(&jobs.join(id)).unwrap()).unwrap())
            }
            Ok(false) => error(409, "the job is not waiting for its plan to be approved"),
            Err(e) => error(500, e),
        },
        // Not this plan: the same world again with another seed (given, or random), planned and shown anew.
        (Method::Post, ["jobs", id, "reroll"]) if valid(id) => {
            let dir = jobs.join(id);
            let old = Status::load(&dir).unwrap();
            if old.state != State::Review {
                return error(409, "only a plan waiting for approval can be swapped for another seed");
            }
            let mut params = serde_json::to_value(&old.params).unwrap();
            let seed = serde_json::from_str::<serde_json::Value>(&body).ok().and_then(|b| b.get("seed").cloned());
            match seed {
                Some(seed) => params["seed"] = seed,
                None => {
                    params.as_object_mut().unwrap().remove("seed");
                }
            }
            if let Err(e) = job::discard(&dir, "discarded") {
                return error(500, e);
            }
            match job::create(&env.root, &params) {
                Ok((new_id, new_dir)) => {
                    queue.waiting.lock().unwrap().push_back(new_id);
                    queue.ready.notify_one();
                    Reply::Json(201, serde_json::to_value(Status::load(&new_dir).unwrap()).unwrap())
                }
                Err(e) => error(400, e),
            }
        }
        (Method::Post, ["jobs", id, file, "link"]) if valid(id) && LINKABLE.contains(file) => {
            let hours = serde_json::from_str::<serde_json::Value>(&body).ok().and_then(|v| v["hours"].as_u64()).unwrap_or(24).clamp(1, 168);
            let expires = job::now() + hours * 3600;
            // Without a token every request is let in anyway; the link is the plain one with an end on it.
            let sig = token.map_or_else(|| "open".to_string(), |t| signature(t, expires, id, file));
            Reply::Json(200, json!({ "path": format!("/dl/{expires}/{sig}/{id}/{file}"), "expires": expires }))
        }
        (Method::Get, ["jobs", id, file]) if valid(id) => {
            let dir = jobs.join(id);
            let status = Status::load(&dir).unwrap();
            match *file {
                "world.zip" => status.world_zip.map_or(error(404, "the world is not done yet"), |p| Reply::File(p, "application/zip")),
                "mods.zip" => status.mods.map_or(error(404, "the world is not done yet"), |p| Reply::File(p, "application/zip")),
                // Made on the first call and kept: most never need them, and they take a minute.
                "modpack.mrpack" | "modpack-mods.mrpack" | "server.zip" => {
                    if status.state != State::Done || !dir.join("server/world").is_dir() {
                        return error(404, "the world is not done yet");
                    }
                    let name = &status.params.name;
                    let out = match *file {
                        "modpack.mrpack" => dir.join("out").join(format!("{name}.mrpack")),
                        // The mods alone, for players joining a server that has the world.
                        "modpack-mods.mrpack" => dir.join("out").join(format!("{name}-mods.mrpack")),
                        // In a folder by the zip's layout: one made before it had everything at the top is made anew.
                        _ => dir.join("out").join("server-2").join(format!("{name}-server.zip")),
                    };
                    let _ = std::fs::create_dir_all(out.parent().unwrap());
                    // One pack at a time: two calls for the same one wait for the first.
                    let _packing = PACKING.lock().unwrap();
                    if !out.exists() {
                        let made = match *file {
                            "server.zip" => crate::pack::server_zip(&dir, &status.params, &out),
                            _ => crate::pack::modpack(&dir, &status.params, &status.id, &out, *file == "modpack.mrpack"),
                        };
                        if let Err(e) = made {
                            return error(500, e);
                        }
                    }
                    Reply::File(out, if *file == "server.zip" { "application/zip" } else { "application/x-modrinth-modpack+zip" })
                }
                "plan.txt" => Reply::File(dir.join("plan.txt"), "text/plain; charset=utf-8"),
                // What the job's Minecraft server last wrote, to follow a build: the newest of its logs (the strips'
                // servers have their own), its last lines.
                "log" => {
                    let mut logs: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(&dir)
                        .into_iter()
                        .flatten()
                        .flatten()
                        .map(|e| e.path().join("server.log"))
                        .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p)))
                        .collect();
                    logs.sort();
                    let Some((_, newest)) = logs.pop() else { return error(404, "no server log yet") };
                    let text = String::from_utf8_lossy(&std::fs::read(&newest).unwrap_or_default()).to_string();
                    let lines: Vec<&str> = text.lines().collect();
                    let from = lines.len().saturating_sub(LOG_LINES);
                    let name = newest.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                    Reply::Json(200, json!({"server": name, "lines": &lines[from..]}))
                }
                // railgen's picture of the plan, there from the plan step on.
                "preview.json" => {
                    // In the world, or kept beside the job once its world was given up.
                    let path = [dir.join("server/world/rail_preview.json"), dir.join("rail_preview.json")].into_iter().find(|p| p.exists());
                    path.map_or(error(404, "the plan is not done yet"), |p| Reply::File(p, "application/json"))
                }
                _ => error(404, "no such file"),
            }
        }
        _ => error(404, "no such resource"),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn disposition_is_ascii_and_keeps_the_name() {
        let header = super::disposition("Mecklenburg Württemberg.zip");
        assert!(header.is_ascii());
        assert_eq!(header, "attachment; filename=\"Mecklenburg W_rttemberg.zip\"; filename*=UTF-8''Mecklenburg%20W%C3%BCrttemberg.zip");
        assert!(tiny_http::Header::from_bytes("Content-Disposition", header).is_ok());
    }
}

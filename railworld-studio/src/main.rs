//! Railworld Studio: orders rail network worlds from railworld, either from a service it starts on this machine or
//! from one on a server, follows them while they are built and saves what comes out.
//!
//! The page talks to the services only through these commands: no browser rules stand between it and a server,
//! and a token never leaves the backend.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{Manager, State};

/// The service on this machine: what it runs with.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Local {
    railworld: String,
    railgen: String,
    mods: String,
    java: String,
    /// Where its jobs and their worlds are kept.
    root: String,
    parallel: u32,
    port: u16,
}

/// A service on a server.
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
struct Remote {
    name: String,
    url: String,
    token: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
struct Config {
    local: Local,
    remotes: Vec<Remote>,
}

/// One of the programs the app runs: in an installed app beside its own executable, where the bundle puts them;
/// in development the one built in the repository.
fn program(name: &str) -> String {
    let exe = if cfg!(windows) { ".exe" } else { "" };
    let bundled = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join(format!("{name}{exe}"))));
    match bundled.filter(|p| p.exists()) {
        Some(path) => path.to_string_lossy().into(),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../{name}/target/release/{name}{exe}")).to_string_lossy().into(),
    }
}

impl Default for Local {
    fn default() -> Local {
        Local {
            railworld: program("railworld"),
            railgen: program("railgen"),
            mods: String::new(),
            java: "java".into(),
            root: String::new(),
            parallel: 1,
            port: 7878,
        }
    }
}

struct App {
    config_path: PathBuf,
    config: Mutex<Config>,
    local: Mutex<Option<Child>>,
}

impl App {
    fn config(&self) -> Config {
        self.config.lock().unwrap().clone()
    }

    /// The address and token of a target: "local" or a remote's name.
    fn target(&self, target: &str) -> Result<(String, Option<String>), String> {
        let config = self.config();
        if target == "local" {
            return Ok((format!("http://127.0.0.1:{}", config.local.port), None));
        }
        let remote = config.remotes.iter().find(|r| r.name == target).ok_or(format!("no server named {target}"))?;
        let token = Some(remote.token.clone()).filter(|t| !t.is_empty());
        Ok((remote.url.trim_end_matches('/').to_string(), token))
    }
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(5)).timeout_read(Duration::from_secs(30)).build()
}

fn request(method: &str, url: &str, token: &Option<String>) -> ureq::Request {
    let mut req = agent().request(method, url);
    if let Some(token) = token {
        req = req.set("Authorization", &format!("Bearer {token}"));
    }
    req
}

/// The error a service gave, or what kept the request from it.
fn failure(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(code, response) => {
            let body: Value = response.into_json().unwrap_or(Value::Null);
            body.get("error").and_then(|m| m.as_str()).map_or(format!("the service answered {code}"), str::to_string)
        }
        ureq::Error::Transport(t) => format!("not reachable: {t}"),
    }
}

#[tauri::command]
fn config_get(app: State<App>) -> Config {
    app.config()
}

#[tauri::command]
fn config_set(app: State<App>, config: Config) -> Result<(), String> {
    let text = serde_json::to_string_pretty(&config).unwrap();
    if let Some(dir) = app.config_path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&app.config_path, text).map_err(|e| e.to_string())?;
    *app.config.lock().unwrap() = config;
    Ok(())
}

/// Starts the service on this machine unless it already runs; waits until it answers.
#[tauri::command]
async fn local_start(app: State<'_, App>) -> Result<(), String> {
    let (url, _) = app.target("local")?;
    if agent().get(&format!("{url}/health")).call().is_ok() {
        return Ok(());
    }
    let mut local = app.config().local;
    // A path saved by another install (or a moved repository) gives way to the programs this app brought along.
    for (path, name) in [(&mut local.railworld, "railworld"), (&mut local.railgen, "railgen")] {
        if !std::path::Path::new(path.as_str()).exists() {
            *path = program(name);
        }
    }
    if local.mods.is_empty() {
        return Err("Im Einstellungsdialog fehlt noch der Mods-Ordner.".into());
    }
    for (what, path) in [("railworld", &local.railworld), ("railgen", &local.railgen)] {
        if !std::path::Path::new(path).exists() {
            return Err(format!("{what} nicht gefunden: {path}"));
        }
    }
    let root = if local.root.is_empty() { default_root(&app)? } else { PathBuf::from(&local.root) };
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    let log = std::fs::File::create(root.join("service.log")).map_err(|e| e.to_string())?;
    let child = background(&local.railworld)
        .args(["serve", "--listen", &format!("127.0.0.1:{}", local.port), "--parallel", &local.parallel.max(1).to_string()])
        .arg("--root")
        .arg(&root)
        .args(["--mods", &local.mods, "--railgen", &local.railgen, "--java", &local.java])
        // Its input stays open while the app runs; when it closes the service cancels its jobs and ends.
        .args(["--exit-with-stdin", "yes"])
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log)
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{}: {e}", local.railworld))?;
    *app.local.lock().unwrap() = Some(child);
    for _ in 0..50 {
        if agent().get(&format!("{url}/health")).call().is_ok() {
            return Ok(());
        }
        if let Some(child) = app.local.lock().unwrap().as_mut() {
            if let Ok(Some(status)) = child.try_wait() {
                return Err(format!("der Dienst hat sich beendet ({status}), siehe {}", root.join("service.log").display()));
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err("der Dienst antwortet nicht".into())
}

fn default_root(app: &App) -> Result<PathBuf, String> {
    Ok(app.config_path.parent().ok_or("no config folder")?.join("railworld"))
}

#[tauri::command]
fn local_stop(app: State<App>) {
    if let Some(child) = app.local.lock().unwrap().take() {
        stop(child);
    }
}

/// Ends the local service the way it waits for: its input closed. It stops its servers first, within a minute or
/// two; it is left to do that on its own.
fn stop(mut child: Child) {
    drop(child.stdin.take());
    std::thread::spawn(move || {
        let _ = child.wait();
    });
}

/// A call to a service: GET or POST of a path, the JSON it answers.
#[tauri::command]
async fn api(app: State<'_, App>, target: String, method: String, path: String, body: Option<Value>) -> Result<Value, String> {
    let (url, token) = app.target(&target)?;
    let req = request(&method, &format!("{url}{path}"), &token);
    let response = match body {
        Some(body) => req.send_json(body),
        None => req.call(),
    };
    response.map_err(failure)?.into_json().map_err(|e| e.to_string())
}

/// Saves a job's file (world.zip, mods.zip) where the user chooses; returns where, or nothing if they did not.
#[tauri::command]
async fn download(app: State<'_, App>, target: String, id: String, file: String, name: String) -> Result<Option<String>, String> {
    let Some(path) = rfd::FileDialog::new().set_file_name(&name).save_file() else {
        return Ok(None);
    };
    let (url, token) = app.target(&target)?;
    // A pack or a world of some GB: the server may first make it, and a proxy before it may hold the stream a while,
    // longer than the half minute other requests wait for a reply.
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout_read(Duration::from_secs(600)).build();
    let mut req = agent.request("GET", &format!("{url}/jobs/{id}/{file}"));
    if let Some(token) = &token {
        req = req.set("Authorization", &format!("Bearer {token}"));
    }
    let response = req.call().map_err(failure)?;
    // A proxy passing the file on in pieces drops Content-Length; railworld names the size in a header of its own too.
    let expected: Option<u64> =
        ["Content-Length", "X-Railworld-Size"].iter().find_map(|h| response.header(h).and_then(|v| v.parse().ok()).filter(|n| *n > 0));
    // Into a file beside it first: a download broken off leaves no half file under the name asked for, which a
    // launcher would take for the pack and refuse.
    let part = path.with_extension(format!("{}.part", path.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_default()));
    let key = format!("{target}/{id}/{file}");
    let result = (|| {
        use std::io::{Read, Write};
        let mut out = std::fs::File::create(&part).map_err(|e| format!("{}: {e}", part.display()))?;
        let mut reader = response.into_reader();
        let mut buf = vec![0u8; 1 << 20];
        let mut got: u64 = 0;
        loop {
            if CANCELLED.lock().unwrap().remove(&key) {
                return Err(CANCELLED_TEXT.to_string());
            }
            let n = reader.read(&mut buf).map_err(|e| format!("Download abgebrochen nach {} MB: {e}", got >> 20))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).map_err(|e| format!("{}: {e}", part.display()))?;
            got += n as u64;
            DOWNLOADS.lock().unwrap().insert(key.clone(), (got, expected));
        }
        out.sync_all().map_err(|e| e.to_string())?;
        if expected.is_some_and(|n| n != got) {
            return Err(format!("Download unvollständig: {got} von {} Bytes", expected.unwrap()));
        }
        if file.ends_with(".zip") || file.ends_with(".mrpack") {
            check_zip(&part)?;
        }
        std::fs::rename(&part, &path).map_err(|e| format!("{}: {e}", path.display()))
    })();
    DOWNLOADS.lock().unwrap().remove(&key);
    // A stop asked for after the last block was read is too late, and must not stop the next download of the file.
    CANCELLED.lock().unwrap().remove(&key);
    if let Err(e) = result {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    Ok(Some(path.to_string_lossy().into()))
}

/// Downloads under way, by target/job/file: bytes so far and the whole, where the server told it.
static DOWNLOADS: Mutex<std::collections::BTreeMap<String, (u64, Option<u64>)>> = Mutex::new(std::collections::BTreeMap::new());

/// Downloads asked to stop, by the same keys: the next block read ends them, and their file beside goes.
static CANCELLED: Mutex<std::collections::BTreeSet<String>> = Mutex::new(std::collections::BTreeSet::new());
/// What a download stopped by hand ends with; the app tells it from a failure by it.
const CANCELLED_TEXT: &str = "abgebrochen";

/// Stops a download under way (target/job/file). One still waiting for the server to pack its file stops as soon as
/// the first data come.
#[tauri::command]
fn cancel_download(key: String) {
    CANCELLED.lock().unwrap().insert(key);
}

/// How far the downloads under way are, for the app to show while they run.
#[tauri::command]
fn downloads() -> Value {
    let map = DOWNLOADS.lock().unwrap();
    serde_json::to_value(&*map).unwrap_or(Value::Null)
}

/// Whether a downloaded zip is whole: its end record (the last 22 bytes and up to 64 KB of comment) is there. A
/// stream cut short without its length known ends without it.
fn check_zip(path: &std::path::Path) -> Result<(), String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let len = f.metadata().map_err(|e| e.to_string())?.len();
    let tail = len.min(22 + 65_535);
    f.seek(SeekFrom::Start(len - tail)).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; tail as usize];
    f.read_exact(&mut buf).map_err(|e| e.to_string())?;
    if buf.windows(4).any(|w| w == [0x50, 0x4b, 0x05, 0x06]) {
        Ok(())
    } else {
        Err(format!("Download unvollständig: nach {} MB brach die Verbindung ab, bitte noch einmal laden", len / (1 << 20)))
    }
}

/// The same hash railworld gives its mods: FNV-1a over the bytes, a check of sameness.
fn fnv1a(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

/// Makes a server's mods the same as this machine's mods folder: sends what it lacks or has otherwise, takes away
/// what it has beyond. Returns how many were sent, taken away and are there now.
#[tauri::command]
async fn sync_mods(app: State<'_, App>, target: String) -> Result<Value, String> {
    let folder = app.config().local.mods;
    if folder.is_empty() {
        return Err("Im Einstellungsdialog fehlt noch der Mods-Ordner.".into());
    }
    let mut local: Vec<(String, Vec<u8>)> = Vec::new();
    for entry in std::fs::read_dir(&folder).map_err(|e| format!("{folder}: {e}"))?.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.ends_with(".jar") {
            local.push((name, std::fs::read(entry.path()).map_err(|e| e.to_string())?));
        }
    }
    if local.is_empty() {
        return Err(format!("Im Mods-Ordner {folder} liegen keine Jars."));
    }
    let (url, token) = app.target(&target)?;
    let there: Vec<Value> = request("GET", &format!("{url}/mods"), &token).call().map_err(failure)?.into_json().map_err(|e| e.to_string())?;
    let hash_of = |name: &str| there.iter().find(|m| m["name"] == name).and_then(|m| m["hash"].as_str().map(str::to_string));
    let mut sent = 0;
    for (name, bytes) in &local {
        if hash_of(name).as_deref() != Some(fnv1a(bytes).as_str()) {
            request("PUT", &format!("{url}/mods/{name}"), &token)
                .timeout(Duration::from_secs(600))
                .send_bytes(bytes)
                .map_err(|e| format!("{name}: {}", failure(e)))?;
            sent += 1;
        }
    }
    let mut removed = 0;
    for m in &there {
        let name = m["name"].as_str().unwrap_or_default();
        if !local.iter().any(|(n, _)| n == name) {
            request("DELETE", &format!("{url}/mods/{name}"), &token).call().map_err(failure)?;
            removed += 1;
        }
    }
    Ok(serde_json::json!({"sent": sent, "removed": removed, "total": local.len()}))
}

/// Whether a service answers at `url` with `token`: its health, or why not.
#[tauri::command]
async fn probe(url: String, token: String) -> Result<Value, String> {
    let token = Some(token).filter(|t| !t.is_empty());
    request("GET", &format!("{}/health", url.trim_end_matches('/')), &token)
        .call()
        .map_err(failure)?
        .into_json()
        .map_err(|e| e.to_string())
}

/// The app's own build: its version (as the updater counts them), its commit, when the railworld it brings last
/// changed (a server's older is outdated), and when the app as a whole last changed (to compare with the newest
/// release).
#[tauri::command]
fn about(handle: tauri::AppHandle) -> Value {
    serde_json::json!({
        "version": handle.package_info().version.to_string(),
        "commit": env!("RAILWORLD_COMMIT"),
        "service_built": env!("RAILWORLD_BUILT").parse::<u64>().unwrap_or(0),
        "studio_built": env!("STUDIO_BUILT").parse::<u64>().unwrap_or(0),
    })
}

/// The newest release of the app on GitHub: when its commit was made and where to get it; nothing if GitHub is out
/// of reach (the app works on without knowing).
#[tauri::command]
async fn latest_release() -> Option<Value> {
    let get = |url: &str| -> Option<Value> {
        agent().get(url).set("User-Agent", "railworld-studio").set("Accept", "application/vnd.github+json").call().ok()?.into_json().ok()
    };
    let release = get("https://api.github.com/repos/Phyroks/railworld/releases/tags/railworld-studio-latest")?;
    let sha = release["target_commitish"].as_str()?.to_string();
    let commit = get(&format!("https://api.github.com/repos/Phyroks/railworld/commits/{sha}"))?;
    let date = commit["commit"]["committer"]["date"].as_str()?.to_string();
    Some(serde_json::json!({"commit": sha, "date": date, "url": release["html_url"]}))
}

/// The newest release's version, if it is newer than this app and has a signed update for this system.
#[tauri::command]
async fn update_check(handle: tauri::AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_updater::UpdaterExt;
    let update = handle.updater().map_err(|e| e.to_string())?.check().await.map_err(|e| e.to_string())?;
    Ok(update.map(|u| u.version))
}

/// Loads the newest release from GitHub, checks its signature, installs it over this app and starts it again. The
/// service on this machine ends first: a job it runs is cancelled and can be ordered again. Tells the window how far
/// it is with `update-progress` events: `{"phase": "download", "done": bytes, "total": bytes or null}`, then
/// `{"phase": "install"}`.
#[tauri::command]
async fn update_install(handle: tauri::AppHandle) -> Result<(), String> {
    use tauri::Emitter;
    use tauri_plugin_updater::UpdaterExt;
    let update = handle
        .updater()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| e.to_string())?
        .ok_or("Auf GitHub liegt keine neuere Version für dieses System.")?;
    let mut done: u64 = 0;
    let progress = handle.clone();
    let bytes = update
        .download(
            move |chunk, total| {
                done += chunk as u64;
                let _ = progress.emit("update-progress", serde_json::json!({"phase": "download", "done": done, "total": total}));
            },
            || {},
        )
        .await
        .map_err(|e| format!("Download: {e}"))?;
    let _ = handle.emit("update-progress", serde_json::json!({"phase": "install"}));
    if let Some(child) = handle.state::<App>().local.lock().unwrap().take() {
        stop(child);
    }
    update.install(bytes).map_err(|e| format!("Installation: {e}"))?;
    handle.restart();
}

/// Opens a web page in the browser.
#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err("only https pages".into());
    }
    #[cfg(target_os = "macos")]
    let mut command = Command::new("open");
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut c = background("cmd");
        c.args(["/C", "start", ""]);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = Command::new("xdg-open");
    command.arg(&url).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Lets the user pick a folder or a file for the settings.
#[tauri::command]
async fn pick(folder: bool) -> Option<String> {
    let dialog = rfd::FileDialog::new();
    let picked = if folder { dialog.pick_folder() } else { dialog.pick_file() };
    picked.map(|p| p.to_string_lossy().into())
}

/// A program the app runs in the background: on Windows without a console window popping up for it.
fn background(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// What the app last put into the mods folder: each jar's name and hash, kept in the folder beside them.
const BUNDLED_RECORD: &str = ".bundled.json";

/// Puts the mods the app brings along into the mods folder, so it builds without any of its own. A jar the user
/// put there under the same name, or changed, stays; one they took out stays out. A jar the app put there and
/// nobody touched gives way to the app's newer one, and goes when the app no longer brings it.
fn seed_mods(bundled: &std::path::Path, folder: &std::path::Path) -> Result<(), String> {
    let Ok(entries) = std::fs::read_dir(bundled) else { return Ok(()) };
    std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let record_path = folder.join(BUNDLED_RECORD);
    let mut record: std::collections::BTreeMap<String, String> =
        std::fs::read_to_string(&record_path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let hash = |path: &std::path::Path| std::fs::read(path).ok().map(|b| fnv1a(&b));
    let mut brought = std::collections::BTreeSet::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.ends_with(".jar") {
            continue;
        }
        brought.insert(name.clone());
        let Some(new) = hash(&entry.path()) else { continue };
        let target = folder.join(&name);
        let put = match (hash(&target), record.get(&name)) {
            // New to this folder.
            (None, None) => true,
            // Taken out by the user.
            (None, Some(_)) => false,
            // The app's own, untouched: replaced by the newer one.
            (Some(there), Some(last)) => there == *last && there != new,
            // The user's own jar of that name.
            (Some(there), None) => {
                if there == new {
                    record.insert(name.clone(), new.clone());
                }
                false
            }
        };
        if put {
            std::fs::copy(entry.path(), &target).map_err(|e| format!("{}: {e}", target.display()))?;
            record.insert(name, new);
        }
    }
    // Jars the app no longer brings: its own untouched ones go (a newer version came under another name).
    record.retain(|name, last| {
        if brought.contains(name) {
            return true;
        }
        let target = folder.join(name);
        if hash(&target).as_ref() == Some(last) {
            let _ = std::fs::remove_file(&target);
        }
        false
    });
    std::fs::write(&record_path, serde_json::to_string_pretty(&record).unwrap()).map_err(|e| e.to_string())
}

/// The app was first published as eu.nevercold.railworld-studio: its folder (settings, mods, worlds) moves to the
/// one of its present name once, and the settings' paths into it move along.
fn move_from_old_name(dir: &std::path::Path) {
    let Some(old) = dir.parent().map(|p| p.join("eu.nevercold.railworld-studio")) else { return };
    if dir.exists() || !old.exists() {
        return;
    }
    if std::fs::rename(&old, dir).is_err() {
        return;
    }
    let config = dir.join("config.json");
    if let Ok(text) = std::fs::read_to_string(&config) {
        let _ = std::fs::write(&config, text.replace(&*old.to_string_lossy(), &dir.to_string_lossy()));
    }
}

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            let dir = app.path().app_config_dir().map_err(|e| e.to_string())?;
            move_from_old_name(&dir);
            let config_path = dir.join("config.json");
            let mut config: Config =
                std::fs::read_to_string(&config_path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
            // Without a mods folder of the user's choosing, the app's own in its settings folder.
            if config.local.mods.is_empty() {
                config.local.mods = dir.join("mods").to_string_lossy().into();
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::fs::write(&config_path, serde_json::to_string_pretty(&config).unwrap());
            }
            if let Ok(resources) = app.path().resource_dir() {
                if let Err(e) = seed_mods(&resources.join("mods"), std::path::Path::new(&config.local.mods)) {
                    eprintln!("the mods the app brings could not be put into the mods folder: {e}");
                }
            }
            app.manage(App { config_path, config: Mutex::new(config), local: Mutex::new(None) });
            Ok(())
        })
        .plugin(tauri_plugin_updater::Builder::new().build())
        .invoke_handler(tauri::generate_handler![
            config_get, config_set, local_start, local_stop, api, download, downloads, cancel_download, pick, sync_mods, probe, about,
            latest_release, update_check, update_install, open_url
        ])
        .build(tauri::generate_context!())
        .expect("Railworld Studio could not start")
        .run(|handle, event| {
            // The local service ends with the app; jobs it was running are cancelled and can be ordered again.
            if let tauri::RunEvent::Exit = event {
                if let Some(child) = handle.state::<App>().local.lock().unwrap().take() {
                    stop(child);
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The app's mods come into the folder; the user's own stay, and the ones they took out stay out.
    #[test]
    fn bundled_mods_give_way_to_the_users() {
        let root = std::env::temp_dir().join(format!("studio-seed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (app, folder) = (root.join("app"), root.join("mods"));
        std::fs::create_dir_all(&app).unwrap();
        let put = |dir: &std::path::Path, name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
        let read = |name: &str| std::fs::read_to_string(folder.join(name)).ok();
        put(&app, "a.jar", "a1");
        put(&app, "b.jar", "b1");
        put(&app, "c.jar", "c1");
        seed_mods(&app, &folder).unwrap();
        assert_eq!((read("a.jar"), read("b.jar")), (Some("a1".into()), Some("b1".into())));

        // The user overrides a, takes b out; the app brings newer a, b and c, and c no more but d.
        put(&folder, "a.jar", "mine");
        std::fs::remove_file(folder.join("b.jar")).unwrap();
        put(&app, "a.jar", "a2");
        put(&app, "b.jar", "b2");
        std::fs::remove_file(app.join("c.jar")).unwrap();
        put(&app, "d.jar", "d1");
        seed_mods(&app, &folder).unwrap();
        assert_eq!(read("a.jar"), Some("mine".into()));
        assert_eq!(read("b.jar"), None);
        assert_eq!(read("c.jar"), None);
        assert_eq!(read("d.jar"), Some("d1".into()));

        // Untouched ones follow the app.
        put(&app, "d.jar", "d2");
        seed_mods(&app, &folder).unwrap();
        assert_eq!(read("d.jar"), Some("d2".into()));
        let _ = std::fs::remove_dir_all(&root);
    }
}

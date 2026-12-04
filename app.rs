//! The plugin's state and what it does with the launcher's messages.
//!
//! Nothing here blocks: an Orbit API call is an `http` request in the reply,
//! and its result comes back later as an `http` message. A `timer` request
//! brings the plugin back to read the server's state again.

use crate::{filtered, group_releases, list, local_job_path, quote, release_format, safe_base, shared_storage, text, Match, PAGE_SIZE};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

const SETTINGS: &str = "settings.json";
const DEFAULT_SERVER: &str = "http://192.168.1.2:34177";
/// The port of the Orbit Zero app on this computer.
pub const ZERO_PORT: u16 = 34179;
const HTTP_LIMIT: u64 = 40 << 20;
pub const BROWSE: &str = "Browse";
pub const DOWNLOADS: &str = "Downloads";
pub const ACCOUNTS: &str = "Sources & accounts";
pub const DEVICES: &str = "Devices";
pub const CONFIG: &str = "Config";
pub const RAR_PASSWORDS: &str = "RAR passwords";
pub const DEFAULT_RAR_PASSWORDS: [&str; 6] = ["www.DLPSGAME.COM", "[DLPSGAME.COM]", "DLPSGAME.COM", "dlpsgame.com", "downloadgameps3.com", "hako"];

/// What the plugin talks to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Nothing but the launcher: the plugin downloads by itself (`local.rs`).
    Local,
    /// The Orbit Zero app on this computer, through its interface for other apps.
    Zero,
    /// The Orbit Store service of a PS5, directly.
    Console,
}
pub const ACCOUNT_ENDPOINTS: [&str; 3] = ["archive-account", "viking-pass", "debrid"];
/// Download states that do not change by themselves.
pub const TERMINAL: [&str; 3] = ["complete", "cancelled", "error"];

pub fn default_filters() -> Value {
    json!({"query":"","source":[],"format":[],"tags":[],"genres":[],"region":"","platform":"","size":"","collection":"all",
        "hideInstalled":false,"sort":"release","minimumScore":"","playtimeRange":"","playStyle":"main"})
}

/// The choices the catalogue offers for the filters.
#[derive(Default)]
pub struct Choices {
    pub sources: BTreeSet<String>,
    pub regions: BTreeSet<String>,
    pub platforms: BTreeSet<String>,
    pub formats: BTreeSet<String>,
    pub genres: BTreeSet<String>,
    pub tags: BTreeSet<String>,
}


/// A catalogue on its way in (see `App::load_step`).
pub(crate) struct Loading {
    /// The timer between its steps.
    task: String,
    /// The request it answers (`r.l.cat:<key>`).
    name: String,
    /// What the server sent, until it is opened.
    body: String,
    /// The catalogue decrypted and read, until it is listed.
    opened: Option<Result<Value, String>>,
}

impl Loading {
    /// What is being done and how far it is (0..1).
    pub(crate) fn progress(&self) -> (&'static str, f64) {
        if self.opened.is_none() { ("Decrypting and reading the catalogue…", 0.35) } else { ("Listing the games…", 0.8) }
    }
}

pub struct App {
    pub(crate) mode: Mode,
    pub(crate) zero_port: u16,
    /// The token Orbit Zero gave this app once the user approved it there.
    pub(crate) zero_token: String,
    /// A connection request waiting for the user's approval in Orbit Zero: (id, secret).
    pub(crate) zero_request: Option<(String, String)>,
    /// Requests Orbit Zero accepted and is still working on.
    pub(crate) zero_ops: Vec<String>,
    /// Games the catalogue has for the filters (Orbit Zero pages them).
    pub(crate) zero_total: usize,
    /// Games Orbit Zero has sent of them so far.
    pub(crate) zero_seen: usize,
    /// The catalogue request the shown games answer (their first part).
    pub(crate) zero_loaded: Option<String>,
    /// Finished computer downloads: job id to the file or folder.
    pub(crate) zero_files: Value,
    /// Ask Orbit Zero to connect without being told to (off once the user disconnects).
    pub(crate) zero_auto: bool,
    /// The folder Orbit Zero keeps computer downloads in ("" until one is seen).
    pub(crate) zero_folder: String,
    /// Counts the actions sent to Orbit Zero: each needs a key of its own.
    pub(crate) zero_actions: u64,
    pub(crate) server: String,
    pub(crate) token: String,
    /// Orbit drive id to the local folder holding the same files.
    pub(crate) mounts: Value,
    /// A server was saved; nothing is asked of Orbit before.
    pub(crate) configured: bool,
    pub(crate) context: Value,
    pub(crate) page: String,
    /// Why the last action did not happen.
    pub(crate) error: String,
    /// Why the server's state could not be read.
    pub(crate) offline: String,
    pub(crate) notice: String,
    pub(crate) system: Value,
    pub(crate) sources: Value,
    pub(crate) groups: Vec<(String, Vec<Value>)>,
    pub(crate) choices: Choices,
    /// What the loaded catalogue was read for (server version, revision, sources).
    catalog_key: Option<String>,
    pub(crate) jobs: Vec<Value>,
    pub(crate) storage: Value,
    pub(crate) favorites: Vec<String>,
    pub(crate) saved: Vec<Value>,
    pub(crate) browser: Value,
    pub(crate) accounts: Value,
    pub(crate) links: Value,
    pub(crate) filters: Value,
    pub(crate) matches: Vec<Match>,
    /// Games of the filtered catalogue the Browse list shows so far; it
    /// grows as the user scrolls to its end.
    pub(crate) shown: usize,
    /// Part of the Browse list's id: a new number is a new list, scrolled to its start.
    pub(crate) list_round: u32,
    /// The next games of Orbit Zero's catalogue are on their way.
    pub(crate) zero_more: bool,
    pub(crate) download_offset: usize,
    pub(crate) download_group: String,
    pub(crate) detail: Option<String>,
    pub(crate) detail_release: Option<String>,
    pub(crate) detail_release_idx: Option<usize>,
    pub(crate) detail_delivery: Option<String>,
    /// A removal waiting for the user's yes: (action, job id).
    pub(crate) confirm: Option<(String, String)>,
    /// Replies to requests made for another server are dropped.
    generation: u32,
    /// Requests of the running refresh still unanswered.
    refreshing: usize,
    /// The running refresh also reads what seldom changes.
    pub(crate) force: bool,
    /// A refresh asked for while one runs (its `force`).
    again: Option<bool>,
    /// Downloads to this computer that run at once (standalone); the rest wait.
    pub(crate) max_active: usize,
    /// A catalogue that arrived and is being opened in steps, so the tab
    /// shows how far it is instead of standing still.
    pub(crate) loading: Option<Loading>,
    /// The download page that is open (standalone): its task and the release it is of.
    pub(crate) page_wait: Option<(String, Value)>,
    /// Actions still unanswered.
    pub(crate) acting: usize,
    timer: u32,
    timer_armed: bool,
    /// The delay of the waiting timer.
    timer_ms: u64,
    finished: BTreeSet<String>,
    /// Part of the ids of secret fields: a new number empties them.
    secret_round: u32,
    /// The same for fields emptied once used (a link, a preset name).
    used_round: u32,
    settings_asked: bool,
    requests: Vec<Value>,
    /// Standalone mode: the catalogues the user added.
    pub(crate) catalogues: Vec<crate::local::Catalogue>,
    /// Counts what standalone mode names (downloads, catalogues, saved filters).
    pub(crate) counter: u64,
    /// Standalone mode: TorBox is the delivery chosen first.
    pub(crate) always_torbox: bool,
    /// Why the TorBox account could not be read ("" when it was).
    pub(crate) torbox_error: String,
    /// Standalone mode: the library folder downloads go to ("": the launcher's download folder).
    pub(crate) download_folder: String,
    pub(crate) card_size: f32,
    pub(crate) rar_passwords: Vec<String>,
    /// A folder the user named that the launcher was asked to add to the library.
    pub(crate) folder_wanted: String,
    /// Standalone mode's favourites and saved filters while an Orbit connection is in use.
    kept_favorites: Vec<String>,
    kept_saved: Vec<Value>,
}

/// Why a request failed, from the server's answer: `{"error": "…"}` or
/// `{"error": {"message": "…"}}`.
fn message_of(error: &Value, status: u64) -> String {
    [text(error, "detail"), text(error, "error"), text(&error["error"], "message")].into_iter().find(|e| !e.is_empty()).map(str::to_owned)
        .unwrap_or_else(|| format!("Orbit returned HTTP {status}"))
}

/// Game or title ids from a list of texts or of objects naming one.
fn id_list(value: &Value) -> Vec<String> {
    list(value, &["items", "favorites"]).iter().filter_map(|v| v.as_str().or_else(|| v.get("gameId").and_then(Value::as_str))).map(str::to_owned).collect()
}

impl App {
    pub fn new() -> Self {
        Self {
            mode: Mode::Local, zero_port: ZERO_PORT, zero_token: String::new(), zero_request: None, zero_ops: vec![], zero_total: 0, zero_seen: 0,
            zero_loaded: None, zero_files: json!({}), zero_auto: true, zero_folder: String::new(), zero_actions: 0,
            server: DEFAULT_SERVER.into(), token: String::new(), mounts: json!({}), configured: false, context: json!({}),
            page: DOWNLOADS.into(), error: String::new(), offline: String::new(),
            notice: "Starting…".into(),
            system: json!({}), sources: json!({}), groups: vec![], choices: Choices::default(), catalog_key: None, jobs: vec![],
            storage: json!([]), favorites: vec![], saved: vec![], browser: json!({}), accounts: json!({}), links: json!({}),
            filters: default_filters(), matches: vec![], shown: PAGE_SIZE, list_round: 0, zero_more: false, download_offset: 0, download_group: "All".into(),
            detail: None, detail_release: None, detail_release_idx: None, detail_delivery: None, confirm: None, max_active: crate::local::DEFAULT_ACTIVE, loading: None, page_wait: None, generation: 0, refreshing: 0, force: false, again: None, acting: 0, timer: 0,
            timer_armed: false, timer_ms: 0, finished: BTreeSet::new(), secret_round: 0, used_round: 0, settings_asked: false, requests: vec![],
            rar_passwords: DEFAULT_RAR_PASSWORDS.iter().map(|p| (*p).to_owned()).collect(),
            catalogues: vec![], counter: 0, always_torbox: false, torbox_error: String::new(), download_folder: String::new(), card_size: 150.0, folder_wanted: String::new(), kept_favorites: vec![], kept_saved: vec![],
        }
    }

    /// Forget everything read from the server and talk to `mode` from now
    /// on; answers still on their way are dropped. Settings stay.
    pub(crate) fn reset(&mut self, mode: Mode) {
        let was_local = self.mode == Mode::Local;
        if was_local && mode != Mode::Local { self.local_suspend(); }
        let (favorites, saved) = if was_local { (std::mem::take(&mut self.favorites), std::mem::take(&mut self.saved)) } else { (std::mem::take(&mut self.kept_favorites), std::mem::take(&mut self.kept_saved)) };
        *self = Self {
            rar_passwords: std::mem::take(&mut self.rar_passwords),
            catalogues: std::mem::take(&mut self.catalogues), counter: self.counter, always_torbox: self.always_torbox, max_active: self.max_active, download_folder: std::mem::take(&mut self.download_folder), kept_favorites: favorites, kept_saved: saved,
            mode, zero_port: self.zero_port, zero_token: std::mem::take(&mut self.zero_token), zero_actions: self.zero_actions, zero_auto: self.zero_auto,
            server: std::mem::take(&mut self.server), token: std::mem::take(&mut self.token), configured: self.configured,
            mounts: self.mounts.take(), context: self.context.take(), page: self.page.clone(), generation: self.generation.wrapping_add(1),
            timer: self.timer, timer_armed: self.timer_armed, timer_ms: self.timer_ms, secret_round: self.secret_round, used_round: self.used_round,
            settings_asked: true, requests: std::mem::take(&mut self.requests), ..Self::new()
        };
        if mode == Mode::Local {
            self.favorites = std::mem::take(&mut self.kept_favorites);
            self.saved = std::mem::take(&mut self.kept_saved);
            // The catalogues are read again by the refresh that follows.
            for catalogue in &mut self.catalogues { catalogue.loaded = false; }
        }
    }

    /// The answer to the request queued last may be at most `limit` bytes.
    pub(crate) fn limit_last(&mut self, limit: u64) {
        if let Some(request) = self.requests.last_mut() { request["limit"] = json!(limit); }
    }

    /// The answer to the request queued last comes back base64-encoded, so binary survives.
    pub(crate) fn base64_last(&mut self) {
        if let Some(request) = self.requests.last_mut() { request["response_encoding"] = json!("base64"); }
    }

    /// A refresh waits for answers.
    pub(crate) fn busy_reading(&self) -> bool { self.refreshing > 0 }
    /// Empty the fields that are emptied once used.
    pub(crate) fn clear_used(&mut self) { self.used_round += 1; }
    /// Whether TorBox is the delivery offered first.
    pub(crate) fn prefers_torbox(&self) -> bool {
        if self.mode == Mode::Local { self.always_torbox } else { self.account("debrid")["alwaysUseTorBox"] == true }
    }

    /// The folders of the NitroLeaps library, as the launcher names them.
    pub(crate) fn library_folders(&self) -> Vec<String> {
        let mut all: Vec<String> = Vec::new();
        for folder in list(&self.context["library_roots"], &[]).iter().filter_map(Value::as_str).chain([text(&self.context, "games_dir")]) {
            if !folder.is_empty() && !all.iter().any(|a| a == folder) { all.push(folder.to_owned()); }
        }
        all
    }

    /// Whether a saved file is already inside a launcher library folder.
    pub(crate) fn path_in_library(&self, path: &str) -> bool {
        let path = crate::normalize_path(path);
        !path.is_empty() && crate::library_roots(&self.context).iter().any(|root| {
            path == *root || path.starts_with(&format!("{}/", root.trim_end_matches('/')))
        })
    }

    /// Where standalone downloads go: the library folder the user chose,
    /// else (none chosen, or it left the library) the launcher's download folder.
    pub(crate) fn download_dir(&self) -> String {
        if !self.download_folder.is_empty() && self.library_folders().contains(&self.download_folder) { self.download_folder.clone() } else { text(&self.context, "download_dir").to_owned() }
    }

    pub(crate) fn requests_push(&mut self, request: Value) { self.requests.push(request); }

    /// The id of secret field `name` (emptied after every action).
    pub(crate) fn secret(&self, name: &str) -> String { format!("{name}~{}", self.secret_round) }
    /// The id of field `name`, emptied once used.
    pub(crate) fn used(&self, name: &str) -> String { format!("{name}~u{}", self.used_round) }

    /// Where a download may go: with Orbit Zero its destinations, with a PS5
    /// the drives that are library folders here.
    pub(crate) fn locations(&self) -> Vec<(Value, String)> {
        if self.mode == Mode::Zero {
            return list(&self.storage, &[]).iter().filter(|d| d["available"] == true).map(|d| (d.clone(), text(d, "label").to_owned())).collect();
        }
        if self.mode == Mode::Local {
            // One place: the download folder in use.
            let folder = self.download_dir();
            return vec![(json!({"id":"local","label":"Download folder","path":folder}), folder)];
        }
        shared_storage(&self.storage, &self.context, &self.mounts)
    }
    pub(crate) fn account(&self, endpoint: &str) -> &Value { &self.accounts[endpoint] }
    pub(crate) fn busy(&self) -> bool { self.refreshing > 0 || self.acting > 0 }

    /// The sources TorBox can fetch for the connected account.
    fn torbox_sources(&self) -> Vec<String> {
        if self.mode == Mode::Local {
            return if self.context["torbox"] == true { self.choices.sources.iter().cloned().collect() } else { vec![] };
        }
        let debrid = self.account("debrid");
        if debrid["connected"] != true { return vec![]; }
        list(&debrid["hosts"], &[]).iter().filter(|h| h["available"] == true).map(|h| text(h, "sourceId").to_owned()).collect()
    }

    pub(crate) fn refilter(&mut self) {
        // Orbit Zero filters and pages the catalogue itself.
        if self.mode == Mode::Zero { return; }
        let installed: Vec<String> = list(&self.context["games"], &[]).iter().map(|g| text(g, "title_id").to_owned()).filter(|t| !t.is_empty()).collect();
        self.matches = filtered(&self.groups, &self.filters, &self.favorites, &installed, &self.torbox_sources());
    }

    /// The id of the Browse list.
    pub(crate) fn list_id(&self) -> String { format!("games:{}", self.list_round) }

    /// Other games than before: the Browse list starts over at its top.
    pub(crate) fn restart_list(&mut self) {
        self.shown = PAGE_SIZE;
        self.list_round = self.list_round.wrapping_add(1);
    }

    /// Handle one launcher message; `None` keeps the current view.
    pub fn handle(&mut self, message: &Value) -> Option<Value> {
        match text(message, "type") {
            "context" => {
                self.context = message.clone();
                // The folder the user named is in the library now: downloads go there.
                let wanted = crate::normalize_path(&self.folder_wanted);
                if let Some(folder) = self.library_folders().into_iter().find(|f| !wanted.is_empty() && crate::normalize_path(f) == wanted) {
                    self.download_folder = folder;
                    self.folder_wanted.clear();
                    self.save();
                }
                if !self.settings_asked {
                    // The first refresh starts when the saved settings arrive.
                    self.settings_asked = true;
                    self.requests.push(json!({"type":"read_state","name":SETTINGS}));
                }
                self.refilter();
                if self.mode == Mode::Local { self.local_notice(); }
            }
            "state" => {
                if text(message, "name") == crate::local::JOBS && self.mode == Mode::Local {
                    self.local_load(text(message, "text"));
                    return Some(json!({"view":{"widgets":self.render()},"requests":std::mem::take(&mut self.requests)}));
                }
                if text(message, "name") != SETTINGS { return None; }
                let saved: Value = serde_json::from_str(text(message, "text")).unwrap_or(Value::Null);
                if !text(&saved, "server").is_empty() {
                    self.server = text(&saved, "server").to_owned();
                    self.configured = true;
                }
                self.zero_token = text(&saved, "zeroToken").to_owned();
                // Settings written before standalone mode existed name no mode: those with a token talk to Orbit Zero.
                self.mode = match text(&saved, "mode") {
                    "console" => Mode::Console,
                    "zero" => Mode::Zero,
                    "" if !self.zero_token.is_empty() => Mode::Zero,
                    _ => Mode::Local,
                };
                self.counter = saved["counter"].as_u64().unwrap_or(0);
                self.always_torbox = saved["alwaysTorbox"] == true;
                self.max_active = saved["simultaneousDownloads"].as_u64().map_or(crate::local::DEFAULT_ACTIVE, |n| (n as usize).clamp(1, crate::local::MOST_ACTIVE));
                self.download_folder = text(&saved, "downloadFolder").to_owned();
                if let Some(passwords) = saved["rarPasswords"].as_array() {
                    self.rar_passwords = passwords.iter().filter_map(Value::as_str).filter(|p| !p.is_empty() && p.len() <= 256 && !p.chars().any(char::is_control)).map(str::to_owned).collect();
                }
                let mut catalogue_urls: Vec<String> = list(&saved["catalogues"], &[]).iter().filter_map(Value::as_str).filter(|u| crate::local::link_kind(u) == Ok("web")).map(str::to_owned).collect();
                if catalogue_urls.is_empty() && saved.get("catalogues").is_none() && self.configured { catalogue_urls.push(crate::local::DEFAULT_CATALOGUE_URL.to_owned()); }
                self.catalogues = catalogue_urls.iter().map(|url| {
                    self.counter += 1;
                    crate::local::Catalogue { key: self.counter, url: url.clone(), name: String::new(), releases: vec![], error: String::new(), loaded: false }
                }).collect();
                self.kept_favorites = id_list(&saved["favorites"]);
                self.kept_saved = list(&saved["presets"], &[]).iter().filter(|p| !text(p, "id").is_empty()).cloned().collect();
                self.zero_port = saved["zeroPort"].as_u64().and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0).unwrap_or(ZERO_PORT);
                self.zero_actions = saved["zeroActions"].as_u64().unwrap_or(0);
                self.zero_auto = saved["zeroAuto"] != false;
                self.page = match self.mode {
                    Mode::Local if self.catalogues.is_empty() => DOWNLOADS,
                    Mode::Console if !self.configured => CONFIG,
                    Mode::Zero if self.zero_token.is_empty() => CONFIG,
                    _ => BROWSE,
                }.into();
                if self.mode == Mode::Local {
                    self.favorites = std::mem::take(&mut self.kept_favorites);
                    self.saved = std::mem::take(&mut self.kept_saved);
                    self.requests.push(json!({"type":"read_state","name":crate::local::JOBS}));
                }
                self.token = text(&saved, "token").to_owned();
                if saved["mounts"].is_object() { self.mounts = saved["mounts"].clone(); }
                self.refresh(true);
            }
            "http" | "torbox" => { if !self.http(message) { return None; } }
            "download" | "extract" => { if !self.local_task(message) { return None; } }
            "download_page" => { if !self.local_page(message) { return None; } }
            "timer" if text(message, "task").starts_with("load|") => { if !self.load_step(text(message, "task")) { return None; } }
            "timer" => {
                if text(message, "task") != self.timer.to_string() { return None; }
                self.timer_armed = false;
                self.refresh(false);
            }
            "event" => { if !self.event(message) { return None; } }
            _ => return None,
        }
        Some(json!({"view":{"widgets":self.render()},"requests":std::mem::take(&mut self.requests)}))
    }

    pub(crate) fn save(&mut self) {
        let local = self.mode == Mode::Local;
        let mode = match self.mode { Mode::Local => "local", Mode::Zero => "zero", Mode::Console => "console" };
        let settings = json!({"mode":mode,"counter":self.counter,"alwaysTorbox":self.always_torbox,"simultaneousDownloads":self.max_active,"downloadFolder":self.download_folder,"rarPasswords":self.rar_passwords,
            "catalogues":self.catalogues.iter().map(|c| c.url.as_str()).collect::<Vec<_>>(),
            "favorites":if local { &self.favorites } else { &self.kept_favorites },"presets":if local { &self.saved } else { &self.kept_saved },"zeroPort":self.zero_port,"zeroToken":self.zero_token,
            "zeroActions":self.zero_actions,"zeroAuto":self.zero_auto,"server":if self.configured { self.server.as_str() } else { "" },"token":self.token,"mounts":self.mounts});
        self.requests.push(json!({"type":"write_state","name":SETTINGS,"text":settings.to_string()}));
    }

    /// Ask Orbit: GET without `body`, else `method` with it as JSON. The
    /// answer comes to [`App::http`] under `name`.
    fn call(&mut self, name: &str, method: &str, path: &str, body: Option<Value>) -> Result<(), String> {
        let base = safe_base(&self.server)?;
        let mut headers = json!({"Accept":"application/json"});
        if !self.token.is_empty() { headers["Authorization"] = json!(format!("Bearer {}", self.token)); }
        self.send(name, method, format!("{base}/api/v1{path}"), headers, body);
        Ok(())
    }

    /// Queue one request; its answer comes to [`App::http`] under `name`.
    pub(crate) fn send(&mut self, name: &str, method: &str, url: String, mut headers: Value, body: Option<Value>) {
        let mut request = json!({"type":"http","task":format!("{}|{name}",self.generation),"method":method,"url":url,"limit":HTTP_LIMIT});
        if let Some(body) = body {
            headers["Content-Type"] = json!("application/json");
            request["body"] = json!(body.to_string());
        }
        request["headers"] = headers;
        self.requests.push(request);
        if name.starts_with("r.") { self.refreshing += 1 } else { self.acting += 1 }
    }

    /// Queue one call to the TorBox API on the user's account (the launcher
    /// adds the key); its answer comes to [`App::http`] under `name`.
    pub(crate) fn torbox(&mut self, name: &str, method: &str, path: &str, query: Value, form: Option<Value>, file: Option<String>) {
        let mut request = json!({"type":"torbox","task":format!("{}|{name}",self.generation),"method":method,"path":path,"query":query,"limit":HTTP_LIMIT});
        if let Some(form) = form { request["form"] = form; }
        if let Some(file) = file { request["file"] = json!(file); }
        self.requests.push(request);
        if name.starts_with("r.") { self.refreshing += 1 } else { self.acting += 1 }
    }

    /// The games of catalogue `value` and the choices they give the filters.
    pub(crate) fn set_catalog(&mut self, value: &Value) {
        self.groups = group_releases(value);
        self.choices = Choices::default();
        for release in self.groups.iter().flat_map(|(_, releases)| releases) {
            let or = |key: &str, none: &str| Some(text(release, key)).filter(|v| !v.is_empty()).unwrap_or(none).to_owned();
            self.choices.sources.insert(or("sourceId", "unknown"));
            self.choices.regions.insert(or("region", "unknown"));
            self.choices.platforms.insert(or("platform", "ps5"));
            self.choices.formats.insert(release_format(release).to_owned());
            self.choices.tags.extend(list(&release["tags"], &[]).iter().filter_map(Value::as_str).map(str::to_owned));
        }
        for (_, releases) in &self.groups {
            self.choices.genres.extend(crate::genres(text(&releases[0], "genre")));
        }
        self.choices.formats.extend(["ZIP", "7Z", "RAR"].map(str::to_owned));
        self.refilter();
    }

    /// One read of the running refresh.
    fn read(&mut self, name: &str) {
        let path = format!("/{}", name.rsplit('.').next().unwrap_or(name));
        if let Err(e) = self.call(&format!("r.{name}"), "GET", &path, None) { self.offline = e; }
    }

    fn post(&mut self, name: &str, path: &str, body: Value) -> Result<(), String> {
        self.call(&format!("a.{name}"), "POST", path, Some(body))
    }

    /// Read the server's state again; `force` also reads what seldom changes
    /// (the catalogue, the accounts). One refresh runs at a time.
    pub(crate) fn refresh(&mut self, force: bool) {
        if self.mode == Mode::Console && !self.configured { return; }
        if self.refreshing > 0 {
            self.again = Some(self.again.unwrap_or(false) || force);
            return;
        }
        self.force = force;
        match self.mode {
            Mode::Local => self.local_refresh(),
            Mode::Zero => self.zero_refresh(),
            Mode::Console => self.read("system"),
        }
    }

    /// The running refresh has all its answers: start the one asked for
    /// meanwhile, or come back later.
    pub(crate) fn refreshed(&mut self) {
        if let Some(force) = self.again.take() {
            self.refresh(force);
        } else if self.mode == Mode::Local && !self.local_waiting() {
            // Downloads and extractions report by themselves; only TorBox is asked again.
        } else {
            // Downloads and a provider verification move: look sooner. A
            // sooner timer replaces the waiting one (whose answer is ignored).
            let watching = self.mode == Mode::Local || self.page == DOWNLOADS || self.browser["active"] == true || self.zero_request.is_some() || !self.zero_ops.is_empty();
            let ms = if watching { 3000 } else { 10000 };
            if !self.timer_armed || ms < self.timer_ms {
                self.timer = self.timer.wrapping_add(1);
                self.timer_armed = true;
                self.timer_ms = ms;
                self.requests.push(json!({"type":"timer","task":self.timer.to_string(),"ms":ms}));
            }
        }
    }

    /// The next step of opening the catalogue that arrived (`loading`); false
    /// when the timer is not its own.
    fn load_step(&mut self, task: &str) -> bool {
        if !self.loading.as_ref().is_some_and(|l| l.task == task) { return false; }
        let mut loading = self.loading.take().unwrap();
        if loading.opened.is_none() {
            use base64::Engine;
            loading.opened = Some(base64::engine::general_purpose::STANDARD.decode(&loading.body)
                .map_err(|_| "The launcher returned invalid base64 catalogue data".to_owned())
                .and_then(|bytes| crate::local::decrypt_orbit_catalogue(&bytes))
                .and_then(|plain| serde_json::from_slice::<Value>(&plain).map_err(|_| "The decrypted Orbit catalogue is not valid JSON".to_owned())));
            loading.body = String::new();
            self.requests.push(json!({"type":"timer","task":loading.task,"ms":250}));
            self.requests.push(json!({"type":"status","text":"Orbit Store: listing the games…"}));
            self.loading = Some(loading);
            return true;
        }
        let answer = loading.opened.take().unwrap();
        if let Some(local) = loading.name.strip_prefix("r.l.") {
            self.refreshing = self.refreshing.saturating_sub(1);
            self.local_answer(local, answer);
            if self.refreshing == 0 { self.refreshed(); }
        } else if let Some(local) = loading.name.strip_prefix("a.l.") {
            self.acting = self.acting.saturating_sub(1);
            self.local_answer(local, answer);
        }
        let games = self.groups.len();
        self.requests.push(json!({"type":"status","text":format!("Orbit Store: catalogue loaded, {games} game{}.", if games == 1 { "" } else { "s" })}));
        true
    }

    /// An `http` message; false when it answers a request to another server.
    fn http(&mut self, message: &Value) -> bool {
        let Some((generation, name)) = text(message, "task").split_once('|') else { return false };
        if generation != self.generation.to_string() { return false; }
        let status = message["status"].as_u64().unwrap_or(0);
        // An encrypted catalogue is thousands of games: decrypting, reading
        // and listing it takes a moment, so it is done in steps between
        // which the tab shows the progress (`load_step`).
        if self.loading.is_none() && message["ok"] == true && (200..300).contains(&status) && !text(message, "body_base64").is_empty()
            && (name.starts_with("r.l.cat:") || name.starts_with("a.l.cat:")) {
            let task = format!("load|{generation}|{name}");
            self.requests.push(json!({"type":"timer","task":task,"ms":250}));
            // Also in the launcher's status bar: the tab may not be the page shown.
            self.requests.push(json!({"type":"status","text":"Orbit Store: decrypting and reading the catalogue…"}));
            self.loading = Some(Loading { task, name: name.to_owned(), body: text(message, "body_base64").to_owned(), opened: None });
            return true;
        }
        let who = if text(message, "type") == "torbox" { "TorBox" } else if self.mode == Mode::Local { "The server" } else { "Orbit" };
        let is_local_catalogue = name.starts_with("r.l.cat:") || name.starts_with("a.l.cat:");
        let answer: Result<Value, String> = if message["ok"] != true {
            Err(if who == "Orbit" { format!("Orbit request failed: {}", text(message, "error")) } else { format!("{who} did not answer: {}", text(message, "error")) })
        } else if (300..400).contains(&status) {
            // The launcher follows no redirect, so the token stays with this server.
            Err(if who == "Orbit" { "Orbit redirected the API request; configure its final server URL".into() } else { format!("{who} sent a redirect; use the final address") })
        } else if is_local_catalogue && (200..300).contains(&status) && !text(message, "body_base64").is_empty() {
            use base64::Engine;
            base64::engine::general_purpose::STANDARD.decode(text(message, "body_base64"))
                .map_err(|_| "The launcher returned invalid base64 catalogue data".to_owned())
                .and_then(|bytes| crate::local::decrypt_orbit_catalogue(&bytes))
                .and_then(|plain| serde_json::from_slice::<Value>(&plain).map_err(|_| "The decrypted Orbit catalogue is not valid JSON".to_owned()))
        } else {
            match (serde_json::from_str::<Value>(text(message, "body")), (200..300).contains(&status)) {
                (Ok(value), true) => Ok(value),
                (Ok(value), false) => Err(message_of(&value, status).replace("Orbit returned", &format!("{who} returned"))),
                (Err(_), true) if is_local_catalogue => Err("The catalogue response was not JSON and the launcher did not provide its binary-safe body_base64 field. Update NitroLeaps to support response_encoding=base64.".into()),
                (Err(_), true) => Err(format!("{who} returned invalid JSON")),
                (Err(_), false) => Err(format!("{who} returned HTTP {status}")),
            }
        };
        if let Some(local) = name.strip_prefix("r.l.") {
            self.refreshing = self.refreshing.saturating_sub(1);
            self.local_answer(local, answer);
            if self.refreshing == 0 { self.refreshed(); }
            return true;
        }
        if let Some(local) = name.strip_prefix("a.l.") {
            self.acting = self.acting.saturating_sub(1);
            self.local_answer(local, answer);
            return true;
        }
        if let Some(name) = name.strip_prefix("r.") {
            self.refreshing = self.refreshing.saturating_sub(1);
            match name.strip_prefix("z.") {
                Some(name) => self.zero_read_answer(name, answer, status),
                None => self.read_answer(name, answer),
            }
            if self.refreshing == 0 { self.refreshed(); }
        } else if let Some(name) = name.strip_prefix("a.") {
            self.acting = self.acting.saturating_sub(1);
            match (answer, name.strip_prefix("z.")) {
                (Ok(value), Some(name)) => self.zero_action_answer(name, value),
                (Ok(value), None) => self.action_answer(name, value),
                (Err(e), _) => self.error = e,
            }
        }
        true
    }

    fn read_answer(&mut self, name: &str, answer: Result<Value, String>) {
        if let Some(endpoint) = name.strip_prefix("account.") {
            self.accounts[endpoint] = answer.unwrap_or_else(|e| json!({"error":e}));
            if endpoint == "debrid" { self.refilter(); }
            return;
        }
        let value = match answer {
            Ok(value) => value,
            Err(e) => { self.offline = e; return; }
        };
        match name {
            "system" => {
                let paired = value["paired"] == true;
                if !paired && value["localSessionAvailable"] == true && self.token.is_empty() {
                    self.read("session");
                    return;
                }
                self.system = value;
                self.offline.clear();
                if !paired {
                    self.notice = "Pair with Orbit using the code shown by your server.".into();
                    return;
                }
                for name in ["sources", "downloads", "browser"] { self.read(name); }
                if self.page == ACCOUNTS || self.force {
                    for endpoint in ACCOUNT_ENDPOINTS { self.read(&format!("account.{endpoint}")); }
                }
                if text(&self.links, "state") == "checking" { self.read("links"); }
            }
            "session" => {
                if !text(&value, "token").is_empty() {
                    self.token = text(&value, "token").to_owned();
                    self.save();
                    self.read("system");
                } else {
                    self.offline = "Orbit opened no local session; pair with a code".into();
                }
            }
            "sources" => {
                let key = format!("{}|{}|{value}", self.system["version"], self.system["catalogueRevision"]);
                self.sources = value;
                if self.force || self.catalog_key.as_deref() != Some(&key) {
                    self.catalog_key = Some(key);
                    for name in ["catalog", "favorites", "filters", "storage"] { self.read(name); }
                }
                self.notice = format!("Connected to Orbit {} · {} games", text(&self.system, "version"), self.groups.len());
            }
            "catalog" => {
                self.set_catalog(&value);
                self.notice = format!("Connected to Orbit {} · {} games", text(&self.system, "version"), self.groups.len());
            }
            "favorites" => { self.favorites = id_list(&value); self.refilter(); }
            "filters" => self.saved = list(&value, &["items", "filters"]).to_vec(),
            "storage" => self.storage = value,
            "downloads" => self.set_jobs(list(&value, &["jobs", "items", "downloads"]).to_vec()),
            "browser" => self.browser = value,
            "links" => self.links = value,
            _ => {}
        }
    }

    /// The server's downloads as they are now.
    pub(crate) fn set_jobs(&mut self, jobs: Vec<Value>) {
        self.jobs = jobs;
        let completed: BTreeSet<String> = self.jobs.iter().filter(|j| text(j, "status") == "complete").map(|j| text(j, "id").to_owned()).collect();
        // A newly finished download is a new game in the shared library.
        if completed.difference(&self.finished).next().is_some() { self.requests.push(json!({"type":"rescan"})); }
        self.finished = completed;
    }

    fn action_answer(&mut self, name: &str, value: Value) {
        match name {
            "pair" => {
                if text(&value, "token").is_empty() {
                    self.error = "Orbit pairing response did not contain a token".into();
                    return;
                }
                self.token = text(&value, "token").to_owned();
                self.save();
                self.refresh(true);
            }
            "favorite" => { self.favorites = id_list(&value); self.refilter(); }
            "filters" => {
                self.saved = list(&value, &["items", "filters"]).to_vec();
                self.used_round += 1;
            }
            "download" => {
                self.page = DOWNLOADS.into();
                self.detail = None;
                self.refresh(false);
            }
            "browser" => self.browser = value,
            "links" => {
                self.links = value;
                self.used_round += 1;
                self.refresh(false);
            }
            "job" => {
                self.used_round += 1;
                self.refresh(false);
            }
            "sources" => {
                self.sources = value;
                self.catalog_key = None;
                self.refresh(true);
            }
            other => {
                if let Some(endpoint) = other.strip_prefix("account.") {
                    self.accounts[endpoint] = value;
                    self.refresh(true);
                }
            }
        }
    }

    /// The storage location the user chose, if it is a shared one.
    pub(crate) fn chosen_storage(&self, fields: &Value) -> Result<String, String> {
        let locations = self.locations();
        let chosen = Some(text(fields, "storage")).filter(|s| !s.is_empty()).or_else(|| locations.first().map(|(d, _)| text(d, "id"))).unwrap_or("");
        locations.iter().map(|(d, _)| text(d, "id")).find(|id| *id == chosen && !id.is_empty()).map(str::to_owned)
            .ok_or_else(|| if self.mode == Mode::Zero { "Choose where the download goes" } else { "Select an Orbit storage location that shares a NitroLeaps library folder" }.to_string())
    }

    /// Take the filters from the fields as they are now.
    fn read_filters(&mut self, fields: &Value) {
        self.filters["query"] = json!(text(fields, "query"));
        if let Some(val) = fields.get("filter:card_size").and_then(Value::as_str) {
            if let Ok(sz) = val.parse::<f32>() {
                self.card_size = sz.clamp(100.0, 320.0);
            }
        }
        for key in default_filters().as_object().into_iter().flatten().map(|(k, _)| k.as_str()).filter(|k| *k != "query") {
            let Some(value) = fields.get(format!("filter:{key}")).and_then(Value::as_str) else { continue };
            self.filters[key] = match key {
                "source" | "format" | "tags" | "genres" => json!(value.split(',').map(str::trim).filter(|v| !v.is_empty()).collect::<Vec<_>>()),
                "hideInstalled" => json!(value == "hide"),
                _ => json!(value),
            };
        }
        self.restart_list();
        self.refilter();
    }

    /// An `event` message; false when nothing changed.
    fn event(&mut self, message: &Value) -> bool {
        let id = text(message, "id");
        let empty = json!({});
        let fields = message.get("fields").unwrap_or(&empty);
        // Typing in a field and choices read when a button is pressed change nothing.
        let known = ["rar-password-remove:", "games:", "tab:", "filter:", "details:", "favorite:", "preset:", "delete-preset:", "job:", "account:", "catalogue-remove:", "release:", "delivery:", "slots:", "copy:"].iter().any(|p| id.starts_with(p))
            || matches!(id, "rar-password-add" | "refresh" | "console-connect" | "zero-connect" | "zero-disconnect" | "local-connect" | "catalogue-add" | "torbox-pref" | "download_folder" | "folder-use" | "pair" | "map" | "unmap" | "apply" | "reset" | "back" | "save-filter" | "download" | "add-folder"
                | "provider" | "add-link" | "cancel-browser" | "download_group" | "jobs-next" | "jobs-previous" | "confirm" | "dismiss" | "sources-save")
            || (id == "query" && message["submit"] == true);
        if !known { return false; }
        self.error.clear();
        if let Err(e) = self.act(id, message, fields) { self.error = e; }
        self.secret_round += 1;
        true
    }

    fn act(&mut self, id: &str, message: &Value, fields: &Value) -> Result<(), String> {
        let field = |name: &str| text(fields, name);
        if id == "rar-password-add" {
            let password = text(fields, &self.used("rar_password"));
            if password.is_empty() || password.len() > 256 || password.chars().any(char::is_control) { return Err("Enter a password of 1–256 bytes without control characters".into()); }
            if !self.rar_passwords.iter().any(|p| p == password) { self.rar_passwords.push(password.to_owned()); }
            self.clear_used();
            self.save();
            return Ok(());
        }
        if let Some(index) = id.strip_prefix("rar-password-remove:") {
            if let Some(index) = index.parse::<usize>().ok().filter(|i| *i < self.rar_passwords.len()) {
                self.rar_passwords.remove(index);
                self.save();
            }
            return Ok(());
        }
        if id == "zero-connect" || id == "zero-disconnect" { return self.zero_connect(id == "zero-connect", fields); }
        if id == "local-connect" { return self.local_connect(); }
        if self.mode == Mode::Local && self.local_act(id, fields)? { return Ok(()); }
        if self.mode == Mode::Zero && !id.starts_with("tab:") && !matches!(id, "refresh" | "console-connect" | "back" | "download_group" | "jobs-next" | "jobs-previous") {
            return self.zero_act(id, fields);
        }
        if let Some(tab) = id.strip_prefix("tab:") {
            if ![BROWSE, DOWNLOADS, ACCOUNTS, DEVICES, CONFIG, RAR_PASSWORDS].contains(&tab) { return Ok(()); }
            self.page = tab.into();
            self.detail = None;
            // Downloads opens on all of them, whatever was shown last.
            if tab == DOWNLOADS { self.download_group = "All".into(); self.download_offset = 0; }
            self.refresh(tab == ACCOUNTS && self.mode != Mode::Local);
        } else if id == "refresh" {
            self.refresh(true);
        } else if id == "console-connect" {
            let address = field("ps5_address").trim();
            if address.is_empty() || address.contains(['/', ' ', '@']) { return Err("Enter your PS5's IP address".into()); }
            let port = Some(field("ps5_port").trim()).filter(|p| !p.is_empty()).unwrap_or("34177");
            let host = if address.contains(':') && !address.starts_with('[') { format!("[{address}]") } else { address.to_owned() };
            let base = safe_base(&format!("http://{host}:{port}"))?;
            let typed = text(fields, &self.secret("token")).trim();
            let token = if !typed.is_empty() { typed.to_owned() } else if safe_base(&self.server).as_deref() == Ok(&base) { self.token.clone() } else { String::new() };
            self.reset(Mode::Console);
            self.server = base;
            self.token = token;
            self.configured = true;
            self.notice = "Connecting…".into();
            self.save();
            self.refresh(true);
        } else if id == "pair" {
            let code = text(fields, &self.secret("pair_code")).trim().to_owned();
            if code.is_empty() { return Err("Enter the pairing code your Orbit server shows".into()); }
            self.post("pair", "/pair", json!({"code":code}))?;
        } else if id == "map" {
            let (drive, root) = (field("map_storage"), field("map_root"));
            let known = list(&self.storage, &["locations", "items", "drives"]).iter().any(|d| text(d, "id") == drive) && !drive.is_empty();
            if !known || !crate::library_roots(&self.context).iter().any(|r| r == root) {
                return Err("Choose a server drive and a NitroLeaps library folder".into());
            }
            if !self.mounts.is_object() { self.mounts = json!({}); }
            self.mounts[drive] = json!(root);
            self.save();
        } else if id == "unmap" {
            self.mounts = json!({});
            self.save();
        } else if id == "reset" {
            self.filters = default_filters();
            self.restart_list();
            self.refilter();
        } else if id.starts_with("games:") {
            // The end of the list came into view: show the next games.
            if id == self.list_id() { self.shown = (self.shown + PAGE_SIZE).min(self.matches.len().max(PAGE_SIZE)); }
        } else if id == "apply" || id == "query" || id.starts_with("filter:") {
            self.read_filters(fields);
        } else if let Some(title) = id.strip_prefix("copy:") {
            self.notice = format!("Copied \"{title}\"");
            self.requests_push(json!({"type":"status","text":format!("Copied \"{title}\"")}));
        } else if let Some(game) = id.strip_prefix("details:") {
            if self.groups.iter().any(|(g, _)| g == game) {
                self.detail = Some(game.to_owned());
                self.detail_release = None;
                self.detail_release_idx = None;
                self.detail_delivery = None;
            }
        } else if let Some(rel) = id.strip_prefix("release:") {
            if let Ok(idx) = rel.parse::<usize>() {
                self.detail_release_idx = Some(idx);
            } else {
                self.detail_release = Some(rel.to_owned());
            }
        } else if let Some(del) = id.strip_prefix("delivery:") {
            self.detail_delivery = Some(del.to_owned());
        } else if id == "back" {
            self.detail = None;
            self.detail_release = None;
            self.detail_release_idx = None;
            self.detail_delivery = None;
        } else if let Some(game) = id.strip_prefix("favorite:") {
            let favorite = !self.favorites.iter().any(|f| f == game);
            self.post("favorite", "/favorites", json!({"gameId":game,"favorite":favorite}))?;
        } else if id == "save-filter" {
            let name = text(fields, &self.used("preset_name")).trim().to_owned();
            if name.is_empty() { return Err("Name the saved filters".into()); }
            self.post("filters", "/filters", json!({"action":"save","page":"games","name":name,"filters":self.filters}))?;
        } else if let Some(preset) = id.strip_prefix("preset:") {
            let preset = self.saved.iter().find(|p| text(p, "id") == preset).ok_or("These saved filters are gone")?;
            let mut filters = default_filters();
            for (key, value) in preset["filters"].as_object().unwrap_or(&Map::new()) {
                if filters.get(key).is_some() { filters[key] = value.clone(); }
            }
            self.filters = filters;
            self.restart_list();
            self.refilter();
        } else if let Some(preset) = id.strip_prefix("delete-preset:") {
            self.post("filters", "/filters", json!({"action":"delete","id":preset}))?;
        } else if id == "download" || id == "provider" {
            let releases = self.detail.as_ref().and_then(|d| self.groups.iter().find(|(g, _)| g == d)).map(|(_, r)| r.as_slice()).unwrap_or(&[]);
            let field_rel = field("release");
            let field_opt = if field_rel.is_empty() { None } else { Some(field_rel) };
            let chosen_idx = field_opt
                .and_then(|id| releases.iter().position(|r| text(r, "id") == id))
                .or_else(|| self.detail_release_idx.filter(|&i| i < releases.len()))
                .or_else(|| self.detail_release.as_deref().and_then(|id| releases.iter().position(|r| text(r, "id") == id)))
                .unwrap_or_else(|| if field_opt.is_none() && self.detail_release.is_none() { 0 } else { usize::MAX });
            let release = releases.get(chosen_idx).ok_or("Select a download option")?.clone();
            let storage = self.chosen_storage(fields)?;
            if id == "provider" {
                self.post("browser", "/browser", json!({"action":"start","returnToOrbit":true,"releaseId":text(&release, "id"),"storageId":storage}))?;
            } else {
                let debrid = self.account("debrid");
                let delivery = self.detail_delivery.as_deref().or_else(|| Some(field("delivery")).filter(|d| !d.is_empty())).unwrap_or_else(|| if debrid["alwaysUseTorBox"] == true { "torbox" } else { "direct" }).to_owned();
                if delivery == "torbox" {
                    let host = list(&debrid["hosts"], &[]).iter().find(|h| text(h, "sourceId") == text(&release, "sourceId"));
                    let limit = host.and_then(|h| h["maxFileSize"].as_f64()).filter(|l| *l > 0.0);
                    let fits = limit.is_none_or(|l| release["sizeBytes"].as_f64().unwrap_or(0.0) <= l);
                    if debrid["connected"] != true || !host.is_some_and(|h| h["available"] == true) || !fits {
                        return Err("TorBox is unavailable for this source or file size".into());
                    }
                }
                self.post("download", "/downloads", json!({"releaseId":text(&release, "id"),"storageId":storage,"delivery":delivery}))?;
            }
        } else if id == "add-link" {
            let link = text(fields, &self.used("download_link")).trim().to_owned();
            if !link.starts_with("https://") || link.contains(char::is_whitespace) { return Err("Enter a direct HTTPS download link".into()); }
            let storage = self.chosen_storage(fields)?;
            self.post("links", "/links", json!({"urls":[link],"storageId":storage}))?;
        } else if id == "cancel-browser" {
            self.post("browser", "/browser", json!({"action":"cancel","id":self.browser["id"]}))?;
        } else if id == "download_group" {
            if let Some(group) = message["value"].as_str().filter(|g| ["All", "Active", "Finished", "Failed", "Cancelled"].contains(g)) {
                self.download_group = group.to_owned();
                self.download_offset = 0;
            }
        } else if id == "jobs-next" {
            self.download_offset += PAGE_SIZE;
        } else if id == "jobs-previous" {
            self.download_offset = self.download_offset.saturating_sub(PAGE_SIZE);
        } else if let Some(rest) = id.strip_prefix("job:") {
            let (action, job_id) = rest.split_once(':').ok_or("Unknown download action")?;
            let job = self.jobs.iter().find(|j| text(j, "id") == job_id).ok_or("This download is gone")?.clone();
            match action {
                "cancel-delete" | "remove" | "forget" => self.confirm = Some((action.to_owned(), job_id.to_owned())),
                "install-local" => {
                    let path = local_job_path(&job, &self.locations()).ok_or("The completed package is not accessible in the shared library")?;
                    self.requests.push(json!({"type":"install_package","path":path,"title":text(&job, "title")}));
                }
                "pause" | "resume" | "retry" | "cancel" | "move-up" | "move-down" | "replace-link" | "refresh-link" | "archive-password" => {
                    let mut body = json!({"deletePartial":false});
                    if action == "replace-link" {
                        let link = text(fields, &self.used("download_link")).trim();
                        if !link.starts_with("https://") || link.contains(char::is_whitespace) { return Err("Enter the replacement HTTPS link above".into()); }
                        body = json!({"url":link});
                    }
                    if action == "archive-password" { body["password"] = json!(text(fields, &self.secret("archive_password"))); }
                    self.post("job", &format!("/downloads/{}/{action}", quote(job_id)), body)?;
                }
                _ => return Err("Unknown download action".into()),
            }
        } else if id == "confirm" {
            let Some((action, job_id)) = self.confirm.take() else { return Ok(()) };
            if action != "cancel-delete" && self.system["historyRemovalAvailable"] == true {
                self.post("job", "/history", json!({"action":"remove","ids":[job_id],"choice":"keep","remember":false}))?;
            } else {
                let cancelled = self.jobs.iter().any(|j| text(j, "id") == job_id && text(j, "status") == "cancelled");
                let command = if action == "cancel-delete" { "cancel" } else if cancelled { "forget" } else { "remove" };
                self.post("job", &format!("/downloads/{}/{command}", quote(&job_id)), json!({"deletePartial":action == "cancel-delete"}))?;
            }
        } else if id == "dismiss" {
            self.confirm = None;
        } else if id == "sources-save" {
            let enabled_now: Vec<&str> = list(&self.sources["enabled"], &[]).iter().filter_map(Value::as_str).collect();
            let enabled: Vec<&str> = list(&self.sources["options"], &[]).iter().map(|s| text(s, "id")).filter(|id| {
                fields.get(format!("source:{id}")).and_then(Value::as_bool).unwrap_or_else(|| enabled_now.contains(id))
            }).collect();
            self.post("sources", "/sources", json!({"enabled":enabled,"acknowledged":true,"noticeVersion":self.sources.get("noticeVersion").cloned().unwrap_or(json!(0))}))?;
        } else if let Some(rest) = id.strip_prefix("account:") {
            let (endpoint, action) = rest.split_once(':').ok_or("Unknown account action")?;
            let mut body = json!({"action":action});
            match (endpoint, action) {
                ("archive-account", "sign-in") => {
                    body["email"] = json!(field("email").trim());
                    body["password"] = json!(text(fields, &self.secret("password")));
                }
                ("archive-account", "sign-out") | ("debrid", "refresh" | "disconnect") | ("viking-pass", "check" | "forget") => {}
                ("debrid", "connect") => body["apiKey"] = json!(text(fields, &self.secret("api_key")).trim()),
                ("debrid", "preferences") => body["alwaysUseTorBox"] = json!(fields["always_torbox"] == true),
                ("viking-pass", "save") => body["pass"] = json!(text(fields, &self.secret("viking_pass")).trim()),
                ("browser", "viking-account" | "viking-check") => body["returnTarget"] = json!("browser"),
                _ => return Err("Unknown account action".into()),
            }
            self.post(&format!("account.{endpoint}"), &format!("/{endpoint}"), body)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter_text;

    /// Check `widget` as the launcher does: known type, known keys, right kinds of value.
    fn check(widget: &Value) {
        let kind = widget["type"].as_str().expect("widget type");
        let (texts, numbers, flags, lists): (&[&str], &[&str], &[&str], &[&str]) = match kind {
            "title" => (&["text", "subtitle"], &[], &[], &[]),
            "heading" => (&["text"], &[], &[], &[]),
            "text" => (&["text", "style"], &[], &[], &[]),
            "button" => (&["id", "text", "hint"], &[], &["enabled", "primary"], &[]),
            "link" => (&["id", "text"], &[], &[], &[]),
            "input" => (&["id", "value", "hint", "label"], &["width"], &["secret"], &[]),
            "checkbox" => (&["id", "text"], &[], &["value"], &[]),
            "select" => (&["id", "label", "value"], &[], &[], &["options"]),
            "progress" => (&["text"], &["value"], &[], &[]),
            "image" => (&["src", "id"], &["width", "height"], &[], &[]),
            "row" | "column" => (&[], &[], &[], &["children"]),
            "card" => (&["id"], &["width"], &["selected"], &["children"]),
            "space" => (&[], &["size"], &[], &[]),
            "grid" => (&["id"], &["columns"], &[], &["children"]),
            "list" => (&["id"], &["row_height", "height", "item_width"], &["more"], &["rows"]),
            "scroll" => (&["id"], &["height"], &[], &["children"]),
            other => panic!("unexpected widget {other}"),
        };
        for (key, value) in widget.as_object().unwrap() {
            let ok = key == "type" || (texts.contains(&key.as_str()) && value.is_string()) || (numbers.contains(&key.as_str()) && value.is_number())
                || (flags.contains(&key.as_str()) && value.is_boolean()) || (lists.contains(&key.as_str()) && value.is_array());
            assert!(ok, "{kind}.{key} = {value}");
        }
        if kind == "text" { assert!(["", "normal", "strong", "weak", "mono", "error", "small"].contains(&text(widget, "style"))); }
        if kind == "image" { assert!(text(widget, "src").starts_with("https://") || text(widget, "src").is_empty()); }
        if kind == "select" { assert!(widget.get("value").is_some()); }
        for option in list(&widget["options"], &[]) {
            assert!(option["value"].is_string() && option["label"].is_string() && option.as_object().unwrap().len() == 2);
        }
        list(&widget["children"], &[]).iter().chain(list(&widget["rows"], &[])).for_each(check);
    }

    /// Every widget of the reply, children included.
    fn widgets(reply: &Value) -> Vec<Value> {
        fn walk(w: &Value, out: &mut Vec<Value>) {
            out.push(w.clone());
            list(&w["children"], &[]).iter().chain(list(&w["rows"], &[])).for_each(|c| walk(c, out));
        }
        let mut out = Vec::new();
        list(&reply["view"]["widgets"], &[]).iter().for_each(|w| walk(w, &mut out));
        out
    }

    fn has(reply: &Value, id: &str) -> bool { widgets(reply).iter().any(|w| text(w, "id") == id) }
    fn says(reply: &Value, what: &str) -> bool { widgets(reply).iter().any(|w| text(w, "text").contains(what)) }

    /// A stand-in Orbit server and the launcher's side of the conversation.
    struct Orbit {
        app: App,
        state: Value,
        /// (method, path, body) of every request, oldest first.
        calls: Vec<(String, String, Value)>,
        saved: Option<String>,
        other: Vec<Value>,
        timers: Vec<Value>,
    }

    impl Orbit {
        fn new() -> Self {
            let state = json!({
                "system": {"version":"1.9.7","paired":true,"catalogueRevision":7,"historyRemovalAvailable":false},
                "sources": {"options":[{"id":"s1","label":"Source One"},{"id":"s2","label":"Source Two"}],"enabled":["s1"],"noticeVersion":3},
                "catalog": [
                    {"id":"r1","gameId":"g1","title":"Game One","titleId":"PPSA00001","sourceId":"s1","provider":"One","sizeBytes":11.6e9,"releaseDate":"2025-01-01",
                     "cover":"https://img.example/g1.jpg","genre":"Action","tagline":"A tagline","publisher":"Pub","requiredFirmware":"11.60","tags":["Co-op"],
                     "insights":{"metacritic":{"score":88},"howLongToBeat":{"mainMinutes":740}}},
                    {"id":"r2","gameId":"g1","title":"Game One","titleId":"PPSA00001","sourceId":"s2","sizeBytes":12e9},
                    {"id":"r3","gameId":"g2","title":"Second Game","titleId":"PPSA00002","sourceId":"s2","sizeBytes":24.3e9,"releaseDate":"2024-01-01"},
                ],
                "favorites": ["g2"],
                "filters": [{"id":"p1","page":"games","name":"Big ones","filters":{"size":"medium","sort":"title","genres":["Action"]}}],
                "storage": [{"id":"d1","label":"Drive","path":"/data/orbit","freeBytes":5e11}],
                "downloads": [
                    {"id":"j1","gameId":"g1","title":"Game One","filename":"one.pkg","status":"downloading","received":5.8e9,"total":11.6e9,"speed":2e7,"storageId":"d1"},
                    {"id":"j2","title":"Second Game","filename":"two.pkg","status":"complete","received":24.3e9,"total":24.3e9,"storageId":"d1","output":"/data/orbit/two.pkg"},
                    {"id":"j3","title":"Broken","filename":"three.rar","status":"error","error":"Link expired","canReplaceLink":true,"canRefreshLink":true,"canEnterArchivePassword":true},
                    {"id":"j4","title":"Stopped","status":"cancelled"},
                ],
                "browser": {"available":true,"active":false,"vikingAccountAvailable":true,"vikingBrowserState":"Signed out"},
                "archive-account": {"signedIn":false},
                "viking-pass": {"state":"No saved pass"},
                "debrid": {"connected":true,"alwaysUseTorBox":false,"hosts":[{"sourceId":"s1","available":true,"maxFileSize":1e10}]},
                "links": {"state":"idle","items":[]},
            });
            Self { app: App::new(), state, calls: vec![], saved: None, other: vec![], timers: vec![] }
        }

        /// What Orbit answers: (status, body).
        fn answer(&mut self, method: &str, path: &str, body: &Value) -> (u64, Value) {
            let name = path.trim_start_matches('/');
            match (method, name) {
                ("GET", _) if self.state.get(name).is_some() => (200, self.state[name].clone()),
                ("POST", "pair") => if body["code"] == "1234" { (200, json!({"token":"fresh"})) } else { (403, json!({"error":"Wrong pairing code"})) },
                ("POST", "favorites") => {
                    let mut now: Vec<Value> = list(&self.state["favorites"], &[]).iter().filter(|f| **f != body["gameId"]).cloned().collect();
                    if body["favorite"] == true { now.push(body["gameId"].clone()); }
                    self.state["favorites"] = json!(now);
                    (200, json!(now))
                }
                ("POST", "filters") => {
                    if body["action"] == "delete" { self.state["filters"] = json!([]); }
                    else { self.state["filters"].as_array_mut().unwrap().push(json!({"id":"p2","page":"games","name":body["name"],"filters":body["filters"]})); }
                    (200, self.state["filters"].clone())
                }
                ("POST", "sources") => { self.state["sources"]["enabled"] = body["enabled"].clone(); (200, self.state["sources"].clone()) }
                ("POST", "downloads") => if body["storageId"] == "d1" { (200, json!({"id":"j9"})) } else { (400, json!({"error":"Unknown storage"})) },
                ("POST", "debrid") => { self.state["debrid"]["alwaysUseTorBox"] = body["alwaysUseTorBox"].clone(); (200, self.state["debrid"].clone()) }
                ("POST", "browser") => { self.state["browser"]["active"] = json!(body["action"] == "start"); self.state["browser"]["id"] = json!("b1"); (200, self.state["browser"].clone()) }
                ("POST", "links") => (200, json!({"state":"done","items":[{"filename":"x.pkg","state":"queued","message":""}]})),
                ("POST", _) => (200, json!({"ok":true})),
                _ => (404, json!({"error":"Not found"})),
            }
        }

        /// Hand `message` to the plugin, then answer its requests until none is left.
        fn send(&mut self, message: Value) -> Option<Value> {
            let mut last = None;
            let mut queue = vec![message];
            while !queue.is_empty() {
                let Some(reply) = self.app.handle(&queue.remove(0)) else { continue };
                assert!(reply.as_object().unwrap().keys().all(|k| k == "view" || k == "requests"));
                assert!(reply["view"].as_object().unwrap().keys().all(|k| k == "widgets"));
                list(&reply["view"]["widgets"], &[]).iter().for_each(check);
                for request in list(&reply["requests"], &[]) {
                    match text(request, "type") {
                        "http" => {
                            let path = text(request, "url").strip_prefix("http://orbit.test:34179/api/v1").expect("the configured server").to_owned();
                            let body: Value = serde_json::from_str(text(request, "body")).unwrap_or(Value::Null);
                            assert_eq!(request["headers"]["Authorization"].as_str().map(str::to_owned), Some(self.app.token.clone()).filter(|t| !t.is_empty()).map(|t| format!("Bearer {t}")));
                            let (status, answer) = self.answer(text(request, "method"), &path, &body);
                            self.calls.push((text(request, "method").to_owned(), path, body));
                            queue.push(json!({"type":"http","task":request["task"],"ok":true,"status":status,"body":answer.to_string()}));
                        }
                        "read_state" => queue.push(json!({"type":"state","name":request["name"],"text":self.saved})),
                        "write_state" => self.saved = Some(text(request, "text").to_owned()),
                        "timer" => self.timers.push(request.clone()),
                        _ => self.other.push(request.clone()),
                    }
                }
                last = Some(reply);
            }
            last
        }

        fn click(&mut self, id: &str, fields: Value) -> Value {
            self.send(json!({"type":"event","id":id,"fields":fields})).unwrap_or_else(|| panic!("{id} changed nothing"))
        }

        fn last_post(&self) -> (String, Value) {
            self.posts().last().map(|(path, body)| (path.to_string(), (*body).clone())).expect("a POST")
        }

        fn posts(&self) -> Vec<(&str, &Value)> {
            self.calls.iter().filter(|c| c.0 == "POST").map(|c| (c.1.as_str(), &c.2)).collect()
        }

        /// A plugin connected to the server, with its library folder mapped to the server's drive.
        fn connected() -> Self {
            let mut o = Self::new();
            o.saved = Some(json!({"mode":"console","server":"http://orbit.test:34179","token":"secret","mounts":{"d1":"/games"}}).to_string());
            o.send(json!({"type":"context","api":1,"games":[{"title_id":"PPSA00002"}],"library_roots":["/games"],"games_dir":"/games","download_dir":"/games","scanning":false}));
            assert_eq!((o.app.groups.len(), o.app.matches.len(), o.app.error.as_str(), o.app.offline.as_str()), (2, 2, "", ""));
            assert!(!o.app.busy());
            o
        }
    }

    #[test]
    fn a_new_plugin_asks_for_the_server_then_pairs() {
        let mut o = Orbit::new();
        o.state["system"] = json!({"version":"1.9.7","paired":false});
        o.saved = Some(json!({"mode":"zero","zeroAuto":false}).to_string());
        let first = o.send(json!({"type":"context","library_roots":[],"games_dir":"/games"})).unwrap();
        assert!(o.calls.is_empty(), "nothing is asked before a server is saved");
        assert!(has(&first, "zero-connect") && says(&first, "Shared game library"));
        assert!(!has(&first, "sources-save") && !has(&first, "map") && !has(&first, "tab:Devices") && !has(&first, "console-connect"), "one simple page to start from");
        let body = &list(&first["view"]["widgets"], &[]).last().unwrap().clone();
        assert_eq!((text(body, "type"), text(body, "id")), ("scroll", "page:Config"), "the page scrolls under the tabs");
        let token = o.app.secret("token");
        let reply = o.click("console-connect", json!({"ps5_address":"orbit.test","ps5_port":"34179", token: ""}));
        assert_eq!(o.app.mode, Mode::Console);
        assert_eq!(o.calls.iter().map(|c| c.1.as_str()).collect::<Vec<_>>(), ["/system"]);
        assert!(says(&reply, "Pair with Orbit"));
        assert!(o.saved.as_deref().unwrap().contains("http://orbit.test:34179\""));
        let code = o.app.secret("pair_code");
        o.click("pair", json!({code: "0000"}));
        assert_eq!(o.app.error, "Wrong pairing code");
        o.state["system"]["paired"] = json!(true);
        let code = o.app.secret("pair_code");
        o.click("pair", json!({code: " 1234 "}));
        assert_eq!((o.app.token.as_str(), o.app.groups.len(), o.app.error.as_str()), ("fresh", 2, ""));
        assert!(o.saved.as_deref().unwrap().contains("fresh"));
        assert_eq!(o.timers.len(), 1, "one timer waits at a time");
    }

    #[test]
    fn browse_shows_covers_filters_presets_and_pages() {
        let mut o = Orbit::connected();
        let page = o.click("tab:Browse", json!({}));
        let all = widgets(&page);
        assert_eq!(all.iter().filter(|w| w["type"] == "image").map(|w| (text(w, "src"), text(w, "id"))).collect::<Vec<_>>(),
            [("https://img.example/g1.jpg", "details:g1"), ("", "details:g2")], "a game without a cover keeps its place");
        let games = all.iter().find(|w| w["type"] == "list").unwrap();
        assert_eq!((text(games, "id"), games["more"] == false, list(&games["rows"], &[]).len()), (o.app.list_id().as_str(), true, 1));
        let row = &games["rows"][0];
        assert_eq!((text(row, "type"), row["columns"].as_u64(), list(&row["children"], &[]).len()), ("grid", Some(6), 2));
        assert!(list(&row["children"], &[]).iter().all(|c| c["type"] == "card" && c["children"][0]["type"] == "column"), "cards of one size");
        assert_eq!(text(list(&page["view"]["widgets"], &[]).last().unwrap(), "type"), "list", "the list scrolls by itself, under the filters");
        // The list shows more games when its end comes into view.
        o.app.shown = 1;
        let short = o.click("tab:Browse", json!({}));
        let games = widgets(&short).into_iter().find(|w| w["type"] == "list").unwrap();
        assert!(games["more"] == true && has(&short, "details:g1") && !has(&short, "details:g2"));
        assert!(o.send(json!({"type":"event","id":"games:stale","value":"end","fields":{}})).is_some() && o.app.shown == 1);
        let longer = o.send(json!({"type":"event","id":text(&games, "id"),"value":"end","fields":{}})).unwrap();
        assert!(has(&longer, "details:g2") && o.app.shown > 1);
        assert!(says(&page, "2 games · 2 shown") && says(&page, "Score 88") && says(&page, "About 12.3 h") && says(&page, "11.60 GB"));
        for id in ["filter:source", "filter:genres", "filter:tags", "filter:sort", "filter:size", "filter:platform", "filter:hideInstalled", "preset:p1", "details:g2", "favorite:g1"] {
            assert!(has(&page, id), "{id}");
        }
        let genres = all.iter().find(|w| text(w, "id") == "filter:genres").unwrap();
        assert_eq!(list(&genres["options"], &[]).iter().map(|o| text(o, "value")).collect::<Vec<_>>(), ["", "Action"]);
        // A choice applies at once; typing does nothing until Enter or Search.
        assert!(o.send(json!({"type":"event","id":"query","value":"sec","fields":{"query":"sec"}})).is_none());
        let found = o.send(json!({"type":"event","id":"query","value":"sec","submit":true,"fields":{"query":"sec"}})).unwrap();
        assert!(says(&found, "1 games") && has(&found, "details:g2") && !has(&found, "details:g1"));
        let hidden = o.click("filter:hideInstalled", json!({"query":"","filter:hideInstalled":"hide"}));
        assert!(has(&hidden, "details:g1") && !has(&hidden, "details:g2"), "g2 is in the launcher's library");
        let torbox = o.click("filter:source", json!({"query":"","filter:hideInstalled":"","filter:source":"torbox"}));
        assert!(has(&torbox, "details:g1") && !has(&torbox, "details:g2"), "TorBox fetches s1 only");
        o.click("reset", json!({}));
        assert_eq!(o.app.matches.len(), 2);
        o.click("preset:p1", json!({}));
        assert_eq!((filter_text(&o.app.filters, "size"), filter_text(&o.app.filters, "genres"), o.app.matches.len()), ("medium".into(), "Action".into(), 1));
        let name = o.app.used("preset_name");
        o.click("save-filter", json!({name.clone(): "Mine"}));
        assert_eq!(o.posts().last().unwrap().1["name"], "Mine");
        assert_eq!(o.app.saved.len(), 2);
        assert_ne!(o.app.used("preset_name"), name, "the name field empties once used");
        o.click("delete-preset:p1", json!({}));
        assert!(o.app.saved.is_empty());
        o.click("favorite:g1", json!({}));
        assert_eq!(o.app.favorites, ["g2", "g1"]);
    }

    #[test]
    fn a_game_page_starts_downloads() {
        let mut o = Orbit::connected();
        let page = o.click("details:g1", json!({}));
        assert!(says(&page, "A tagline") && says(&page, "Required firmware: 11.60") && has(&page, "release") && has(&page, "provider"));
        let storage = widgets(&page).into_iter().find(|w| text(w, "id") == "storage").unwrap();
        assert_eq!((text(&storage, "value"), text(&storage["options"][0], "label")), ("d1", "Drive → /games (500.00 GB free)"));
        o.click("download", json!({"release":"r1","storage":"d1","delivery":"torbox"}));
        assert_eq!(o.app.error, "TorBox is unavailable for this source or file size", "11.6 GB is over the host's limit");
        o.click("download", json!({"release":"nope","storage":"d1"}));
        assert_eq!(o.app.error, "Select a download option");
        o.click("download", json!({"release":"r2","storage":"other"}));
        assert!(o.app.error.contains("storage location"));
        let before = o.calls.len();
        let after = o.click("download", json!({"release":"r2","storage":"d1","delivery":"direct"}));
        assert_eq!(o.calls[before], ("POST".into(), "/downloads".into(), json!({"releaseId":"r2","storageId":"d1","delivery":"direct"})));
        assert_eq!((o.app.page.as_str(), o.app.detail.is_none(), o.app.error.as_str()), (DOWNLOADS, true, ""));
        assert!(has(&after, "job:pause:j1"));
        o.click("tab:Browse", json!({}));
        o.click("details:g1", json!({}));
        let verifying = o.click("provider", json!({}));
        assert_eq!(o.last_post(), ("/browser".to_owned(), json!({"action":"start","returnToOrbit":true,"releaseId":"r1","storageId":"d1"})));
        assert!(has(&verifying, "cancel-browser"));
        o.click("cancel-browser", json!({}));
        assert_eq!(o.posts().last().unwrap().1["action"], "cancel");
    }

    #[test]
    fn downloads_are_grouped_and_controlled() {
        let mut o = Orbit::connected();
        assert_eq!(o.other, [json!({"type":"rescan"})], "a finished download rescans the library once");
        let active = o.click("tab:Downloads", json!({}));
        assert_eq!(o.timers.last().unwrap()["ms"], 3000);
        for id in ["job:pause:j1", "job:cancel:j1", "job:cancel-delete:j1", "add-link", "download_group"] { assert!(has(&active, id), "{id}"); }
        assert!(has(&active, "job:forget:j2") && says(&active, "5.80 GB / 11.60 GB · 50%"), "Downloads opens on all of them");
        let active = o.send(json!({"type":"event","id":"download_group","value":"Active","fields":{}})).unwrap();
        assert!(!has(&active, "job:forget:j2") && has(&active, "job:pause:j1"));
        assert!(widgets(&active).iter().any(|w| text(w, "src") == "https://img.example/g1.jpg"));
        o.click("job:pause:j1", json!({}));
        assert_eq!(o.last_post(), ("/downloads/j1/pause".to_owned(), json!({"deletePartial":false})));
        let asking = o.click("job:cancel-delete:j1", json!({}));
        assert!(has(&asking, "confirm") && o.posts().last().unwrap().0 == "/downloads/j1/pause", "nothing is deleted before the yes");
        o.click("confirm", json!({}));
        assert_eq!(o.last_post(), ("/downloads/j1/cancel".to_owned(), json!({"deletePartial":true})));

        let finished = o.send(json!({"type":"event","id":"download_group","value":"Finished","fields":{}})).unwrap();
        assert!(says(&finished, "Shared file: /games/two.pkg") && !has(&finished, "job:install-local:j2") && has(&finished, "job:forget:j2"));
        o.click("job:install-local:j2", json!({}));
        assert_eq!(o.other.last().unwrap(), &json!({"type":"install_package","path":"/games/two.pkg","title":"Second Game"}));
        o.click("job:forget:j2", json!({}));
        o.click("dismiss", json!({}));
        assert!(o.app.confirm.is_none());
        o.state["system"]["historyRemovalAvailable"] = json!(true);
        o.click("refresh", json!({}));
        o.click("job:forget:j2", json!({}));
        o.click("confirm", json!({}));
        assert_eq!(o.last_post(), ("/history".to_owned(), json!({"action":"remove","ids":["j2"],"choice":"keep","remember":false})));

        let failed = o.send(json!({"type":"event","id":"download_group","value":"Failed","fields":{}})).unwrap();
        for id in ["job:retry:j3", "job:replace-link:j3", "job:refresh-link:j3", "job:archive-password:j3"] { assert!(has(&failed, id), "{id}"); }
        assert!(says(&failed, "Link expired"));
        let (link, password) = (o.app.used("download_link"), o.app.secret("archive_password"));
        o.click("job:replace-link:j3", json!({link.clone(): "http://plain"}));
        assert!(o.app.error.contains("HTTPS"));
        let link_now = o.app.used("download_link");
        o.click("job:replace-link:j3", json!({link_now: "https://host/file.rar"}));
        assert_eq!(o.last_post(), ("/downloads/j3/replace-link".to_owned(), json!({"url":"https://host/file.rar"})));
        o.click("job:archive-password:j3", json!({o.app.secret("archive_password"): "pw"}));
        assert_eq!(o.posts().last().unwrap().1["password"], "pw");
        assert_ne!(o.app.secret("archive_password"), password, "secret fields empty after every action");
        o.click("job:forget:../x", json!({}));
        assert_eq!(o.app.error, "This download is gone");

        o.click("add-link", json!({o.app.used("download_link"): "https://host/new.pkg", "storage":"d1"}));
        assert_eq!(o.last_post(), ("/links".to_owned(), json!({"urls":["https://host/new.pkg"],"storageId":"d1"})));
        let cancelled = o.send(json!({"type":"event","id":"download_group","value":"Cancelled","fields":{}})).unwrap();
        assert!(has(&cancelled, "job:resume:j4") && says(&cancelled, "x.pkg: queued"));
    }

    #[test]
    fn sources_and_accounts_are_managed() {
        let mut o = Orbit::connected();
        let page = o.click("tab:Sources & accounts", json!({}));
        assert!(!has(&page, "connect") && !has(&page, "map"), "the connection is on the Config page");
        for id in ["source:s1", "source:s2", "sources-save", "account:debrid:connect", "always_torbox",
            "account:archive-account:sign-in", "email", "account:viking-pass:save", "account:browser:viking-check"] {
            assert!(has(&page, id), "{id}");
        }
        assert!(says(&page, "TorBox connected") && says(&page, "Not signed in") && says(&page, "s1: available"));
        let boxes: Vec<(String, bool)> = widgets(&page).iter().filter(|w| w["type"] == "checkbox").map(|w| (text(w, "id").to_owned(), w["value"] == true)).collect();
        assert_eq!(boxes, [("source:s1".into(), true), ("source:s2".into(), false), ("always_torbox".into(), false)]);
        let before = o.calls.len();
        o.click("sources-save", json!({"source:s1":false,"source:s2":true}));
        assert_eq!(o.calls[before], ("POST".into(), "/sources".into(), json!({"enabled":["s2"],"acknowledged":true,"noticeVersion":3})));
        assert!(o.calls[before..].iter().any(|c| c.1 == "/catalog"), "other sources: the catalogue is read again");
        o.click("account:debrid:preferences", json!({"always_torbox":true}));
        assert_eq!(o.last_post(), ("/debrid".to_owned(), json!({"action":"preferences","alwaysUseTorBox":true})));
        assert!(o.app.account("debrid")["alwaysUseTorBox"] == true);
        o.click("account:debrid:connect", json!({o.app.secret("api_key"): " key "}));
        assert_eq!(o.posts().last().unwrap().1, &json!({"action":"connect","apiKey":"key"}));
        o.click("account:archive-account:sign-in", json!({"email":" me@example.org ", o.app.secret("password"): "pw"}));
        assert_eq!(o.last_post(), ("/archive-account".to_owned(), json!({"action":"sign-in","email":"me@example.org","password":"pw"})));
        o.click("account:viking-pass:save", json!({o.app.secret("viking_pass"): "pass"}));
        assert_eq!(o.last_post(), ("/viking-pass".to_owned(), json!({"action":"save","pass":"pass"})));
        o.click("account:browser:viking-check", json!({}));
        assert_eq!(o.last_post(), ("/browser".to_owned(), json!({"action":"viking-check","returnTarget":"browser"})));
        o.click("account:debrid:exec", json!({}));
        assert_eq!(o.app.error, "Unknown account action");

        let config = o.click("tab:Config", json!({}));
        for id in ["map", "unmap", "map_storage", "map_root"] { assert!(has(&config, id), "{id}"); }
        assert!(says(&config, "Drive → /games") && !has(&config, "pair"));
        let devices = o.click("tab:Devices", json!({}));
        for id in ["zero-connect", "zero_port", "console-connect", "ps5_address", "ps5_port", "pair"] { assert!(has(&devices, id), "{id}"); }
        assert!(says(&devices, "A pairing token is saved.") && says(&devices, "Connected.") && says(&devices, "Not in use: NitroLeaps talks to your PS5 directly."));
        let address = widgets(&devices).into_iter().find(|w| text(w, "id") == "ps5_address").unwrap();
        assert_eq!(text(&address, "value"), "orbit.test");
        o.click("unmap", json!({}));
        assert!(o.app.locations().is_empty() && o.saved.as_deref().unwrap().contains("\"mounts\":{}"));
        o.click("map", json!({"map_storage":"d1","map_root":"/elsewhere"}));
        assert!(o.app.error.contains("Choose a server drive"));
        o.click("map", json!({"map_storage":"d1","map_root":"/games"}));
        assert_eq!(o.app.locations().len(), 1);
    }

    #[test]
    fn timers_refresh_and_failures_are_reported() {
        let mut o = Orbit::connected();
        assert_eq!((o.timers.len(), o.timers[0]["ms"].as_u64()), (1, Some(10000)));
        let before = o.calls.len();
        assert!(o.send(json!({"type":"timer","task":"stale"})).is_none());
        o.send(json!({"type":"timer","task":o.timers[0]["task"]}));
        let read: Vec<&str> = o.calls[before..].iter().map(|c| c.1.as_str()).collect();
        assert_eq!(read, ["/system", "/sources", "/downloads", "/browser"], "the catalogue is not read again while nothing changed");
        assert_eq!(o.timers.len(), 2);
        o.state["system"]["catalogueRevision"] = json!(8);
        let before = o.calls.len();
        o.send(json!({"type":"timer","task":o.timers[1]["task"]}));
        assert!(o.calls[before..].iter().any(|c| c.1 == "/catalog"));

        // Answers for another server are dropped; a failure is shown.
        let request = o.app.handle(&json!({"type":"event","id":"refresh","fields":{}})).unwrap()["requests"][0].clone();
        assert!(o.app.handle(&json!({"type":"http","task":"9|r.system","ok":true,"status":200,"body":"{}"})).is_none());
        let reply = o.app.handle(&json!({"type":"http","task":request["task"],"ok":true,"status":401,"body":"{\"error\":\"Pair with Orbit Zero on your computer.\"}"})).unwrap();
        assert!(says(&reply, "Orbit: Pair with Orbit Zero on your computer."));
        assert!(o.app.timer_armed, "the plugin looks again later");
        let request = o.app.handle(&json!({"type":"event","id":"refresh","fields":{}})).unwrap()["requests"][0].clone();
        o.app.handle(&json!({"type":"http","task":request["task"],"ok":true,"status":302,"body":""}));
        assert!(o.app.offline.contains("redirected"));
        let request = o.app.handle(&json!({"type":"event","id":"refresh","fields":{}})).unwrap()["requests"][0].clone();
        o.app.handle(&json!({"type":"http","task":request["task"],"ok":false,"error":"connection refused"}));
        assert_eq!(o.app.offline, "Orbit request failed: connection refused");
        assert!(o.send(json!({"type":"event","id":"refresh","fields":{}})).is_some());
        assert_eq!(o.app.offline, "");
    }

    /// A stand-in for Orbit Zero's interface for other apps.
    struct Zero {
        app: App,
        allowed: bool,
        approved: bool,
        ps5: bool,
        jobs: Value,
        /// (method, path, body, idempotency key) of every request.
        calls: Vec<(String, String, Value, String)>,
        saved: Option<String>,
        other: Vec<Value>,
        timers: Vec<Value>,
    }

    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    impl Zero {
        fn new() -> Self {
            let jobs = json!([
                {"id":"computer:aaaaaaaaaaaaaaaa","route":"computer","releaseId":"r1","gameId":"g1","title":"Game One","delivery":"direct","destination":{"type":"computer","id":"computer"},
                 "state":"downloading","downloadedBytes":5.8e9,"totalBytes":11.6e9,"downloadBytesPerSecond":2e7,"error":null},
                {"id":"computer:bbbbbbbbbbbbbbbb","route":"computer","gameId":"g2","title":"Second Game","delivery":"direct","destination":{"type":"computer","id":"computer"},
                 "state":"complete","downloadedBytes":24.3e9,"totalBytes":24.3e9,"error":null},
                {"id":"computer:cccccccccccccccc","route":"computer","title":"Broken","destination":{"type":"ps5","id":"internal"},"state":"error","downloadedBytes":1e9,"totalBytes":2e9,
                 "error":{"code":"DOWNLOAD_FAILED","message":"The link expired."}},
            ]);
            let saved = Some(json!({"mode":"zero"}).to_string());
            Self { app: App::new(), allowed: true, approved: false, ps5: true, jobs, calls: vec![], saved, other: vec![], timers: vec![] }
        }

        fn answer(&mut self, method: &str, path: &str, body: &Value, authorised: bool) -> (u64, Value) {
            let fail = |status: u64, code: &str, message: &str| (status, json!({"error":{"code":code,"message":message}}));
            if !self.allowed { return fail(403, "API_DISABLED", "Allow other apps in Orbit Zero Settings → Devices first."); }
            let (route, query) = path.split_once('?').unwrap_or((path, ""));
            match (method, route) {
                ("POST", "/connect") => (202, json!({"requestId":"req1","requestSecret":"s3cret","expiresAt":1,"pollAfterSeconds":2})),
                ("POST", "/connect/status") => {
                    if body["requestId"] != "req1" || body["requestSecret"] != "s3cret" { return fail(404, "REQUEST_EXPIRED", "This connection request is no longer available."); }
                    (200, if self.approved { json!({"state":"approved","token":TOKEN,"appId":"app1"}) } else { json!({"state":"pending"}) })
                }
                _ if !authorised => fail(401, "APP_AUTH_REQUIRED", "This app is no longer connected to Orbit Zero."),
                ("GET", "/status") => (200, json!({"apiVersion":1,"app":{"id":"app1","name":"NitroLeaps"},"ps5Connected":self.ps5,"capabilities":["catalogue"]})),
                ("GET", "/catalogue") => {
                    let all = [
                        json!({"id":"g1","title":"Game One","platform":"ps5","releaseDate":"2025-01-01","cover":"https://img.example/g1.jpg","options":[
                            {"id":"r1","gameId":"g1","title":"Game One","titleId":"PPSA00001","platform":"ps5","contentFormat":"PKG","sourceId":"s1","sizeBytes":11.6e9},
                            {"id":"r2","gameId":"g1","title":"Game One","titleId":"PPSA00001","platform":"ps5","contentFormat":"FPKG","sourceId":"s2","sizeBytes":12e9}]}),
                        json!({"id":"g2","title":"Second Game","platform":"ps4","releaseDate":"2024-01-01","cover":"","options":[
                            {"id":"r3","gameId":"g2","title":"Second Game","titleId":"CUSA00002","platform":"ps4","contentFormat":"PKG","sourceId":"s2","sizeBytes":24.3e9}]}),
                    ];
                    let games: Vec<&Value> = all.iter().filter(|g| (!query.contains("q=Second") || text(g, "id") == "g2") && (!query.contains("platform=ps5") || text(g, "platform") == "ps5")).collect();
                    (200, json!({"revision":"v8","kind":"games","total":games.len(),"offset":0,"limit":40,"games":games}))
                }
                ("GET", "/games/g1") => (200, json!({"id":"g1","title":"Game One","platform":"ps5","description":"All about game one.","cover":"https://img.example/g1.jpg","releaseDate":"2025-01-01","options":[
                    {"id":"r1","gameId":"g1","title":"Game One","contentFormat":"PKG","sourceId":"s1","sizeBytes":11.6e9,"region":"EU","version":"01.07"},
                    {"id":"r2","gameId":"g1","title":"Game One","contentFormat":"FPKG","sourceId":"s2","sizeBytes":12e9}]})),
                ("GET", "/destinations") => (200, json!({"destinations":[
                    {"id":"computer","type":"computer","label":"This computer","freeBytes":4e11,"available":true},
                    {"id":"internal","type":"ps5","label":"PS5 internal storage","freeBytes":2e11,"pendingBytes":0,"available":self.ps5}]})),
                ("GET", "/jobs") => (200, json!({"jobs":self.jobs,"ps5Available":true})),
                ("GET", "/cache") => (200, json!({"downloads":[
                    {"jobId":"computer:aaaaaaaaaaaaaaaa","state":"downloading","available":true,"path":"/Users/me/PS5/one.pkg.part","complete":false},
                    {"jobId":"computer:bbbbbbbbbbbbbbbb","state":"complete","available":true,"path":"/Users/me/PS5/two.pkg","complete":true}]})),
                ("GET", "/requests/op-bad") => (200, json!({"requestId":"op-bad","state":"failed","error":{"code":"ALREADY_QUEUED","message":"This download is already in the queue."}})),
                ("GET", r) if r.starts_with("/requests/") => (200, json!({"requestId":&r[10..],"state":"complete","result":{"jobId":"computer:dddddddddddddddd","route":"computer"}})),
                ("POST", "/jobs") => (202, json!({"requestId":if body["releaseId"] == "r2" { "op-bad" } else { "op1" },"state":"preparing","createdAt":1})),
                ("POST", r) if r.starts_with("/jobs/") && r.ends_with("/actions") => (202, json!({"requestId":"op2","state":"preparing","createdAt":1})),
                _ => fail(404, "ENDPOINT_NOT_FOUND", "This endpoint is not available."),
            }
        }

        fn send(&mut self, message: Value) -> Option<Value> {
            let mut last = None;
            let mut queue = vec![message];
            while !queue.is_empty() {
                let Some(reply) = self.app.handle(&queue.remove(0)) else { continue };
                list(&reply["view"]["widgets"], &[]).iter().for_each(check);
                for request in list(&reply["requests"], &[]) {
                    match text(request, "type") {
                        "http" => {
                            let path = text(request, "url").strip_prefix("http://127.0.0.1:34179/api/integrations/v1").expect("Orbit Zero's address for other apps").to_owned();
                            let body: Value = serde_json::from_str(text(request, "body")).unwrap_or(Value::Null);
                            let authorised = request["headers"]["Authorization"] == format!("Bearer {TOKEN}");
                            let (status, answer) = self.answer(text(request, "method"), &path, &body, authorised);
                            self.calls.push((text(request, "method").to_owned(), path, body, text(&request["headers"], "Idempotency-Key").to_owned()));
                            queue.push(json!({"type":"http","task":request["task"],"ok":true,"status":status,"headers":{},"body":answer.to_string()}));
                        }
                        "read_state" => queue.push(json!({"type":"state","name":request["name"],"text":self.saved})),
                        "write_state" => self.saved = Some(text(request, "text").to_owned()),
                        "timer" => self.timers.push(request.clone()),
                        _ => self.other.push(request.clone()),
                    }
                }
                last = Some(reply);
            }
            last
        }

        fn click(&mut self, id: &str, fields: Value) -> Value {
            self.send(json!({"type":"event","id":id,"fields":fields})).unwrap_or_else(|| panic!("{id} changed nothing"))
        }

        fn tick(&mut self) -> Option<Value> {
            let task = self.timers.last().expect("a timer")["task"].clone();
            self.send(json!({"type":"timer","task":task}))
        }

        fn connected() -> Self {
            let mut z = Self::new();
            z.saved = Some(json!({"mode":"zero","zeroToken":TOKEN,"zeroActions":7}).to_string());
            z.send(json!({"type":"context","library_roots":["/Users/me/PS5"],"games_dir":"/games"}));
            assert_eq!((z.app.mode, z.app.groups.len(), z.app.zero_total, z.app.error.as_str(), z.app.offline.as_str()), (Mode::Zero, 2, 2, "", ""));
            z
        }
    }

    #[test]
    fn orbit_zero_connects_after_approval() {
        let mut z = Zero::new();
        z.allowed = false;
        // Nothing to press: the plugin asks Orbit Zero by itself, and again while it refuses.
        let first = z.send(json!({"type":"context","library_roots":[],"games_dir":"/games"})).unwrap();
        assert_eq!(z.calls.iter().map(|c| (c.1.as_str(), &c.2)).collect::<Vec<_>>(), [("/connect", &json!({"name":"NitroLeaps"}))]);
        assert!(says(&first, "Orbit: Allow other apps in Orbit Zero Settings → Devices first.") && says(&first, "keeps asking Orbit Zero by itself") && has(&first, "zero-connect"));
        z.tick();
        assert_eq!(z.calls.len(), 2, "asked again");
        z.click("zero-connect", json!({"zero_port":"nope"}));
        assert!(z.app.error.contains("port"));

        z.allowed = true;
        let asked = z.tick().unwrap();
        assert!(says(&asked, "Approve NitroLeaps in Orbit Zero") && z.app.zero_request.is_some() && z.app.offline.is_empty());
        assert_eq!(z.timers.last().unwrap()["ms"], 3000);
        let waiting = z.tick().unwrap();
        assert_eq!(z.calls.last().unwrap().1, "/connect/status");
        assert!(says(&waiting, "Waiting for you to approve NitroLeaps") && says(&waiting, "Waiting for your approval in Orbit Zero"));
        assert!(z.app.zero_token.is_empty());
        z.approved = true;
        let browse = z.tick().unwrap();
        assert_eq!((z.app.zero_token.as_str(), z.app.page.as_str(), z.app.groups.len()), (TOKEN, BROWSE, 2));
        assert!(z.saved.as_deref().unwrap().contains(TOKEN) && has(&browse, "details:g1"));
        // The user disconnects the app in Orbit Zero: the token is dropped.
        z.app.zero_token = "f".repeat(64);
        let gone = z.click("refresh", json!({}));
        assert!(z.app.zero_token.is_empty() && says(&gone, "no longer connected"));
        let disconnected = z.click("zero-disconnect", json!({}));
        assert!(says(&disconnected, "Not connected.") && !z.saved.as_deref().unwrap().contains(TOKEN));
        let before = z.calls.len();
        z.click("refresh", json!({}));
        assert_eq!(z.calls.len(), before, "disconnected by the user: it does not ask again by itself");
        z.click("zero-connect", json!({}));
        z.tick();
        assert_eq!(z.app.zero_token, TOKEN, "asked again, approved, connected");
    }

    #[test]
    fn orbit_zero_pages_the_catalogue_and_starts_downloads() {
        let mut z = Zero::connected();
        let page = z.click("tab:Browse", json!({}));
        assert!(says(&page, "2 games by title · 2 shown") && says(&page, "2 options") && has(&page, "filter:platform") && !has(&page, "favorite:g1") && !has(&page, "save-filter"));
        assert_eq!(widgets(&page).iter().filter(|w| w["type"] == "image" && !text(w, "src").is_empty()).count(), 1);
        let games = widgets(&page).into_iter().find(|w| w["type"] == "list").unwrap();
        assert!(games["more"] == false && list(&games["rows"], &[]).len() == 1);
        // More games than loaded: the end of the list asks Orbit Zero for the next ones, once.
        z.app.zero_total = 3;
        let before = z.calls.len();
        let asked: Vec<Value> = (0..2).flat_map(|_| list(&z.app.handle(&json!({"type":"event","id":text(&games, "id"),"value":"end","fields":{}})).unwrap()["requests"], &[]).to_vec()).collect();
        assert_eq!(asked.iter().filter(|r| text(r, "url").ends_with("/catalogue?kind=games&limit=36&offset=2")).count(), 1, "asked once");
        assert!(z.app.zero_more && z.app.acting == 0);
        z.app.zero_read_answer("catalogue", Ok(json!({"total":3,"offset":2,"games":[{"id":"g3","title":"Third","platform":"ps5","cover":"","options":[{"id":"r9","gameId":"g3","title":"Third","sizeBytes":1e9}]}]})), 200);
        assert_eq!((z.app.groups.len(), z.app.matches.len(), z.app.zero_seen, z.app.zero_more, z.app.list_id().as_str()), (3, 3, 3, false, text(&games, "id")), "added to the same list");
        let _ = before;
        z.app.requests.clear();
        z.app.refreshing = 0;
        z.app.zero_total = 2;
        z.app.groups.truncate(2);
        z.app.matches.truncate(2);
        z.app.zero_seen = 2;
        let before = z.calls.len();
        let found = z.send(json!({"type":"event","id":"query","submit":true,"value":"Second","fields":{"query":"Second"}})).unwrap();
        assert!(z.calls[before..].iter().any(|c| c.1 == "/catalogue?kind=games&limit=36&offset=0&q=Second"));
        assert!(says(&found, "1 games") && has(&found, "details:g2") && !has(&found, "details:g1"));
        z.click("reset", json!({}));
        let ps5 = z.click("filter:platform", json!({"query":"","filter:platform":"ps5"}));
        assert!(has(&ps5, "details:g1") && !has(&ps5, "details:g2"));
        let sources = widgets(&ps5).into_iter().find(|w| text(w, "id") == "filter:source").unwrap();
        assert_eq!(list(&sources["options"], &[]).iter().map(|o| text(o, "value")).collect::<Vec<_>>(), ["", "s1", "s2"], "the sources seen so far");

        let game = z.click("details:g1", json!({}));
        assert!(says(&game, "All about game one.") && has(&game, "download") && !has(&game, "provider") && !has(&game, "favorite:g1"));
        let storage = widgets(&game).into_iter().find(|w| text(w, "id") == "storage").unwrap();
        assert_eq!(list(&storage["options"], &[]).iter().map(|o| text(o, "label")).collect::<Vec<_>>(), ["This computer (400.00 GB free)", "PS5 internal storage (200.00 GB free)"]);
        z.click("download", json!({"release":"r1","storage":"computer","delivery":"direct"}));
        let start = z.calls.iter().rev().find(|c| c.0 == "POST").unwrap();
        assert_eq!((start.1.as_str(), &start.2, start.3.as_str()), ("/jobs", &json!({"releaseId":"r1","destination":{"type":"computer"},"delivery":"direct"}), "nitroleaps-8"));
        assert_eq!((z.app.page.as_str(), z.app.error.as_str(), z.app.zero_ops.len()), (DOWNLOADS, "", 0), "accepted, then finished");
        assert!(z.saved.as_deref().unwrap().contains("\"zeroActions\":8"), "the next action gets another key after a restart");
        z.click("tab:Browse", json!({}));
        z.click("details:g1", json!({}));
        z.click("download", json!({"release":"r2","storage":"internal"}));
        assert_eq!(z.calls.iter().rev().find(|c| c.0 == "POST").unwrap().2, json!({"releaseId":"r2","destination":{"type":"ps5","id":"internal"}}));
        assert_eq!(z.app.error, "This download is already in the queue.");
        z.click("favorite:g1", json!({}));
        assert!(z.app.error.contains("does not offer"));
    }

    #[test]
    fn orbit_zero_downloads_are_shown_and_controlled() {
        let mut z = Zero::connected();
        assert_eq!(z.other, [json!({"type":"rescan"})]);
        let active = z.click("tab:Downloads", json!({}));
        assert!(has(&active, "job:pause:computer:aaaaaaaaaaaaaaaa") && says(&active, "Download to computer · downloading") && says(&active, "5.80 GB / 11.60 GB · 50%"));
        assert!(!has(&active, "add-link") && !has(&active, "job:cancel:computer:aaaaaaaaaaaaaaaa") && says(&active, "use Orbit Zero"));
        z.click("job:pause:computer:aaaaaaaaaaaaaaaa", json!({}));
        let pause = z.calls.iter().rev().find(|c| c.0 == "POST").unwrap();
        assert_eq!((pause.1.as_str(), &pause.2, pause.3.as_str()), ("/jobs/computer:aaaaaaaaaaaaaaaa/actions", &json!({"action":"pause"}), "nitroleaps-8"));
        let finished = z.send(json!({"type":"event","id":"download_group","value":"Finished","fields":{}})).unwrap();
        assert!(says(&finished, "Kept on this computer: /Users/me/PS5/two.pkg") && !has(&finished, "job:install-local:computer:bbbbbbbbbbbbbbbb") && has(&finished, "job:send:computer:bbbbbbbbbbbbbbbb"));
        z.click("job:install-local:computer:bbbbbbbbbbbbbbbb", json!({}));
        assert_eq!(z.other.last().unwrap(), &json!({"type":"install_package","path":"/Users/me/PS5/two.pkg","title":"Second Game"}));
        z.click("job:send:computer:bbbbbbbbbbbbbbbb", json!({"send_drive":"computer"}));
        assert_eq!(z.app.error, "Choose a PS5 drive to send to");
        z.click("job:send:computer:bbbbbbbbbbbbbbbb", json!({"send_drive":"internal"}));
        assert_eq!(z.calls.iter().rev().find(|c| c.0 == "POST").unwrap().2, json!({"action":"send","destination":{"type":"ps5","id":"internal"}}));
        let failed = z.send(json!({"type":"event","id":"download_group","value":"Failed","fields":{}})).unwrap();
        assert!(says(&failed, "The link expired.") && says(&failed, "then to the PS5") && has(&failed, "job:retry:computer:cccccccccccccccc"));
        z.click("job:pause:computer:../x", json!({}));
        assert_eq!(z.app.error, "This download is gone");
        z.click("job:cancel:computer:aaaaaaaaaaaaaaaa", json!({}));
        assert!(z.app.error.contains("does not offer"));
        let accounts = z.click("tab:Sources & accounts", json!({}));
        assert!(says(&accounts, "set in Orbit Zero itself") && !has(&accounts, "sources-save"));
        let config = z.click("tab:Config", json!({}));
        assert!(says(&config, "Connected.") && says(&config, "Your PS5: connected") && has(&config, "zero-disconnect") && !has(&config, "map"));
        assert!(says(&config, "Orbit Zero downloads to /Users/me/PS5") && says(&config, "This folder is in your NitroLeaps library") && !has(&config, "add-folder"));
        z.app.context = json!({"library_roots":["/elsewhere"],"games_dir":"/games"});
        assert!(has(&z.click("tab:Config", json!({})), "add-folder"));
        z.click("add-folder", json!({}));
        assert_eq!(z.other.last().unwrap(), &json!({"type":"add_library_folder","path":"/Users/me/PS5"}), "the launcher asks the user before adding it");
        // Going to a PS5 directly leaves Orbit Zero's token saved for later.
        z.app.handle(&json!({"type":"event","id":"console-connect","fields":{"ps5_address":"192.168.1.8","ps5_port":"34177"}}));
        assert_eq!((z.app.mode, z.app.server.as_str(), z.app.zero_token.as_str(), z.app.jobs.len()), (Mode::Console, "http://192.168.1.8:34177", TOKEN, 0));
    }

    /// The launcher's side of standalone mode: a web server for catalogues,
    /// a TorBox account, and downloads and extractions the test ends by hand.
    struct Launcher {
        app: App,
        torbox: bool,
        /// The launcher has the download page window.
        window: bool,
        /// Whether the launcher has the `delete` request.
        delete: bool,
        catalogue: Value,
        /// TorBox's download 7 as `mylist` shows it.
        item: Value,
        /// (method, path, query, form, file) of every TorBox call.
        calls: Vec<(String, String, Value, Value, Value)>,
        /// State files by name.
        files: std::collections::BTreeMap<String, String>,
        downloads: Vec<Value>,
        extractions: Vec<Value>,
        cancelled: Vec<String>,
        other: Vec<Value>,
        timers: Vec<Value>,
    }

    const CATALOGUE: &str = "https://files.example/catalogue.json";
    const MAGNET: &str = "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=My+Homebrew";

    impl Launcher {
        fn new() -> Self {
            let catalogue = json!({"name":"Mine","releases":[
                {"id":"one","gameId":"g1","title":"Game One","titleId":"PPSA00001","url":"https://files.example/dl/Game%20One.pkg","sizeBytes":2e9,"cover":"https://img.example/g1.jpg",
                 "description":"All about it.","contentFormat":"PKG","genre":"Action"},
                {"id":"one","title":"Same id again","url":"https://files.example/x.pkg"},
                {"gameId":"g1","title":"Game One","magnet":MAGNET,"password":"pw"},
                {"title":"Packed","url":"https://files.example/packed.7z"},
                {"title":"No link"}, {"title":"Plain http","url":"http://files.example/a.pkg"}, {"url":"https://files.example/untitled.pkg"},
            ]});
            let item = json!({"id":7,"name":"My Homebrew","size":3e9,"progress":0.5,"download_speed":2e6,"download_state":"downloading","download_finished":false,"files":[]});
            Self { app: App::new(), torbox: true, window: false, delete: true, catalogue, item, calls: vec![], files: Default::default(), downloads: vec![], extractions: vec![], cancelled: vec![], other: vec![], timers: vec![] }
        }

        fn torbox_answer(&mut self, request: &Value) -> (u64, Value) {
            let (method, path) = (text(request, "method"), text(request, "path"));
            assert!(request["query"].get("token").is_none(), "the launcher adds the key");
            match (method, path) {
                ("GET", "user/me") => (200, json!({"success":true,"data":{"plan":2}})),
                ("POST", "torrents/createtorrent") => (200, json!({"success":true,"detail":"Added","data":{"torrent_id":7,"hash":"0123"}})),
                ("POST", "webdl/createwebdownload") => if text(&request["form"], "link").contains("refused") {
                    (400, json!({"success":false,"error":"DOWNLOAD_ERROR","detail":"This link cannot be fetched."}))
                } else {
                    (200, json!({"success":true,"data":{"webdownload_id":7}}))
                },
                ("GET", "torrents/mylist" | "webdl/mylist") => (200, json!({"success":true,"data":self.item})),
                ("GET", "torrents/requestdl" | "webdl/requestdl") => (200, json!({"success":true,"data":"https://store.torbox.example/file?sig=1"})),
                _ => (404, json!({"success":false,"detail":"No such endpoint"})),
            }
        }

        fn send(&mut self, message: Value) -> Option<Value> {
            let mut last = None;
            let mut queue = vec![message];
            while !queue.is_empty() {
                let Some(reply) = self.app.handle(&queue.remove(0)) else { continue };
                assert!(reply.as_object().unwrap().keys().all(|k| k == "view" || k == "requests"));
                list(&reply["view"]["widgets"], &[]).iter().for_each(check);
                for request in list(&reply["requests"], &[]) {
                    match text(request, "type") {
                        "http" => {
                            if text(request, "url") != CATALOGUE {
                                queue.push(json!({"type":"http","task":request["task"],"ok":false,"status":404,"error":"Not found"}));
                                continue;
                            }
                            assert_eq!((text(request, "url"), text(request, "method")), (CATALOGUE, "GET"), "the only address asked is the user's catalogue");
                            assert!(request["headers"].get("Authorization").is_none());
                            assert!(request["limit"].as_u64().unwrap_or(0) <= HTTP_LIMIT, "small enough to come back in one message");
                            queue.push(json!({"type":"http","task":request["task"],"ok":true,"status":200,"headers":{},"body":self.catalogue.to_string()}));
                        }
                        "torbox" => {
                            assert!(self.torbox, "TorBox is not called without a key");
                            let (status, answer) = self.torbox_answer(request);
                            self.calls.push((text(request, "method").to_owned(), text(request, "path").to_owned(), request["query"].clone(), request["form"].clone(), request["file"].clone()));
                            queue.push(json!({"type":"torbox","task":request["task"],"ok":true,"status":status,"body":answer.to_string()}));
                        }
                        "download" => {
                            let file = text(request, "file");
                            assert!(!file.is_empty() && file.len() <= 200 && !file.starts_with('.') && !file.contains(['/', '\\', ':']), "a plain file name: {file:?}");
                            assert!(text(request, "url").starts_with("https://"));
                            assert!(!self.downloads.iter().any(|d| d["task"] == request["task"]), "a task name is used once");
                            self.downloads.push(request.clone());
                        }
                        "extract" => {
                            let folder = text(request, "folder");
                            assert!(!folder.is_empty() && folder.len() <= 200 && !folder.starts_with('.') && !folder.contains(['/', '\\', ':']), "a plain folder name: {folder:?}");
                            assert!(request.get("password").is_none_or(|p| !text(request, "password").is_empty() && p.is_string()));
                            self.extractions.push(request.clone());
                        }
                        "cancel" => self.cancelled.push(text(request, "task").to_owned()),
                        "read_state" => queue.push(json!({"type":"state","name":request["name"],"text":self.files.get(text(request, "name"))})),
                        "write_state" => { self.files.insert(text(request, "name").to_owned(), text(request, "text").to_owned()); }
                        "timer" => self.timers.push(request.clone()),
                        _ => self.other.push(request.clone()),
                    }
                }
                last = Some(reply);
            }
            last
        }

        fn start(&mut self) -> Value {
            let torbox = self.torbox;
            self.send(json!({"type":"context","api":1,"games":[],"library_roots":["/games"],"games_dir":"/games","download_dir":"/games","scanning":false,"torbox":torbox,"download_page":self.window,"delete":self.delete})).unwrap()
        }

        /// A plugin with the test catalogue added.
        fn with_catalogue() -> Self {
            let mut l = Self::new();
            l.files.insert(SETTINGS.into(), json!({"mode":"local","catalogues":[CATALOGUE]}).to_string());
            l.start();
            assert_eq!((l.app.groups.len(), l.app.error.as_str(), l.app.offline.as_str(), l.app.busy()), (2, "", "", false));
            l
        }

        fn click(&mut self, id: &str, fields: Value) -> Value {
            self.send(json!({"type":"event","id":id,"fields":fields})).unwrap_or_else(|| panic!("{id} changed nothing"))
        }

        fn tick(&mut self) -> Option<Value> {
            let task = self.timers.last().expect("a timer")["task"].clone();
            self.send(json!({"type":"timer","task":task}))
        }

        /// The last download or extraction the plugin asked for says `rest`.
        fn tell(&mut self, kind: &str, rest: Value) -> Option<Value> {
            let mut message = rest;
            message["type"] = json!(kind);
            message["task"] = if kind == "extract" { &self.extractions } else { &self.downloads }.last().expect("a task")["task"].clone();
            self.send(message)
        }

        fn job(&self, n: usize) -> &Value { &self.app.jobs[n] }
        fn saved_jobs(&self) -> Value { serde_json::from_str(&self.files[crate::local::JOBS]).unwrap() }
    }

    #[test]
    fn rar_passwords_are_editable_persisted_and_tried_in_order() {
        let mut l = Launcher::new();
        l.start();
        let page = l.click("tab:RAR passwords", json!({}));
        for password in DEFAULT_RAR_PASSWORDS { assert!(says(&page, password)); }
        l.click("add-link", json!({l.app.used("download_link"): "https://files.example/game.RAR", "delivery":"direct"}));
        l.tell("download", json!({"state":"done","received":100,"path":"/games/game.RAR"}));
        assert!(l.extractions[0].get("password").is_none());
        for (index, password) in DEFAULT_RAR_PASSWORDS.iter().enumerate() {
            let stale_task = l.extractions.last().unwrap()["task"].clone();
            l.tell("extract", json!({"state":"failed","error":"Incorrect passphrase"}));
            assert_eq!(l.extractions.len(), index + 2);
            assert_eq!(text(l.extractions.last().unwrap(), "password"), *password);
            assert_eq!(text(l.job(0), "status"), "extracting");
            l.send(json!({"type":"extract","task":stale_task,"state":"failed","error":"Incorrect passphrase"}));
            assert_eq!(l.extractions.len(), index + 2, "stale failures cannot skip passwords");
        }
        l.tell("extract", json!({"state":"failed","error":"Incorrect password"}));
        let failed = l.click("tab:Downloads", json!({}));
        assert_eq!(text(l.job(0), "status"), "error");
        let id = text(l.job(0), "id").to_owned();
        assert!(has(&failed, &format!("job:archive-password:{id}")));
        // Every explicit retry starts a fresh pass, including the first password.
        for _ in 0..2 {
            l.click(&format!("job:retry:{id}"), json!({}));
            for password in DEFAULT_RAR_PASSWORDS {
                assert_eq!(text(l.extractions.last().unwrap(), "password"), password);
                assert_eq!(text(l.job(0), "status"), "extracting");
                l.tell("extract", json!({"state":"failed","error":"Incorrect password"}));
            }
            assert_eq!(text(l.job(0), "status"), "error");
            assert_eq!(l.job(0)["askPassword"], true);
        }
        l.click(&format!("job:archive-password:{id}"), json!({l.app.secret("archive_password"): "custom"}));
        assert_eq!(text(l.extractions.last().unwrap(), "password"), "custom");
        l.tell("extract", json!({"state":"done","path":"/games/game","written":200,"files":1}));
        assert_eq!(text(l.job(0), "status"), "complete");

        for _ in 0..DEFAULT_RAR_PASSWORDS.len() { l.click("rar-password-remove:0", json!({})); }
        let saved: Value = serde_json::from_str(&l.files[SETTINGS]).unwrap();
        assert_eq!(saved["rarPasswords"], json!([]));
        let mut app = App::new();
        app.handle(&json!({"type":"state","name":SETTINGS,"text":saved.to_string()}));
        assert!(app.rar_passwords.is_empty(), "removing all defaults survives restart");
        l.click("rar-password-add", json!({l.app.used("rar_password"): "my password"}));
        let saved: Value = serde_json::from_str(&l.files[SETTINGS]).unwrap();
        app.handle(&json!({"type":"state","name":SETTINGS,"text":saved.to_string()}));
        assert_eq!(app.rar_passwords, ["my password"]);
        app.reset(Mode::Zero);
        assert_eq!(app.rar_passwords, ["my password"]);
    }

    #[test]
    fn unsupported_rar_is_not_treated_as_a_password_failure() {
        let mut l = Launcher::new();
        l.start();
        l.click("add-link", json!({l.app.used("download_link"): "https://files.example/game.rar", "delivery":"direct"}));
        l.tell("download", json!({"state":"done","received":100,"path":"/games/game.rar"}));
        l.tell("extract", json!({"state":"failed","error":"tar: Declared dictionary size is not supported.\ntar: Error exit delayed from previous errors."}));
        let id = text(l.job(0), "id").to_owned();
        let failed = l.click("tab:Downloads", json!({}));
        assert!(!has(&failed, &format!("job:archive-password:{id}")));
        assert_eq!(l.extractions.len(), 1);
        l.app.jobs[0]["password"] = json!("previous-attempt");
        l.click(&format!("job:retry:{id}"), json!({}));
        assert!(l.extractions.last().unwrap().get("password").is_none());
    }

    #[test]
    fn standalone_is_the_default_and_asks_nothing_of_orbit() {
        let mut l = Launcher::new();
        l.torbox = false;
        // The harness refuses any http request but the catalogue's: none is made.
        let first = l.start();
        assert_eq!((l.app.mode, l.app.page.as_str()), (Mode::Local, DOWNLOADS));
        assert!(has(&first, "add-link") && says(&first, "Saved to /games") && says(&first, "need your TorBox API key") && says(&first, "TorBox key not set"));
        assert!(l.timers.is_empty() && l.calls.is_empty(), "nothing to watch: no timer, no call");
        let config = l.click("tab:Config", json!({}));
        assert!(has(&config, "download_folder") && has(&config, "folder-use") && !says(&config, "no Orbit app is needed") && has(&config, "zero-connect"));
        let browse = l.click("tab:Browse", json!({}));
        assert!(says(&browse, "No catalogue yet."));
        for id in ["pair", "sources-save", "account:debrid:connect", "provider"] {
            l.click(id, json!({}));
            assert!(l.app.error.contains("Orbit connection"), "{id}");
        }
        // Settings of a plugin that was connected to Orbit Zero before keep that connection.
        let mut old = App::new();
        old.handle(&json!({"type":"context","library_roots":[],"games_dir":"/games"}));
        old.handle(&json!({"type":"state","name":SETTINGS,"text":json!({"zeroToken":"t"}).to_string()}));
        assert_eq!(old.mode, Mode::Zero);
    }

    #[test]
    fn a_catalogue_of_the_user_fills_browse() {
        let mut l = Launcher::new();
        l.start();
        let page = l.click("tab:Sources & accounts", json!({}));
        assert!(has(&page, "catalogue-add") && says(&page, "No catalogue yet.") && says(&page, "Your TorBox key is set"));
        for bad in ["http://files.example/c.json", "files.example", "magnet:?xt=urn:btih:00", "https://a b"] {
            l.click("catalogue-add", json!({l.app.used("catalogue_url"): bad}));
            assert!(l.app.error.contains("https://"), "{bad}");
        }
        let field = l.app.used("catalogue_url");
        let added = l.click("catalogue-add", json!({field.clone(): format!(" {CATALOGUE} ")}));
        assert!(says(&added, "Mine: 3 downloads") && says(&added, "2 games from 1 catalogue") && l.files[SETTINGS].contains(CATALOGUE));
        assert_ne!(l.app.used("catalogue_url"), field, "the address field empties");
        l.click("catalogue-add", json!({l.app.used("catalogue_url"): CATALOGUE}));
        assert!(l.app.error.contains("already"));

        // Rows without a title or a usable link are left out; the same id counts once.
        let key = l.app.catalogues[0].key;
        let ids: Vec<(&str, &str)> = l.app.groups.iter().flat_map(|(g, rows)| rows.iter().map(move |r| (g.as_str(), text(r, "id")))).collect();
        assert_eq!(ids.len(), 3);
        assert_eq!(ids[0], ("g1", format!("c{key}-one").as_str()));
        assert_eq!(l.app.groups[0].1.len(), 2, "two options of one game");
        assert!(l.app.groups.iter().flat_map(|(_, rows)| rows).all(|r| text(r, "sourceId") == "Mine"));
        let browse = l.click("tab:Browse", json!({}));
        assert!(has(&browse, "details:g1") && has(&browse, "favorite:g1") && has(&browse, "save-filter") && says(&browse, "2 games"));
        assert!(widgets(&browse).iter().any(|w| text(w, "src") == "https://img.example/g1.jpg"));
        // The cards are the list's items: the launcher puts as many on a line as the window takes.
        let games = widgets(&browse).into_iter().find(|w| w["type"] == "list").unwrap();
        assert!(games["item_width"].as_f64() == Some(180.0) && list(&games["rows"], &[]).iter().all(|c| c["type"] == "card") && list(&games["rows"], &[]).len() == 2);
        let found = l.send(json!({"type":"event","id":"query","submit":true,"value":"packed","fields":{"query":"packed"}})).unwrap();
        assert!(says(&found, "1 games") && !has(&found, "details:g1"));
        l.click("reset", json!({}));

        // Favourites and saved filters are kept by the plugin itself.
        l.click("favorite:g1", json!({}));
        assert_eq!(l.app.favorites, ["g1"]);
        let only = l.click("filter:collection", json!({"query":"","filter:collection":"favorites"}));
        assert!(says(&only, "1 games") && has(&only, "details:g1"));
        l.click("save-filter", json!({l.app.used("preset_name"): "Mine"}));
        let preset = text(&l.app.saved[0], "id").to_owned();
        l.click("reset", json!({}));
        l.click(&format!("preset:{preset}"), json!({}));
        assert_eq!(filter_text(&l.app.filters, "collection"), "favorites");
        let settings: Value = serde_json::from_str(&l.files[SETTINGS]).unwrap();
        assert_eq!((&settings["mode"], &settings["favorites"], text(&settings["presets"][0], "name")), (&json!("local"), &json!(["g1"]), "Mine"));

        // They come back after a restart, and survive a visit to Orbit Zero.
        let mut again = Launcher::new();
        again.files = l.files.clone();
        again.start();
        assert_eq!((again.app.page.as_str(), again.app.groups.len(), again.app.favorites.len(), again.app.saved.len()), (BROWSE, 2, 1, 1));
        again.app.handle(&json!({"type":"event","id":"zero-connect","fields":{}}));
        assert_eq!((again.app.mode, again.app.favorites.len(), again.app.groups.len()), (Mode::Zero, 0, 0));
        again.app.handle(&json!({"type":"event","id":"local-connect","fields":{}}));
        assert_eq!((again.app.mode, again.app.favorites.len(), again.app.saved.len(), again.app.catalogues.len()), (Mode::Local, 1, 1, 1));

        l.click("delete-preset:nope", json!({}));
        l.click(&format!("delete-preset:{preset}"), json!({}));
        assert!(l.app.saved.is_empty());
        let removed = l.click(&format!("catalogue-remove:{key}"), json!({}));
        assert!(l.app.groups.is_empty() && says(&removed, "no catalogue") && !l.files[SETTINGS].contains(CATALOGUE));
    }

    /// The test catalogue with its first download on a host that hands files out on its own page.
    fn on_a_host_page(l: &mut Launcher) -> usize {
        let key = l.app.catalogues[0].key;
        let (g, r) = (0..l.app.groups.len()).flat_map(|g| (0..l.app.groups[g].1.len()).map(move |r| (g, r))).find(|&(g, r)| text(&l.app.groups[g].1[r], "id") == format!("c{key}-one")).unwrap();
        l.app.groups[g].1[r]["provider"] = json!("AkiraBox");
        l.app.groups[g].1[r]["url"] = json!("https://akirabox.com/abc/file");
        r
    }

    #[test]
    fn a_host_page_opens_in_the_browser_instead_of_being_saved() {
        let mut l = Launcher::with_catalogue();
        let r = on_a_host_page(&mut l);
        let game = l.click("details:g1", json!({}));
        assert!(has(&game, "provider") && !has(&game, "download") && says(&game, "AkiraBox: start here") && says(&game, "in your browser"));
        l.click(&format!("release:{r}"), json!({}));
        l.click("provider", json!({"delivery":"direct"}));
        assert!(l.other.contains(&json!({"type":"open","target":"https://akirabox.com/abc/file"})) && l.downloads.is_empty() && l.app.jobs.is_empty() && l.app.error.is_empty());
        // The old button's event does the same: the page is never saved as the game.
        l.click("download", json!({"delivery":"direct"}));
        assert!(l.downloads.is_empty() && l.app.jobs.is_empty());
    }

    #[test]
    fn a_download_page_queues_only_the_file_it_starts() {
        let mut l = Launcher::new();
        l.window = true;
        l.files.insert(SETTINGS.into(), json!({"mode":"local","catalogues":[CATALOGUE]}).to_string());
        l.start();
        let r = on_a_host_page(&mut l);
        let game = l.click("details:g1", json!({}));
        assert!(has(&game, "provider") && says(&game, "opens in a window") && says(&game, "Nothing is queued if no download starts"));
        l.click(&format!("release:{r}"), json!({}));
        let waiting = l.click("provider", json!({"delivery":"direct"}));
        let asked = l.other.iter().rfind(|q| q["type"] == "download_page").expect("the page is asked for").clone();
        assert_eq!((text(&asked, "url"), text(&asked, "title")), ("https://akirabox.com/abc/file", "AkiraBox: Game One"));
        assert!(says(&waiting, "open in its own window") && l.app.jobs.is_empty() && l.downloads.is_empty(), "nothing is queued while the page is open");

        // The window closed by the user: nothing queued, the game page stays.
        l.send(json!({"type":"download_page","task":asked["task"],"ok":false,"error":"cancelled"})).unwrap();
        assert!(l.app.jobs.is_empty() && l.downloads.is_empty() && l.app.error.is_empty() && l.app.page == BROWSE && l.app.detail.is_some());
        assert!(l.send(json!({"type":"download_page","task":asked["task"],"ok":true,"url":"https://cdn.example/late.pkg"})).is_none(), "a closed page is not listened to");

        // A page that starts a file: that file is queued under the host's name for it.
        l.click("provider", json!({"delivery":"direct"}));
        let asked = l.other.iter().rfind(|q| q["type"] == "download_page").unwrap().clone();
        assert!(l.send(json!({"type":"download_page","task":asked["task"],"ok":true,"url":"http://cdn.example/plain.pkg"})).is_some() && l.app.jobs.is_empty(), "not an https file: nothing queued");
        l.click("provider", json!({"delivery":"direct"}));
        let asked = l.other.iter().rfind(|q| q["type"] == "download_page").unwrap().clone();
        let page = l.send(json!({"type":"download_page","task":asked["task"],"ok":true,"url":"https://cdn.example/d/9f3a?token=t","file":"Game One.pkg"})).unwrap();
        assert_eq!((l.app.page.as_str(), l.app.error.as_str(), l.downloads.len(), l.app.jobs.len()), (DOWNLOADS, "", 1, 1));
        assert_eq!((text(&l.downloads[0], "url"), text(&l.downloads[0], "file")), ("https://cdn.example/d/9f3a?token=t", "Game One.pkg"));
        assert!(says(&page, "Downloading · Direct · Game One.pkg") && text(l.job(0), "gameId") == "g1");
        let half = l.tell("download", json!({"state":"progress","received":1e9,"total":2e9})).unwrap();
        assert!(says(&half, "50%") && !has(&half, &format!("job:refresh-link:{}", text(l.job(0), "id"))));

        // The link expired: the page opens again and its new link continues the same file.
        let id = text(l.job(0), "id").to_owned();
        l.app.download_group = "All".into();
        let failed = l.tell("download", json!({"state":"failed","error":"curl: (56) The requested URL returned error: 403"})).unwrap();
        assert!(has(&failed, &format!("job:refresh-link:{id}")) && has(&failed, &format!("job:retry:{id}")));
        l.click(&format!("job:refresh-link:{id}"), json!({}));
        let asked = l.other.iter().rfind(|q| q["type"] == "download_page").unwrap().clone();
        assert_eq!((text(&asked, "url"), text(&asked, "title")), ("https://akirabox.com/abc/file", "AkiraBox: Game One — Game One.pkg"));
        // Closed without a download: the download stays as it was.
        l.send(json!({"type":"download_page","task":asked["task"],"ok":false,"error":"cancelled"})).unwrap();
        assert_eq!((text(l.job(0), "status"), text(l.job(0), "source"), l.downloads.len()), ("error", "https://cdn.example/d/9f3a?token=t", 1));
        l.click(&format!("job:refresh-link:{id}"), json!({}));
        let asked = l.other.iter().rfind(|q| q["type"] == "download_page").unwrap().clone();
        let again = l.send(json!({"type":"download_page","task":asked["task"],"ok":true,"url":"https://cdn.example/d/9f3a?token=new","file":"Other name.pkg"})).unwrap();
        assert_eq!((l.app.jobs.len(), l.downloads.len(), text(l.job(0), "status"), text(l.job(0), "error")), (1, 2, "downloading", ""));
        assert_eq!((text(&l.downloads[1], "url"), text(&l.downloads[1], "file")), ("https://cdn.example/d/9f3a?token=new", "Game One.pkg"));
        assert!(says(&again, "Downloading · Direct · Game One.pkg"));

        // A download saved before the page was kept with it finds the page in the catalogue.
        l.tell("download", json!({"state":"failed","error":"403"})).unwrap();
        l.app.jobs[0].as_object_mut().unwrap().remove("page");
        assert!(l.app.job_page(&l.app.jobs[0]).is_none(), "the catalogue does not say which file this page gives");
        let legacy = l.click("tab:Downloads", json!({}));
        assert!(has(&legacy, &format!("job:refresh-link:{id}")) && has(&legacy, &format!("refresh-page:{id}")));
        let before = l.other.iter().filter(|q| q["type"] == "download_page").count();
        l.click(&format!("job:refresh-link:{id}"), json!({}));
        assert_eq!(l.other.iter().filter(|q| q["type"] == "download_page").count(), before, "never guess another release's page");
        l.click(&format!("job:refresh-link:{id}"), json!({format!("refresh-page:{id}"): "https://akirabox.com/exact-file"}));
        let asked = l.other.iter().rfind(|q| q["type"] == "download_page").unwrap().clone();
        assert_eq!(asked["url"], "https://akirabox.com/exact-file");
        l.send(json!({"type":"download_page","task":asked["task"],"ok":true,"url":"https://cdn.example/refreshed.pkg","file":"Game One.pkg"}));
        assert_eq!(text(l.job(0), "source"), "https://cdn.example/refreshed.pkg");
        assert_eq!(text(&l.saved_jobs()[0], "page"), "https://akirabox.com/exact-file");
        assert_eq!(l.app.jobs.len(), 1);
        l.tell("download", json!({"state":"failed","error":"401"}));
        l.app.jobs[0].as_object_mut().unwrap().remove("page");
        // The game has the same file on two hosts and another file on this one: the page is this file's, on the link's host.
        let (g, r) = (0..l.app.groups.len()).flat_map(|g| (0..l.app.groups[g].1.len()).map(move |r| (g, r))).find(|&(g, r)| text(&l.app.groups[g].1[r], "url") == "https://akirabox.com/abc/file").unwrap();
        let mut viking = l.app.groups[g].1[r].clone();
        viking["provider"] = json!("Vikingfile");
        viking["url"] = json!("https://vikingfile.com/f/abc");
        viking["filename"] = json!("Game One.pkg");
        let mut other = l.app.groups[g].1[r].clone();
        other["url"] = json!("https://akirabox.com/other/file");
        other["filename"] = json!("Game One.exfat");
        l.app.groups[g].1[r]["url"] = json!("https://akirabox.to/abc/file");
        l.app.groups[g].1[r]["filename"] = json!("Game One.pkg");
        l.app.groups[g].1.insert(0, other);
        l.app.groups[g].1.insert(0, viking);
        l.app.jobs[0]["source"] = json!("https://eeur1.akirabox.com/uploads/Game%20One.pkg?access=1");
        assert_eq!(l.app.job_page(&l.app.jobs[0]).unwrap().0, "https://akirabox.to/abc/file");
    }

    #[test]
    fn archive_refresh_opens_the_item_page_and_checks_the_file() {
        let mut l = Launcher::new();
        l.window = true;
        l.start();
        let source = "https://archive.org/download/example-item/Game%20One.pkg";
        l.click("add-link", json!({l.app.used("download_link"):source,"delivery":"direct"}));
        l.tell("download", json!({"state":"failed","error":"401"}));
        let id = text(l.job(0), "id").to_owned();
        for page in [source, "https://ia800100.us.archive.org/12/items/example-item/Game%20One.pkg"] {
            l.app.jobs[0]["page"] = json!(page);
            l.click(&format!("job:refresh-link:{id}"), json!({}));
            let request = l.other.iter().rfind(|q| q["type"] == "download_page").unwrap().clone();
            assert_eq!(request["url"], "https://archive.org/details/example-item");
            l.send(json!({"type":"download_page","task":request["task"],"ok":true,"url":"https://archive.org/download/example-item/Wrong.pkg","file":"Wrong.pkg"}));
            assert_eq!(text(l.job(0), "source"), source);
            assert_eq!(text(l.job(0), "status"), "error");
        }
        l.click(&format!("job:refresh-link:{id}"), json!({}));
        let request = l.other.iter().rfind(|q| q["type"] == "download_page").unwrap().clone();
        l.send(json!({"type":"download_page","task":request["task"],"ok":true,"url":"https://archive.org/download/example-item/Game%20One.pkg?fresh=1","file":"Game One.pkg"}));
        assert_eq!(text(l.job(0), "status"), "downloading");
        assert_eq!(l.downloads.len(), 2);
    }

    #[test]
    fn an_encrypted_catalogue_is_opened_in_steps_that_show_progress() {
        let mut l = Launcher::with_catalogue();
        let (key, generation) = (l.app.catalogues[0].key, l.app.generation);
        let arrived = l.send(json!({"type":"http","task":format!("{generation}|r.l.cat:{key}"),"ok":true,"status":200,"body_base64":"not base64!"})).unwrap();
        assert!(says(&arrived, "Decrypting and reading the catalogue") && l.timers.len() == 1 && l.app.groups.len() == 2, "nothing is opened in the message that brings it");
        assert!(l.send(json!({"type":"timer","task":"load|other"})).is_none());
        let opened = l.tick().unwrap();
        assert!(says(&opened, "Listing the games") && l.timers.len() == 2 && l.app.catalogues[0].error.is_empty());
        let listed = l.tick().unwrap();
        assert!(l.app.loading.is_none() && !says(&listed, "Listing the games") && l.app.catalogues[0].error.contains("base64") && l.timers.len() == 2);
    }

    #[test]
    fn config_sets_how_many_downloads_run_at_once() {
        let mut l = Launcher::with_catalogue();
        let config = l.click("tab:Config", json!({}));
        assert!(says(&config, "Simultaneous computer downloads") && has(&config, "slots:-") && has(&config, "slots:+") && l.app.max_active == 2);
        l.click("slots:-", json!({}));
        l.click("slots:-", json!({}));
        assert!(l.app.max_active == 1 && l.files[SETTINGS].contains("\"simultaneousDownloads\":1"), "never under one, and kept");
        l.click("tab:Downloads", json!({}));
        for n in 0..3 { l.click("add-link", json!({l.app.used("download_link"):format!("https://files.example/{n}.pkg"),"delivery":"direct"})); }
        assert_eq!((l.downloads.len(), l.app.jobs.iter().filter(|j| text(j, "status") == "queued").count()), (1, 2), "one runs, two wait");
        l.click("slots:+", json!({}));
        assert_eq!((l.downloads.len(), l.app.max_active), (2, 2), "a freed place is taken at once");
        for _ in 0..9 { l.click("slots:+", json!({})); }
        assert_eq!((l.app.max_active, l.downloads.len()), (5, 3));
        let mut again = Launcher::new();
        again.files = l.files.clone();
        again.start();
        assert_eq!(again.app.max_active, 5);
    }

    #[test]
    fn a_paused_download_can_be_removed_from_the_list() {
        let mut l = Launcher::with_catalogue();
        l.click("tab:Downloads", json!({}));
        let running = l.click("add-link", json!({l.app.used("download_link"):"https://files.example/a.pkg","delivery":"direct"}));
        let id = text(l.job(0), "id").to_owned();
        assert!(has(&running, &format!("job:pause:{id}")) && !has(&running, &format!("job:forget:{id}")));
        l.click(&format!("job:forget:{id}"), json!({}));
        assert!(l.app.jobs.len() == 1 && l.app.error.contains("Pause or cancel"), "a running download is not removed");
        let paused = l.click(&format!("job:pause:{id}"), json!({}));
        assert!(has(&paused, &format!("job:resume:{id}")) && has(&paused, &format!("job:forget:{id}")) && l.cancelled.len() == 1);
        l.click(&format!("job:forget:{id}"), json!({}));
        assert!(l.app.jobs.is_empty());
        // What came of it is deleted with it.
        assert_eq!(l.other.iter().filter(|q| q["type"] == "delete").collect::<Vec<_>>(), [&json!({"type":"delete","file":"a.pkg"})]);

        // A finished download leaves the list alone: the game stays.
        l.click("add-link", json!({l.app.used("download_link"):"https://files.example/b.pkg","delivery":"direct"}));
        let id = text(l.job(0), "id").to_owned();
        l.tell("download", json!({"state":"done","received":2e9,"path":"/games/b.pkg"}));
        l.click(&format!("job:forget:{id}"), json!({}));
        assert!(l.app.jobs.is_empty() && l.other.iter().filter(|q| q["type"] == "delete").count() == 1);

        // A launcher without the request is asked nothing.
        let mut old = Launcher::with_catalogue();
        old.delete = false;
        old.start();
        old.click("tab:Downloads", json!({}));
        old.click("add-link", json!({old.app.used("download_link"):"https://files.example/a.pkg","delivery":"direct"}));
        let id = text(old.job(0), "id").to_owned();
        let paused = old.click(&format!("job:pause:{id}"), json!({}));
        assert!(widgets(&paused).iter().any(|w| text(w, "id") == format!("job:forget:{id}") && text(w, "hint").contains("stay")));
        old.click(&format!("job:forget:{id}"), json!({}));
        assert!(old.app.jobs.is_empty() && !old.other.iter().any(|q| q["type"] == "delete"));
    }

    #[test]
    fn a_direct_download_is_fetched_and_installed() {
        let mut l = Launcher::with_catalogue();
        let game = l.click("details:g1", json!({}));
        assert!(says(&game, "All about it.") && has(&game, "download") && has(&game, "delivery") && !has(&game, "storage") && !has(&game, "provider") && says(&game, "Saved to /games"));
        let key = l.app.catalogues[0].key;
        let page = l.click("download", json!({"release":format!("c{key}-one"),"delivery":"direct"}));
        assert_eq!((l.app.page.as_str(), l.app.error.as_str(), l.downloads.len()), (DOWNLOADS, "", 1));
        assert_eq!((text(&l.downloads[0], "url"), text(&l.downloads[0], "file")), ("https://files.example/dl/Game%20One.pkg", "Game One.pkg"));
        assert_eq!((text(l.job(0), "status"), text(l.job(0), "title"), text(l.job(0), "gameId")), ("downloading", "Game One", "g1"));
        assert!(says(&page, "Downloading · Direct · Game One.pkg") && has(&page, &format!("job:pause:{}", text(l.job(0), "id"))));
        assert!(widgets(&page).iter().any(|w| text(w, "src") == "https://img.example/g1.jpg"), "the game's cover");
        assert!(l.timers.is_empty(), "a download reports by itself");
        let id = text(l.job(0), "id").to_owned();
        l.click("tab:Browse", json!({}));
        l.click("details:g1", json!({}));
        l.click("download", json!({"release":format!("c{key}-one"),"delivery":"direct"}));
        assert!(l.app.error.contains("already") && l.app.jobs.len() == 1);
        l.click("tab:Downloads", json!({}));

        let half = l.tell("download", json!({"state":"progress","received":1e9,"total":2e9})).unwrap();
        assert!(says(&half, "1.00 GB / 2.00 GB · 50%"));
        // Pause stops the launcher's task; resume starts another that continues the part file.
        l.click(&format!("job:pause:{id}"), json!({}));
        assert_eq!((l.cancelled.as_slice(), text(l.job(0), "status")), ([text(&l.downloads[0], "task").to_owned()].as_slice(), "paused"));
        assert!(l.tell("download", json!({"state":"cancelled"})).is_none(), "the stopped task's last word changes nothing");
        l.click(&format!("job:resume:{id}"), json!({}));
        assert_eq!((l.downloads.len(), text(&l.downloads[1], "file"), text(l.job(0), "status")), (2, "Game One.pkg", "downloading"));
        assert!(l.send(json!({"type":"download","task":l.downloads[0]["task"],"state":"failed","error":"late"})).is_none(), "an earlier task is not listened to");
        // A failure is shown and can be tried again.
        let failed = l.tell("download", json!({"state":"failed","error":"curl: (22) 404"})).unwrap();
        assert!(says(&failed, "curl: (22) 404"), "a failure shows without choosing a group");
        let failed = l.send(json!({"type":"event","id":"download_group","value":"Failed","fields":{}})).unwrap();
        assert!(says(&failed, "curl: (22) 404") && has(&failed, &format!("job:retry:{id}")));
        l.click(&format!("job:retry:{id}"), json!({}));
        l.tell("download", json!({"state":"done","received":2e9,"path":"/games/Game One.pkg"}));
        assert_eq!((text(l.job(0), "status"), text(l.job(0), "output"), l.extractions.len()), ("complete", "/games/Game One.pkg", 0));
        assert_eq!(text(&l.saved_jobs()[0], "status"), "complete", "the list is saved");
        let finished = l.send(json!({"type":"event","id":"download_group","value":"Finished","fields":{}})).unwrap();
        assert!(!has(&finished, &format!("job:install-local:{id}")) && says(&finished, "/games/Game One.pkg"));
        l.app.context["library_roots"] = json!(["/elsewhere"]);
        l.app.context["games_dir"] = json!("/elsewhere");
        let outside = l.click("tab:Downloads", json!({}));
        assert!(has(&outside, &format!("job:install-local:{id}")));
        l.click(&format!("job:install-local:{id}"), json!({}));
        assert_eq!(l.other.last().unwrap(), &json!({"type":"install_package","path":"/games/Game One.pkg","title":"Game One"}));
        l.click(&format!("job:open:{id}"), json!({}));
        assert_eq!(l.other.last().unwrap(), &json!({"type":"open","target":"/games"}));
        l.click(&format!("job:cancel:{id}"), json!({}));
        assert!(l.app.error.contains("ended"));
        l.click(&format!("job:forget:{id}"), json!({}));
        assert!(l.app.jobs.is_empty() && l.saved_jobs() == json!([]));
        l.click("job:forget:../x", json!({}));
        assert_eq!(l.app.error, "This download is gone");
    }

    #[test]
    fn extraction_progress_never_uses_the_compressed_download_size() {
        let mut l = Launcher::new();
        l.start();
        l.click("add-link", json!({l.app.used("download_link"): "https://files.example/game.7z", "delivery":"direct"}));
        l.tell("download", json!({"state":"done","received":130.4e9,"total":130.4e9,"path":"/games/game.7z"}));
        let progress = l.tell("extract", json!({"state":"progress","written":142.96e9})).unwrap();
        assert!(says(&progress, "Unpacked so far: 142.96 GB"));
        assert!(!widgets(&progress).iter().any(|w| text(w, "type") == "progress" && text(w, "text").contains("Unpacking")));
        let status = l.other.iter().rev().find(|r| r["type"] == "status").unwrap();
        assert!(text(status, "text").contains("142.96 GB unpacked") && !text(status, "text").contains('%'));
        let known = l.tell("extract", json!({"state":"progress","written":150e9,"total":200e9})).unwrap();
        assert!(says(&known, "150.00 GB / 200.00 GB · 75% · 50.00 GB remaining"));
        let finishing = l.tell("extract", json!({"state":"progress","written":200e9})).unwrap();
        assert!(says(&finishing, "200.00 GB / 200.00 GB · 99%"));
        assert_eq!(text(l.job(0), "status"), "extracting");
        let exceeded = l.tell("extract", json!({"state":"progress","written":210e9})).unwrap();
        assert!(!widgets(&exceeded).iter().any(|w| text(w, "type") == "progress" && text(w, "text").contains("Unpacking")));
        l.tell("extract", json!({"state":"done","written":210e9,"files":1,"path":"/games/game"}));
        assert_eq!(text(l.job(0), "status"), "complete");
    }

    #[test]
    fn links_wait_for_a_slot_and_archives_are_unpacked() {
        let mut l = Launcher::new();
        l.start();
        for bad in ["", "http://plain.example/a.zip", "ftp://x/a", "magnet:?dn=x", "https://a b/c"] {
            l.click("add-link", json!({l.app.used("download_link"): bad}));
            assert!(l.app.error.contains("https://"), "{bad:?}");
        }
        let add = |l: &mut Launcher, link: &str, title: &str| {
            let (field, name) = (l.app.used("download_link"), l.app.used("link_title"));
            l.click("add-link", json!({field: link, name: title, "delivery":"direct"}))
        };
        add(&mut l, "https://files.example/a/My%20Game.7z?sig=1#x", "");
        assert_eq!(l.app.error, "");
        add(&mut l, "https://other.example/b/my%20game.7z", "Second");
        add(&mut l, "https://files.example/..%2F..%2F.hidden", "Third");
        let names: Vec<&str> = l.app.jobs.iter().map(|j| text(j, "filename")).collect();
        assert_eq!(names[0], "My Game.7z");
        assert!(names[1] != names[0] && names[1].ends_with("my game.7z"), "two downloads never share a file: {names:?}");
        assert_eq!(names[2], "_.._.hidden", "a name from a link is made plain");
        assert_eq!((text(l.job(0), "title"), text(l.job(1), "title")), ("My Game", "Second"));
        assert_eq!(l.app.jobs.iter().map(|j| text(j, "status")).collect::<Vec<_>>(), ["downloading", "downloading", "queued"], "two at a time");
        assert_eq!(l.downloads.len(), 2);

        // The first arrives: it is unpacked, and the third starts.
        l.send(json!({"type":"download","task":l.downloads[0]["task"],"state":"done","received":5e8,"path":"/games/My Game.7z"}));
        assert_eq!((text(l.job(0), "status"), l.downloads.len(), text(l.job(2), "status")), ("extracting", 3, "downloading"));
        let id = text(l.job(0), "id").to_owned();
        assert_eq!(l.extractions[0], json!({"type":"extract","task":l.extractions[0]["task"],"path":"/games/My Game.7z","folder":format!("My Game ({id})")}));
        let unpacking = l.tell("extract", json!({"state":"progress","written":3e8})).unwrap();
        assert!(says(&unpacking, "Unpacking") && says(&unpacking, "Unpacked so far: 0.30 GB"));
        // A wrong password: the user gives one and the archive is unpacked again.
        l.tell("extract", json!({"state":"failed","error":"Passphrase required for this entry"}));
        let failed = l.send(json!({"type":"event","id":"download_group","value":"Failed","fields":{}})).unwrap();
        assert!(says(&failed, "Passphrase required") && has(&failed, &format!("job:archive-password:{id}")));
        let field = l.app.secret("archive_password");
        l.click(&format!("job:archive-password:{id}"), json!({field: "s3cret"}));
        assert_eq!((l.extractions.len(), text(&l.extractions[1], "password"), text(&l.extractions[1], "folder")), (2, "s3cret", format!("My Game ({id})").as_str()));
        assert_ne!(l.extractions[1]["task"], l.extractions[0]["task"]);
        l.tell("extract", json!({"state":"done","path":format!("/games/My Game ({id})"),"files":12,"written":9e8}));
        assert_eq!((text(l.job(0), "status"), text(l.job(0), "output")), ("complete", format!("/games/My Game ({id})").as_str()));
        let finished = l.send(json!({"type":"event","id":"download_group","value":"Finished","fields":{}})).unwrap();
        // The game is out: its archive is deleted, and nothing says it is kept.
        assert_eq!(l.other.iter().filter(|q| q["type"] == "delete").collect::<Vec<_>>(), [&json!({"type":"delete","file":"My Game.7z"})]);
        assert!(!says(&finished, "The archive is kept") && !has(&finished, &format!("job:install-local:{id}")));
        l.click(&format!("job:open:{id}"), json!({}));
        assert_eq!(l.other.last().unwrap(), &json!({"type":"open","target":format!("/games/My Game ({id})")}));

        // Cancel stops the task; a cancelled download can be resumed.
        let second = text(l.job(1), "id").to_owned();
        l.click(&format!("job:cancel:{second}"), json!({}));
        assert!(l.cancelled.contains(&text(&l.downloads[1], "task").to_owned()) && text(l.job(1), "status") == "cancelled");
        l.click(&format!("job:forget:{}", text(l.job(2), "id")), json!({}));
        assert!(l.app.error.contains("cancel this download"));
    }

    #[test]
    fn a_magnet_goes_through_torbox() {
        let mut l = Launcher::with_catalogue();
        l.click("details:g1", json!({}));
        let key = l.app.catalogues[0].key;
        let magnet = l.app.groups[0].1[1]["id"].as_str().unwrap().to_owned();
        assert!(magnet.starts_with(&format!("c{key}-")));
        // A magnet has no direct way: TorBox it is, whatever was chosen.
        let page = l.click("download", json!({"release":magnet,"delivery":"direct"}));
        assert_eq!(l.app.error, "");
        let create = l.calls.iter().find(|c| c.0 == "POST").unwrap();
        assert_eq!((create.1.as_str(), &create.3, &create.4), ("torrents/createtorrent", &json!({"magnet":MAGNET}), &Value::Null));
        assert_eq!((text(l.job(0), "status"), &l.job(0)["torboxId"], text(l.job(0), "delivery"), text(l.job(0), "password")), ("torbox", &json!(7), "torbox", "pw"));
        assert_eq!(l.calls.last().unwrap().1, "torrents/mylist", "looked at once");
        assert_eq!(l.calls.last().unwrap().2, json!({"id":7,"bypass_cache":true}));
        assert!(says(&page, "TorBox is fetching it (downloading)") && says(&page, "On TorBox: 1.50 GB / 3.00 GB · 50%") && says(&page, "2.0 MB/s"));
        assert_eq!((l.timers.len(), l.timers[0]["ms"].as_u64(), l.downloads.len()), (1, Some(3000), 0));
        let id = text(l.job(0), "id").to_owned();

        // Paused: TorBox is not asked; resumed: asked again.
        l.click(&format!("job:pause:{id}"), json!({}));
        let before = l.calls.len();
        l.tick();
        assert_eq!(l.calls.len(), before);
        l.click(&format!("job:resume:{id}"), json!({}));
        assert_eq!((l.calls.len(), text(l.job(0), "status")), (before + 1, "torbox"), "the same TorBox download, not a new one");

        // TorBox has it: several files come as one zip, which is unpacked with the catalogue's password.
        l.item["download_finished"] = json!(true);
        l.item["progress"] = json!(1);
        l.item["files"] = json!([{"id":0,"name":"My Homebrew/a.pkg","short_name":"a.pkg","size":2e9},{"id":1,"name":"My Homebrew/readme.txt","short_name":"readme.txt","size":100}]);
        l.tick();
        let link = l.calls.last().unwrap();
        assert_eq!((link.1.as_str(), &link.2), ("torrents/requestdl", &json!({"torrent_id":7,"zip_link":true})));
        assert_eq!((text(&l.downloads[0], "url"), text(&l.downloads[0], "file"), text(l.job(0), "status")), ("https://store.torbox.example/file?sig=1", "My Homebrew.zip", "downloading"));
        l.tell("download", json!({"state":"done","received":2e9,"path":"/games/My Homebrew.zip"}));
        assert_eq!((text(&l.extractions[0], "password"), text(&l.extractions[0], "folder")), ("pw", format!("Game One ({id})").as_str()));
        // After a failed download the link is asked for again: TorBox's links do not last.
        let mut l2 = Launcher::new();
        l2.item["download_finished"] = json!(true);
        l2.item["files"] = json!([{"id":3,"name":"x/Tool.pkg","short_name":"Tool.pkg","size":1e9}]);
        l2.start();
        l2.click("add-link", json!({l2.app.used("download_link"): MAGNET}));
        assert_eq!((text(l2.job(0), "title"), text(&l2.downloads[0], "file")), ("My Homebrew", "Tool.pkg"));
        assert_eq!(l2.calls.last().unwrap().2, json!({"torrent_id":7,"file_id":3}));
        let asked = l2.calls.len();
        l2.tick();
        assert_eq!((l2.calls.len(), l2.timers.len()), (asked, 1), "nothing left to ask TorBox about: no call, no new timer");
        l2.tell("download", json!({"state":"failed","error":"curl: (22) 403"}));
        let links = l2.calls.iter().filter(|c| c.1 == "torrents/requestdl").count();
        l2.click(&format!("job:retry:{}", text(l2.job(0), "id")), json!({}));
        assert_eq!((l2.calls.iter().filter(|c| c.1 == "torrents/requestdl").count(), l2.downloads.len(), l2.calls.iter().filter(|c| c.0 == "POST").count()), (links + 1, 2, 1));
    }

    #[test]
    fn links_and_torrent_files_go_through_torbox_too() {
        let mut l = Launcher::new();
        l.item["download_finished"] = json!(true);
        l.item["files"] = json!([{"id":0,"name":"big.rar","short_name":"big.rar","size":4e9}]);
        l.start();
        let add = |l: &mut Launcher, link: &str, delivery: &str| l.click("add-link", json!({l.app.used("download_link"): link, "delivery": delivery}));
        add(&mut l, "https://host.example/f/big.rar", "torbox");
        let create = l.calls.iter().find(|c| c.0 == "POST").unwrap();
        assert_eq!((create.1.as_str(), &create.3), ("webdl/createwebdownload", &json!({"link":"https://host.example/f/big.rar"})));
        let link = l.calls.last().unwrap();
        assert_eq!((link.1.as_str(), &link.2), ("webdl/requestdl", &json!({"web_id":7,"file_id":0})));
        assert_eq!(text(&l.downloads[0], "file"), "big.rar");

        // A .torrent link: the file is fetched first, then handed to TorBox.
        add(&mut l, "https://host.example/t/Thing.torrent?x=1", "direct");
        let id = text(l.job(1), "id").to_owned();
        assert_eq!((text(&l.downloads[1], "url"), text(&l.downloads[1], "file"), text(l.job(1), "status")), ("https://host.example/t/Thing.torrent?x=1", format!("{id}.torrent").as_str(), "torbox"));
        let posts = l.calls.iter().filter(|c| c.0 == "POST").count();
        l.tell("download", json!({"state":"done","received":20000,"path":format!("/games/{id}.torrent")}));
        let create = l.calls.iter().filter(|c| c.0 == "POST").nth(posts).unwrap();
        assert_eq!((create.1.as_str(), &create.3, &create.4), ("torrents/createtorrent", &json!({}), &json!(format!("/games/{id}.torrent"))));
        assert_eq!((text(l.job(1), "title"), text(l.job(1), "status")), ("Thing", "downloading"));

        // TorBox refuses a link: its own words are shown on the download.
        add(&mut l, "https://host.example/refused.zip", "torbox");
        assert_eq!((text(l.job(2), "status"), text(l.job(2), "error")), ("error", "TorBox: This link cannot be fetched."));
        // A download TorBox no longer lists fails after a few looks, and a retry hands it over anew.
        l.item = json!([]);
        l.app.jobs[1]["status"] = json!("torbox");
        l.app.jobs[1]["ready"] = json!(false);
        l.click("refresh", json!({}));
        for _ in 0..4 { l.tick(); }
        assert_eq!((text(l.job(1), "status"), l.job(1)["lost"] == true), ("error", true));
        assert!(text(l.job(1), "error").contains("no longer in your TorBox account"));
        let posts = l.calls.iter().filter(|c| c.0 == "POST").count();
        l.click(&format!("job:retry:{id}"), json!({}));
        assert_eq!(l.calls.iter().filter(|c| c.0 == "POST").count(), posts + 1);

        // Without a key nothing is sent to TorBox.
        let mut none = Launcher::new();
        none.torbox = false;
        none.start();
        none.click("add-link", json!({none.app.used("download_link"): MAGNET}));
        assert!(none.app.error.contains("TorBox needs your API key") && none.app.jobs.is_empty());
        none.click("add-link", json!({none.app.used("download_link"): "https://host.example/a.pkg", "delivery":"torbox"}));
        assert!(none.app.error.contains("TorBox needs your API key") && none.app.jobs.is_empty());
        let pref = none.click("torbox-pref", json!({"always_torbox":true}));
        assert!(none.app.always_torbox && none.files[SETTINGS].contains("\"alwaysTorbox\":true"));
        assert_eq!(text(widgets(&pref).iter().find(|w| text(w, "id") == "delivery").unwrap(), "value"), "torbox");
    }

    #[test]
    fn downloads_go_on_after_a_restart_and_pause_for_orbit() {
        let mut l = Launcher::new();
        l.start();
        l.click("add-link", json!({l.app.used("download_link"): "https://files.example/a.pkg", "delivery":"direct"}));
        l.click("add-link", json!({l.app.used("download_link"): "https://files.example/b.zip", "delivery":"direct"}));
        l.send(json!({"type":"download","task":l.downloads[1]["task"],"state":"done","received":1e6,"path":"/games/b.zip"}));
        l.click("add-link", json!({l.app.used("download_link"): MAGNET}));
        assert_eq!(l.app.jobs.iter().map(|j| text(j, "status")).collect::<Vec<_>>(), ["downloading", "extracting", "torbox"]);

        // The launcher closes and opens again: each goes on from its step.
        let mut again = Launcher::new();
        again.files = l.files.clone();
        let page = again.start();
        assert_eq!(again.app.jobs.iter().map(|j| text(j, "status")).collect::<Vec<_>>(), ["downloading", "extracting", "torbox"]);
        assert_eq!((again.downloads.len(), text(&again.downloads[0], "file"), again.extractions.len(), text(&again.extractions[0], "path")), (1, "a.pkg", 1, "/games/b.zip"));
        assert_ne!(again.downloads[0]["task"], l.downloads[0]["task"], "a new task; the old one is told to stop");
        assert!(again.cancelled.contains(&text(&l.downloads[0], "task").to_owned()));
        assert_eq!((again.calls.iter().filter(|c| c.0 == "POST").count(), again.calls.iter().filter(|c| c.1 == "torrents/mylist").count(), again.timers.len()), (0, 1, 1), "TorBox's download is looked at, not added again");
        assert!(has(&page, "add-link"));
        let next = text(again.job(2), "id").to_owned();
        again.click("add-link", json!({again.app.used("download_link"): "https://files.example/c.pkg", "delivery":"direct"}));
        assert_ne!(text(again.job(3), "id"), next, "ids are not used twice");

        // Connecting to Orbit Zero pauses what runs; coming back shows it paused.
        let reply = again.app.handle(&json!({"type":"event","id":"zero-connect","fields":{}})).unwrap();
        let written = list(&reply["requests"], &[]).iter().find(|r| text(r, "name") == crate::local::JOBS).expect("the list is saved");
        let saved: Value = serde_json::from_str(text(written, "text")).unwrap();
        assert_eq!(list(&reply["requests"], &[]).iter().filter(|r| r["type"] == "cancel").count(), 3, "the downloads and the extraction are stopped");
        assert_eq!(list(&saved, &[]).iter().map(|j| text(j, "status")).collect::<Vec<_>>(), ["paused", "paused", "torbox", "paused"]);
        assert!(again.app.jobs.is_empty() && again.app.mode == Mode::Zero);
        assert!(again.send(json!({"type":"download","task":again.downloads[0]["task"],"state":"done","path":"/games/a.pkg"})).is_none());
    }

    #[test]
    fn names_and_catalogues_are_made_safe() {
        use crate::local::{file_name, is_archive, is_package, link_kind, parse_catalogue};
        assert_eq!(file_name("a/b\\c:d\u{7}.pkg", "x"), "a_b_c_d_.pkg");
        assert_eq!(file_name(" ..  ", "fallback.bin"), "fallback.bin");
        let long = file_name(&format!("{}.tar.gz", "é".repeat(200)), "x");
        assert!(long.len() <= 180 && long.ends_with(".gz") && long.is_char_boundary(long.len()));
        assert!(is_archive("A.ZIP") && is_archive("a.tar.zst") && !is_archive("a.pkg") && is_package("A.FFPKG") && !is_package("a.pkg.part"));
        assert_eq!(link_kind("https://h.example/a.TORRENT?x"), Ok("torrent"));
        assert_eq!(link_kind(MAGNET), Ok("magnet"));
        assert!(link_kind("https://").is_err() && link_kind("javascript:alert(1)").is_err() && link_kind(&format!("https://h.example/{}", "a".repeat(5000))).is_err());
        // A bare list works, ids become plain, and a missing name is the host.
        let (name, rows) = parse_catalogue(&json!([{"id":"a b/../c","title":"T","url":"https://h.example/t.pkg","sourceId":"x,y"},{"title":"U","magnet":MAGNET}]), 4, "https://h.example:8443/list.json");
        assert_eq!((name.as_str(), rows.len(), text(&rows[0], "id"), text(&rows[0], "gameId"), text(&rows[0], "sourceId")), ("h.example:8443", 2, "c4-ab..c", "c4-ab..c", "xy"));
        assert!(text(&rows[1], "id").starts_with("c4-") && text(&rows[1], "url").is_empty() && text(&rows[1], "sourceId") == "h.example:8443");
        assert!(parse_catalogue(&json!("nope"), 1, "https://h.example").1.is_empty());
    }
    #[test]
    fn the_download_folder_is_chosen_in_config() {
        let context = |roots: Value| json!({"type":"context","api":1,"games":[],"library_roots":roots,"games_dir":"/installed","download_dir":"/games","scanning":false,"torbox":false});
        let requests = |reply: &Value, kind: &str| -> Vec<Value> { list(&reply["requests"], &[]).iter().filter(|r| text(r, "type") == kind).cloned().collect() };
        let mut app = App::new();
        app.handle(&context(json!(["/games", "/more"])));
        app.handle(&json!({"type":"state","name":SETTINGS,"text":json!({"mode":"local","catalogues":[CATALOGUE]}).to_string()}));
        app.handle(&json!({"type":"state","name":crate::local::JOBS,"text":""}));
        let config = app.handle(&json!({"type":"event","id":"tab:Config","fields":{}})).unwrap();
        list(&config["view"]["widgets"], &[]).iter().for_each(check);
        let choice = widgets(&config).into_iter().find(|w| text(w, "id") == "download_folder").expect("the folders of the library are offered");
        assert_eq!((text(&choice, "value"), list(&choice["options"], &[]).len()), ("/games", 3));
        assert!(has(&config, "folder-use") && !says(&config, "no Orbit app is needed") && !says(&config, "first folder") && !says(&config, "Download folder:"));

        // A folder of the library is used at once and remembered.
        let chosen = app.handle(&json!({"type":"event","id":"download_folder","value":"/more","fields":{"download_folder":"/more"}})).unwrap();
        assert_eq!(app.download_dir(), "/more");
        assert!(text(&requests(&chosen, "write_state")[0], "text").contains("\"downloadFolder\":\"/more\""));
        app.handle(&json!({"type":"event","id":"download_folder","value":"/etc","fields":{"download_folder":"/etc"}}));
        assert!(app.error.contains("library") && app.download_dir() == "/more");

        // Another folder is used once the user let the launcher add it to the library.
        for bad in ["games", "/a/../b", ""] {
            let reply = app.handle(&json!({"type":"event","id":"folder-use","fields":{app.used("folder_path"): bad}})).unwrap();
            assert!(app.error.contains("full path") && requests(&reply, "add_library_folder").is_empty(), "{bad}");
        }
        let asked = app.handle(&json!({"type":"event","id":"folder-use","fields":{app.used("folder_path"): " /new/place/ "}})).unwrap();
        assert_eq!(requests(&asked, "add_library_folder"), [json!({"type":"add_library_folder","path":"/new/place/"})]);
        assert!(says(&asked, "Waiting for you to add /new/place/") && app.download_dir() == "/more");
        let added = app.handle(&context(json!(["/games", "/more", "/new/place"]))).unwrap();
        assert!(app.download_dir() == "/new/place" && app.folder_wanted.is_empty() && !requests(&added, "write_state").is_empty());

        // Downloads name the folder, and an archive is unpacked where it was downloaded.
        let link = app.handle(&json!({"type":"event","id":"add-link","fields":{app.used("download_link"): "https://files.example/a.7z", "delivery":"direct"}})).unwrap();
        let download = requests(&link, "download").pop().expect("the download starts");
        assert_eq!(download["dir"], "/new/place");
        let done = app.handle(&json!({"type":"download","task":download["task"],"state":"done","received":5,"path":"/new/place/a.7z"})).unwrap();
        assert_eq!(requests(&done, "extract")[0]["dir"], "/new/place");
        // A folder that left the library is no longer used.
        app.handle(&context(json!(["/games"])));
        assert_eq!(app.download_dir(), "/games");
    }
}

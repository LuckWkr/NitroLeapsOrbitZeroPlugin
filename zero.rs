//! Orbit Zero (the Orbit app on this computer) through its interface for
//! other apps, `/api/integrations/v1`.
//!
//! The user allows other apps in Orbit Zero (Settings → Devices) and approves
//! this one there; Orbit Zero then gives it a token that stays valid until
//! the user disconnects the app. Orbit Zero keeps the catalogue: it filters
//! and pages it, so the plugin holds one page of games. A download or an
//! action on one is a request Orbit Zero accepts first and finishes later;
//! the plugin asks how each ended.

use crate::app::{App, Mode, BROWSE, DOWNLOADS, ZERO_PORT};
use crate::{list, quote, text, Match, PAGE_SIZE};
use serde_json::{json, Value};

const APP_NAME: &str = "NitroLeaps";
const NOT_OFFERED: &str = "Orbit Zero does not offer this to other apps; do it in Orbit Zero.";

/// A job id as Orbit Zero writes it: `computer:` or `ps5:` and hexadecimal digits.
fn job_id(id: &str) -> bool {
    id.split_once(':').is_some_and(|(route, key)| matches!(route, "computer" | "ps5") && !key.is_empty() && key.bytes().all(|b| b.is_ascii_hexdigit()))
}

impl App {
    fn zero_url(&self, path: &str) -> String {
        // Orbit Zero answers other apps only under this exact host.
        format!("http://127.0.0.1:{}/api/integrations/v1{path}", self.zero_port)
    }

    fn zero_headers(&self) -> Value {
        let mut headers = json!({"Accept":"application/json"});
        if !self.zero_token.is_empty() { headers["Authorization"] = json!(format!("Bearer {}", self.zero_token)); }
        headers
    }

    /// One read of the running refresh.
    fn zero_read(&mut self, name: &str, path: &str) {
        let (url, headers) = (self.zero_url(path), self.zero_headers());
        self.send(&format!("r.z.{name}"), "GET", url, headers, None);
    }

    /// Something for Orbit Zero to do; it accepts the request and finishes it later.
    fn zero_post(&mut self, name: &str, path: &str, body: Value) {
        let (url, mut headers) = (self.zero_url(path), self.zero_headers());
        // A key of its own for every action, also after a restart of the launcher.
        self.zero_actions += 1;
        headers["Idempotency-Key"] = json!(format!("nitroleaps-{}", self.zero_actions));
        self.save();
        self.send(&format!("a.z.{name}"), "POST", url, headers, Some(body));
    }

    /// The games of the catalogue the filters ask for, from `offset` on.
    fn zero_query(&self, offset: usize) -> String {
        let mut query = format!("/catalogue?kind=games&limit={PAGE_SIZE}&offset={offset}");
        for (key, name) in [("query", "q"), ("platform", "platform"), ("source", "source"), ("format", "format")] {
            let value = crate::filter_text(&self.filters, key);
            if !value.trim().is_empty() { query.push_str(&format!("&{name}={}", quote(value.trim()))); }
        }
        query
    }

    pub(crate) fn zero_refresh(&mut self) {
        if !self.zero_token.is_empty() {
            self.zero_read("status", "/status");
        } else if let Some((id, secret)) = self.zero_request.clone() {
            let url = self.zero_url("/connect/status");
            self.send("r.z.approval", "POST", url, json!({"Accept":"application/json"}), Some(json!({"requestId":id,"requestSecret":secret})));
        } else if self.zero_auto {
            // Not connected yet: ask Orbit Zero by itself, and again later while it does not answer or refuses.
            let url = self.zero_url("/connect");
            self.send("r.z.connect", "POST", url, json!({"Accept":"application/json"}), Some(json!({"name":APP_NAME})));
        }
    }

    pub(crate) fn zero_read_answer(&mut self, name: &str, answer: Result<Value, String>, status: u64) {
        if let Some(operation) = name.strip_prefix("request.") {
            // How a download or an action Orbit Zero accepted ended.
            let state = answer.as_ref().map(|v| text(v, "state").to_owned()).unwrap_or_default();
            if state == "preparing" { return; }
            self.zero_ops.retain(|o| o != operation);
            match answer {
                Ok(value) if state != "complete" => self.error = Some(text(&value["error"], "message")).filter(|m| !m.is_empty()).unwrap_or("Orbit Zero could not finish this request.").to_owned(),
                Err(e) => self.error = e,
                Ok(_) => {}
            }
            return;
        }
        let value = match answer {
            Ok(value) => value,
            Err(e) => {
                match name {
                    // The request ran out (five minutes): the next refresh asks again.
                    "approval" => self.zero_request = None,
                    "connect" => {
                        self.offline = if status == 0 { "Orbit Zero is not running on this computer (or uses another port).".into() } else { e };
                        self.notice = "Waiting for Orbit Zero. In Orbit Zero → Settings → Devices, turn on \"Allow other apps\".".into();
                    }
                    // The user disconnected this app in Orbit Zero: its token is of no use any more.
                    "status" if status == 401 => {
                        self.zero_token.clear();
                        self.save();
                        self.system = json!({});
                        self.offline = e;
                    }
                    _ => self.offline = e,
                }
                return;
            }
        };
        match name {
            "connect" => {
                self.offline.clear();
                if text(&value, "requestId").is_empty() || text(&value, "requestSecret").is_empty() {
                    self.offline = "Orbit Zero did not open a connection request.".into();
                    return;
                }
                self.zero_request = Some((text(&value, "requestId").to_owned(), text(&value, "requestSecret").to_owned()));
                self.notice = "Approve NitroLeaps in Orbit Zero: Settings → Devices → Connected apps.".into();
            }
            "approval" => match text(&value, "state") {
                "approved" if !text(&value, "token").is_empty() => {
                    self.zero_token = text(&value, "token").to_owned();
                    self.zero_request = None;
                    self.page = BROWSE.into();
                    self.save();
                    self.refresh(true);
                }
                "pending" => self.notice = "Waiting for you to approve NitroLeaps in Orbit Zero (Settings → Devices → Connected apps).".into(),
                _ => {
                    // Refused there: do not ask again until the user says so here.
                    self.zero_request = None;
                    self.zero_auto = false;
                    self.save();
                    self.error = "The connection was refused in Orbit Zero. Press Connect to Orbit Zero to ask again.".into();
                }
            },
            "status" => {
                self.system = value;
                self.offline.clear();
                self.notice = format!("Connected to Orbit Zero · PS5 {}", if self.system["ps5Connected"] == true { "connected" } else { "not connected" });
                self.zero_read("jobs", "/jobs");
                self.zero_read("destinations", "/destinations");
                if self.page == DOWNLOADS || self.force { self.zero_read("files", "/cache"); }
                for operation in self.zero_ops.clone() { self.zero_read(&format!("request.{operation}"), &format!("/requests/{operation}")); }
                // The first games for these filters; the next ones come as the user scrolls.
                let query = self.zero_query(0);
                if self.force || self.zero_loaded.as_deref() != Some(&query) { self.zero_read("catalogue", &query); }
            }
            "catalogue" => {
                let games: Vec<(String, Vec<Value>)> = list(&value["games"], &[]).iter().filter(|g| !text(g, "id").is_empty() && !list(&g["options"], &[]).is_empty()).map(|game| {
                    let mut rows = list(&game["options"], &[]).to_vec();
                    // What the list shows of a game is read from its first row.
                    for key in ["cover", "releaseDate"] { rows[0][key] = game[key].clone(); }
                    (text(game, "id").to_owned(), rows)
                }).collect();
                let offset = value["offset"].as_u64().unwrap_or(0) as usize;
                if offset == 0 {
                    // The first games for these filters: a new list.
                    self.zero_total = value["total"].as_u64().unwrap_or(0) as usize;
                    self.zero_loaded = Some(self.zero_query(0));
                    self.zero_seen = list(&value["games"], &[]).len();
                    self.groups = games;
                    self.restart_list();
                } else if offset == self.zero_seen {
                    // The next games, asked for at the end of the list.
                    self.zero_seen += list(&value["games"], &[]).len();
                    for game in games {
                        if !self.groups.iter().any(|(g, _)| *g == game.0) { self.groups.push(game); }
                    }
                    self.zero_more = false;
                } else {
                    return;
                }
                self.matches = self.groups.iter().enumerate().map(|(group, (_, rows))| Match {
                    group, options: (0..rows.len()).collect(), score: None, minutes: None,
                    size: rows.iter().filter_map(|r| r["sizeBytes"].as_f64()).fold(f64::INFINITY, f64::min),
                }).collect();
                for row in self.groups.iter().flat_map(|(_, rows)| rows) {
                    for (key, seen) in [("sourceId", &mut self.choices.sources), ("contentFormat", &mut self.choices.formats)] {
                        if !text(row, key).is_empty() { seen.insert(text(row, key).to_owned()); }
                    }
                }
            }
            "game" => {
                // The whole of one game: its description and every download option.
                let rows = list(&value["options"], &[]);
                if let Some((_, shown)) = self.groups.iter_mut().find(|(g, _)| g == text(&value, "id")).filter(|_| !rows.is_empty()) {
                    *shown = rows.to_vec();
                    for key in ["cover", "releaseDate", "description"] { shown[0][key] = value[key].clone(); }
                }
            }
            "jobs" => {
                let jobs = list(&value["jobs"], &[]).iter().map(|j| {
                    let ps5 = text(j, "route") == "ps5";
                    json!({
                        "id": j["id"], "title": j["title"], "gameId": j["gameId"], "status": j["state"], "delivery": j["delivery"],
                        "received": j["downloadedBytes"], "total": j["totalBytes"], "storageId": j["destination"]["id"],
                        "speed": if ps5 { j["bytesPerSecond"].clone() } else { j["downloadBytesPerSecond"].clone() },
                        "sent": j["transferredBytes"], "sendTotal": j["transferTotalBytes"], "sendSpeed": j["transferBytesPerSecond"],
                        "toPs5": text(&j["destination"], "type") == "ps5", "onPs5": ps5,
                        "error": text(&j["error"], "message"),
                    })
                }).collect();
                self.set_jobs(jobs);
                if value["ps5Available"] == false && !text(&value["ps5Error"], "message").is_empty() { self.offline = text(&value["ps5Error"], "message").to_owned(); }
            }
            "destinations" => self.storage = value["destinations"].clone(),
            "files" => {
                // Where Orbit Zero keeps downloads on this computer: the folder of any of them.
                if let Some(path) = list(&value["downloads"], &[]).iter().filter(|d| d["available"] == true).map(|d| text(d, "path")).find(|p| p.contains('/')) {
                    self.zero_folder = path.rsplit_once('/').map_or("", |(folder, _)| folder).to_owned();
                }
                self.zero_files = list(&value["downloads"], &[]).iter().filter(|d| d["available"] == true && d["complete"] == true && !text(d, "path").is_empty())
                    .map(|d| (text(d, "jobId").to_owned(), d["path"].clone())).collect::<serde_json::Map<String, Value>>().into();
            }
            _ => {}
        }
    }

    pub(crate) fn zero_action_answer(&mut self, name: &str, value: Value) {
        match name {
            // A download or an action on one: accepted, and finished later.
            "start" | "job" => {
                if text(&value, "state") == "preparing" && !text(&value, "requestId").is_empty() {
                    self.zero_ops.push(text(&value, "requestId").to_owned());
                } else if !text(&value["error"], "message").is_empty() {
                    self.error = text(&value["error"], "message").to_owned();
                    return;
                }
                if name == "start" {
                    self.page = DOWNLOADS.into();
                    self.detail = None;
                }
                self.refresh(false);
            }
            _ => {}
        }
    }

    /// Ask Orbit Zero to connect this app (the user approves it there), or forget its token.
    pub(crate) fn zero_connect(&mut self, connect: bool, fields: &Value) -> Result<(), String> {
        let port = match text(fields, "zero_port").trim() {
            "" => ZERO_PORT,
            typed => typed.parse::<u16>().ok().filter(|p| *p > 0).ok_or("Enter Orbit Zero's port (34179 unless you changed it)")?,
        };
        let page = if connect { self.page.clone() } else { crate::app::CONFIG.into() };
        // Nothing of another server stays; answers on their way to it are dropped.
        self.reset(Mode::Zero);
        self.zero_port = port;
        self.zero_token.clear();
        self.page = page;
        self.zero_auto = connect;
        self.save();
        if connect {
            self.notice = "Asking Orbit Zero…".into();
            self.refresh(true);
        } else {
            self.notice = "Disconnected from Orbit Zero. Remove NitroLeaps under Connected apps in Orbit Zero as well.".into();
        }
        Ok(())
    }

    /// What the user did on a page while Orbit Zero is the server.
    pub(crate) fn zero_act(&mut self, id: &str, fields: &Value) -> Result<(), String> {
        if id == "add-folder" {
            if self.zero_folder.is_empty() { return Err("Orbit Zero's download folder is not known yet".into()); }
            self.requests_push(json!({"type":"add_library_folder","path":self.zero_folder}));
            return Ok(());
        }
        if self.zero_token.is_empty() { return Err("Connect NitroLeaps to Orbit Zero in Config first".into()); }
        if id == "apply" || id == "query" || id.starts_with("filter:") || id == "reset" {
            for key in ["platform", "source", "format"] {
                if let Some(value) = fields.get(format!("filter:{key}")).and_then(Value::as_str) { self.filters[key] = json!(value); }
            }
            if let Some(val) = fields.get("filter:card_size").and_then(Value::as_str) {
                if let Ok(sz) = val.parse::<f32>() { self.card_size = sz.clamp(100.0, 320.0); }
            }
            self.filters["query"] = json!(text(fields, "query"));
            if id == "reset" { self.filters = crate::app::default_filters(); }
            self.zero_more = false;
            self.refresh(false);
        } else if id.starts_with("games:") {
            // The end of the list came into view: ask for the next games.
            if id == self.list_id() && !self.zero_more && self.zero_seen < self.zero_total && self.zero_loaded.as_deref() == Some(&self.zero_query(0)) {
                self.zero_more = true;
                let query = self.zero_query(self.zero_seen);
                self.zero_read("catalogue", &query);
            }
        } else if let Some(game) = id.strip_prefix("details:") {
            if self.groups.iter().any(|(g, _)| g == game) {
                self.detail = Some(game.to_owned());
                self.detail_release = None;
                self.detail_release_idx = None;
                self.detail_delivery = None;
                self.zero_read("game", &format!("/games/{}", quote(game)));
            }
        } else if let Some(title) = id.strip_prefix("copy:") {
            self.notice = format!("Copied \"{title}\"");
            self.zero_post("status", "/status", json!({"text":format!("Copied \"{title}\"")}));
        } else if let Some(rel) = id.strip_prefix("release:") {
            if let Ok(idx) = rel.parse::<usize>() {
                self.detail_release_idx = Some(idx);
            } else {
                self.detail_release = Some(rel.to_owned());
            }
        } else if let Some(del) = id.strip_prefix("delivery:") {
            self.detail_delivery = Some(del.to_owned());
        } else if id == "download" || id == "provider" {
            let releases = self.detail.as_ref().and_then(|d| self.groups.iter().find(|(g, _)| g == d)).map(|(_, r)| r.as_slice()).unwrap_or(&[]);
            let rel_str = text(fields, "release");
            let field_opt = Some(rel_str).filter(|r| !r.is_empty());
            let chosen_idx = field_opt
                .and_then(|id| releases.iter().position(|r| text(r, "id") == id))
                .or_else(|| self.detail_release_idx.filter(|&i| i < releases.len()))
                .or_else(|| self.detail_release.as_deref().and_then(|id| releases.iter().position(|r| text(r, "id") == id)))
                .unwrap_or_else(|| if field_opt.is_none() && self.detail_release.is_none() { 0 } else { usize::MAX });
            let release = releases.get(chosen_idx).ok_or("Select a download option")?;
            let delivery = self.detail_delivery.as_deref().or_else(|| Some(text(fields, "delivery")).filter(|d| !d.is_empty()));
            if id == "provider" {
                self.zero_post("start", "/browser", json!({"action":"start","returnToOrbit":true,"releaseId":text(release, "id"),"destination":self.zero_destination(&self.chosen_storage(fields)?)}));
            } else {
                let mut body = json!({"releaseId":text(release, "id"),"destination":self.zero_destination(&self.chosen_storage(fields)?)});
                if let Some(del) = delivery {
                    if matches!(del, "direct" | "torbox") { body["delivery"] = json!(del); }
                }
                self.zero_post("start", "/jobs", body);
            }
        } else if let Some(rest) = id.strip_prefix("job:") {
            let (action, job) = rest.split_once(':').ok_or("Unknown download action")?;
            if !job_id(job) || !self.jobs.iter().any(|j| text(j, "id") == job) { return Err("This download is gone".into()); }
            match action {
                "pause" | "resume" | "retry" => self.zero_post("job", &format!("/jobs/{job}/actions"), json!({"action":action})),
                "send" => {
                    let drive = text(fields, "send_drive");
                    if !self.locations().iter().any(|(d, _)| text(d, "id") == drive && text(d, "type") == "ps5") { return Err("Choose a PS5 drive to send to".into()); }
                    self.zero_post("job", &format!("/jobs/{job}/actions"), json!({"action":"send","destination":{"type":"ps5","id":drive}}));
                }
                "install-local" => {
                    let path = self.zero_files[job].as_str().ok_or("Orbit Zero has no finished file for this download")?.to_owned();
                    let title = self.jobs.iter().find(|j| text(j, "id") == job).map(|j| text(j, "title").to_owned()).unwrap_or_default();
                    self.requests_push(json!({"type":"install_package","path":path,"title":title}));
                }
                _ => return Err(NOT_OFFERED.into()),
            }
        } else if id == "pair" {
            return Err("Pairing is for a PS5 connected directly. Orbit Zero is connected with Connect to Orbit Zero.".into());
        } else {
            return Err(NOT_OFFERED.into());
        }
        Ok(())
    }

    /// The destination `id` as Orbit Zero names it.
    fn zero_destination(&self, id: &str) -> Value {
        if id == "computer" { json!({"type":"computer"}) } else { json!({"type":"ps5","id":id}) }
    }
}

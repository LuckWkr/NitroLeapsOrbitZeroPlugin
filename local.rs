//! Standalone mode: the plugin downloads by itself, with no Orbit app.
//!
//! The user gives it links (an https link, a magnet, an https link to a
//! `.torrent` file) or the address of a catalogue of such links (plain JSON,
//! see the README). The launcher does the work behind three requests:
//! `download` fetches a file into the download folder, `torbox` asks the
//! user's TorBox account to fetch a link or torrent and to hand out a link to
//! the result, `extract` unpacks an archive that arrived. The plugin keeps
//! the list of downloads (`jobs.json` in its state folder) and moves each one
//! from step to step as the launcher's messages come in.
//!
//! A download is one JSON object of `App::jobs`. Its `status` is one of
//! `queued` (waiting for a free slot), `torbox` (TorBox is fetching it),
//! `linking` (asking TorBox for the link), `downloading`, `extracting`,
//! `paused`, `complete`, `cancelled`, `error`. `run` counts the launcher
//! tasks started for it: a task is named `<kind>|<id>|<run>`, so a message
//! of an earlier task is told apart and dropped.

use crate::app::{App, Mode, DOWNLOADS, TERMINAL};
use crate::{list, size, text};
use serde_json::{json, Value};

/// The state file holding the downloads.
pub(crate) const JOBS: &str = "jobs.json";
/// Files downloaded to this computer at the same time.
/// Downloads that run at once unless the user chose another number (Config), and the most they can choose.
pub(crate) const DEFAULT_ACTIVE: usize = 2;
pub(crate) const MOST_ACTIVE: usize = 5;
/// Failed looks at a TorBox download before it is given up.
const MAX_POLL_FAILURES: u64 = 5;
const MAX_CATALOGUES: usize = 16;
/// The largest catalogue file read.
const CATALOGUE_LIMIT: u64 = 40 << 20;
pub(crate) const DEFAULT_CATALOGUE_URL: &str = "https://raw.githubusercontent.com/saawant12/orbit-store-ps5/main/catalogue-v8.enc";
const MAX_RELEASES: usize = 200_000;
const NEEDS_KEY: &str = "TorBox needs your API key: paste it on the Plugins page of NitroLeaps.";
const ORBIT_ONLY: &str = "This belongs to an Orbit connection; standalone downloads do not use it.";

/// Open Orbit's catalogue-v8 envelope (AES-256-GCM, purpose FEED).
/// Layout: ORBITENC, format=1, key-id=1, purpose=1, reserved=0,
/// nonce[12], ciphertext, tag[16]. The 24-byte header is authenticated AAD.
pub(crate) fn decrypt_orbit_catalogue(data: &[u8]) -> Result<Vec<u8>, String> {
    use aes_gcm::{aead::{Aead, Payload}, Aes256Gcm, KeyInit, Nonce};
    const HEADER: usize = 24;
    const OVERHEAD: usize = 40;
    const KEY: [u8; 32] = [
        0x21,0x43,0x26,0x3b,0x71,0x6b,0x06,0xec,0x56,0x5d,0x04,0x7a,0x8c,0x37,0x0d,0xa7,
        0xe5,0xd9,0x69,0x09,0x75,0x74,0x8e,0x83,0x6e,0xd9,0x2c,0x66,0x43,0x41,0xf6,0xac,
    ];
    if data.len() <= OVERHEAD || data.len() > (40 << 20) + OVERHEAD {
        return Err("Encrypted catalogue has an invalid size (maximum 40 MiB).".into());
    }
    if &data[..8] != b"ORBITENC" || data[8] != 1 || data[9] != 1 || data[10] != 1 || data[11] != 0 {
        return Err("This is not a supported Orbit catalogue-v8 envelope (expected format 1, key 1, purpose FEED).".into());
    }
    let cipher = Aes256Gcm::new_from_slice(&KEY).map_err(|_| "Could not initialise catalogue decryption".to_owned())?;
    let nonce = Nonce::from_slice(&data[12..HEADER]);
    cipher.decrypt(nonce, Payload { msg: &data[HEADER..], aad: &data[..HEADER] })
        .map_err(|_| "Catalogue decryption failed: authentication tag or key did not match".to_owned())
}

/// A catalogue the user added: a JSON list of downloads at an https address.
pub struct Catalogue {
    /// Names its requests and buttons; never reused.
    pub key: u64,
    pub url: String,
    pub name: String,
    pub releases: Vec<Value>,
    /// Why it could not be read ("" when it was).
    pub error: String,
    pub loaded: bool,
}

/// An archive the launcher's `extract` unpacks, by its name.
pub fn is_archive(name: &str) -> bool {
    let lower = name.to_lowercase();
    [".zip", ".7z", ".rar", ".tar", ".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.bz2", ".tar.zst"].iter().any(|e| lower.ends_with(e))
}

/// A package the launcher installs, by its name.
pub fn is_package(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.ends_with(".pkg") || lower.ends_with(".ffpkg")
}

/// Undo percent-encoding (`plus`: a `+` is a space, as in a query).
fn unescape(s: &str, plus: bool) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| b.get(i + 1..i + 3)).flatten().and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        match (b[i], hex) {
            (_, Some(v)) => { out.push(v); i += 2; }
            (b'+', _) if plus => out.push(b' '),
            (c, _) => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Remove `[DLPSGAME.COM]-`, `[DLPSGAME.COM]`, `DLPSGAME.COM`, or case variations from file names or titles.
pub fn strip_dlpsgame(s: &str) -> String {
    let patterns = [
        "[DLPSGAME.COM]-",
        "[DLPSGAME.COM]_",
        "[DLPSGAME.COM] ",
        "[DLPSGAME.COM]",
        "DLPSGAME.COM-",
        "DLPSGAME.COM_",
        "DLPSGAME.COM",
    ];

    let mut result = s.to_string();
    let mut modified = false;
    for pat in patterns {
        while let Some(pos) = result.to_lowercase().find(&pat.to_lowercase()) {
            result.replace_range(pos..pos + pat.len(), "");
            modified = true;
        }
    }

    if !modified {
        return s.to_string();
    }

    let mut cleaned = result.trim().to_string();
    while cleaned.starts_with(['-', '_', ' ']) {
        cleaned.remove(0);
    }
    if let Some(dot_pos) = cleaned.rfind('.') {
        if dot_pos > 0 {
            let (stem_part, ext_part) = cleaned.split_at(dot_pos);
            let trimmed_stem = stem_part.trim_end_matches(['-', '_', ' ']);
            cleaned = format!("{trimmed_stem}{ext_part}");
        }
    } else {
        cleaned = cleaned.trim_end_matches(['-', '_', ' ']).to_string();
    }

    if cleaned.is_empty() { s.to_string() } else { cleaned }
}

/// `raw` as a plain file name the launcher accepts (no folders, not hidden,
/// at most 180 bytes, its extension kept); `fallback` when nothing is left.
pub fn file_name(raw: &str, fallback: &str) -> String {
    let stripped = strip_dlpsgame(raw);
    let name: String = stripped.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c }).collect();
    let mut name = name.trim().trim_start_matches(['.', ' ']).to_owned();
    if name.len() > 180 {
        let cut = name.rfind('.').filter(|i| name.len() - i <= 12).unwrap_or(name.len());
        let (mut stem, ext) = (name[..cut].to_owned(), name[cut..].to_owned());
        while stem.len() + ext.len() > 180 { stem.pop(); }
        name = format!("{}{ext}", stem.trim_end());
    }
    if name.is_empty() { fallback.to_owned() } else { name }
}

/// The last part of the path of `url`, decoded.
fn url_file(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or("");
    let rest = path.split_once("://").map_or("", |(_, rest)| rest);
    let extracted = unescape(rest.split_once('/').map_or("", |(_, p)| p).rsplit('/').next().unwrap_or(""), false);
    strip_dlpsgame(&extracted)
}

/// Open Archive.org's item page instead of its protected file endpoint.
fn archive_item_page(link: &str) -> Option<String> {
    let url = url::Url::parse(link).ok()?;
    let host = url.host_str()?;
    if url.scheme() != "https" || !(host == "archive.org" || host.ends_with(".archive.org")) { return None; }
    let parts: Vec<_> = url.path_segments()?.collect();
    let item = match parts.as_slice() {
        ["download" | "details", item, ..] => *item,
        [disk, "items", item, ..] if disk.chars().all(|c| c.is_ascii_digit()) && !disk.is_empty() => *item,
        _ => return None,
    };
    if item.is_empty() { return None; }
    Some(format!("https://archive.org/details/{item}"))
}

/// `name` without its last extension.
fn stem(name: &str) -> &str {
    name.rfind('.').filter(|i| *i > 0 && name.len() - i <= 8).map_or(name, |i| &name[..i])
}

/// What `source` is: `web` (an https link), `magnet`, or `torrent` (an https
/// link to a `.torrent` file).
pub fn link_kind(source: &str) -> Result<&'static str, String> {
    let plain = source.len() < 4096 && !source.contains(|c: char| c.is_whitespace() || c.is_control());
    if plain && source.starts_with("magnet:?") && source.contains("xt=urn:bt") { return Ok("magnet"); }
    if plain && source.starts_with("https://") && source.len() > 11 {
        let path = source.split(['?', '#']).next().unwrap_or("");
        return Ok(if path.to_lowercase().ends_with(".torrent") { "torrent" } else { "web" });
    }
    Err("Enter an https:// link, a magnet link, or an https:// link to a .torrent file".into())
}

/// An id of letters, digits, `.`, `_` and `-` (it is part of widget ids).
fn clean_id(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric() || "._-".contains(*c)).take(80).collect()
}

/// A short name for `s` that stays the same from run to run.
fn hash(s: &str) -> String {
    format!("{:016x}", s.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3)))
}

/// The downloads of catalogue `value` (read from `url`, the user's catalogue
/// number `key`) as the rows Browse shows, and the catalogue's name.
///
/// A catalogue is a list of downloads, or an object holding one under
/// `releases` (or `items`, `games`, `catalog`). A download has a `title` and
/// an https `url` and/or a `magnet`; everything else is optional and shown as
/// it is (`cover`, `description`, `platform`, `sizeBytes`, …). Downloads with
/// the same `gameId` (else `titleId`) are options of one game.
pub fn parse_catalogue(value: &Value, key: u64, url: &str) -> (String, Vec<Value>) {
    let host = url.split_once("://").map_or(url, |(_, rest)| rest).split(['/', '?', '#']).next().unwrap_or("");
    let name: String = Some(text(value, "name").trim()).filter(|n| !n.is_empty()).unwrap_or(host).chars().filter(|c| !c.is_control() && *c != ',').take(60).collect();
    let mut seen = std::collections::BTreeSet::new();
    let mut releases = Vec::new();
    for entry in list(value, &["releases", "items", "games", "catalog"]).iter().take(MAX_RELEASES) {
        let link = Some(text(entry, "url")).filter(|u| matches!(link_kind(u), Ok("web" | "torrent")));
        let magnet = Some(text(entry, "magnet")).filter(|m| link_kind(m) == Ok("magnet"));
        if !entry.is_object() || text(entry, "title").trim().is_empty() || (link.is_none() && magnet.is_none()) { continue; }
        let mut row = entry.clone();
        let own = Some(clean_id(text(entry, "id"))).filter(|i| !i.is_empty()).unwrap_or_else(|| hash(&format!("{}{}", link.unwrap_or(""), magnet.unwrap_or(""))));
        let id = format!("c{key}-{own}");
        if !seen.insert(id.clone()) { continue; }
        let game = [text(entry, "gameId"), text(entry, "titleId")].into_iter().map(clean_id).find(|g| !g.is_empty()).unwrap_or_else(|| id.clone());
        row["url"] = json!(link.unwrap_or(""));
        row["magnet"] = json!(magnet.unwrap_or(""));
        row["id"] = json!(id);
        row["gameId"] = json!(game);
        // A list of sources is joined with commas in the filters.
        let source: String = Some(text(entry, "sourceId")).filter(|s| !s.is_empty()).unwrap_or(&name).chars().filter(|c| !c.is_control() && *c != ',').take(60).collect();
        row["sourceId"] = json!(source);
        releases.push(row);
    }
    (name, releases)
}

impl App {
    fn job_at(&self, id: &str) -> Option<usize> {
        self.jobs.iter().position(|j| text(j, "id") == id && !id.is_empty())
    }

    fn set(&mut self, i: usize, key: &str, value: Value) { self.jobs[i][key] = value; }
    fn status(&self, i: usize) -> &str { text(&self.jobs[i], "status") }
    fn run(&self, i: usize) -> u64 { self.jobs[i]["run"].as_u64().unwrap_or(0) }

    /// The name of the launcher task of `kind` (`d` download, `x` extraction,
    /// `t` torrent file) running for download `i`.
    fn task(&self, kind: &str, i: usize) -> String { format!("{kind}|{}|{}", text(&self.jobs[i], "id"), self.run(i)) }

    /// A new task starts for download `i`: messages of the ones before are dropped.
    fn next_run(&mut self, i: usize) {
        let run = self.run(i) + 1;
        self.set(i, "run", json!(run));
    }

    fn fail(&mut self, i: usize, error: String) {
        self.set(i, "status", json!("error"));
        self.set(i, "error", json!(error));
    }

    pub(crate) fn save_jobs(&mut self) {
        let jobs = Value::Array(self.jobs.clone()).to_string();
        self.requests_push(json!({"type":"write_state","name":JOBS,"text":jobs}));
    }

    /// `name`, or a name of its own when another download in the list has it:
    /// two downloads never write the same file.
    fn own_name(&self, i: usize, name: String) -> String {
        let clean = strip_dlpsgame(&name);
        let taken = self.jobs.iter().enumerate().any(|(n, j)| n != i && text(j, "filename").eq_ignore_ascii_case(&clean));
        if taken { file_name(&format!("{} {clean}", text(&self.jobs[i], "id")), &clean) } else { clean }
    }

    /// The line under the tabs.
    pub(crate) fn local_notice(&mut self) {
        let loading = self.catalogues.iter().filter(|c| !c.loaded).count();
        let catalogues = match (self.catalogues.len(), loading) {
            (0, _) => "no catalogue".to_owned(),
            (n, 0) => format!("{} games from {n} catalogue{}", self.groups.len(), if n == 1 { "" } else { "s" }),
            (_, _) => "reading the catalogue…".to_owned(),
        };
        let torbox = if self.context["torbox"] != true { "TorBox key not set" } else if self.torbox_error.is_empty() { "TorBox ready" } else { "TorBox does not answer" };
        self.notice = format!("Standalone downloads · {catalogues} · {torbox}");
    }

    /// Read what changes by itself: the TorBox downloads on their way; with
    /// `force` also the catalogues and the TorBox account.
    pub(crate) fn local_refresh(&mut self) {
        if self.force {
            let catalogues: Vec<(u64, String)> = self.catalogues.iter().map(|c| (c.key, c.url.clone())).collect();
            for (key, url) in catalogues { self.fetch_catalogue(key, url); }
            if self.context["torbox"] == true { self.torbox("r.l.me", "GET", "user/me", json!({}), None, None); }
        }
        for i in 0..self.jobs.len() {
            if self.status(i) != "torbox" || !self.jobs[i]["torboxId"].is_u64() { continue; }
            let path = if text(&self.jobs[i], "kind") == "web" { "webdl/mylist" } else { "torrents/mylist" };
            let name = format!("r.l.poll:{}", text(&self.jobs[i], "id"));
            self.torbox(&name, "GET", path, json!({"id":self.jobs[i]["torboxId"],"bypass_cache":true}), None, None);
        }
        self.local_notice();
        if !self.busy_reading() { self.refreshed(); }
    }

    /// Something only a timer shows is on its way: TorBox fetching a download.
    pub(crate) fn local_waiting(&self) -> bool {
        self.jobs.iter().any(|j| text(j, "status") == "torbox")
    }

    fn fetch_catalogue(&mut self, key: u64, url: String) {
        self.send(&format!("r.l.cat:{key}"), "GET", url, json!({"Accept":"application/octet-stream, application/json"}), None);
        self.base64_last();
        // Request a 40 MiB binary-safe response. The NitroLeaps host must support
        // response_encoding=base64 and a 40 MiB cap for this request.
        self.limit_last(CATALOGUE_LIMIT);
    }

    /// Every catalogue's downloads as the games Browse shows.
    fn local_rebuild(&mut self) {
        let all: Vec<Value> = self.catalogues.iter().flat_map(|c| c.releases.iter().cloned()).collect();
        self.set_catalog(&Value::Array(all));
        self.local_notice();
    }

    /// The answer to a catalogue read or a TorBox call (`name` without `r.l.` or `a.l.`).
    pub(crate) fn local_answer(&mut self, name: &str, answer: Result<Value, String>) {
        let (what, rest) = name.split_once(':').unwrap_or((name, ""));
        if what == "cat" {
            let Some(catalogue) = self.catalogues.iter_mut().find(|c| c.key.to_string() == rest) else { return };
            match answer {
                Ok(value) => {
                    let (name, releases) = parse_catalogue(&value, catalogue.key, &catalogue.url);
                    catalogue.error = if releases.is_empty() { "No download found in this catalogue (the README describes its format).".into() } else { String::new() };
                    catalogue.name = name;
                    catalogue.releases = releases;
                }
                Err(e) => catalogue.error = e,
            }
            catalogue.loaded = true;
            self.local_rebuild();
            return;
        }
        // TorBox says in the answer itself whether the call worked.
        let answer = answer.and_then(|v| if v["success"] == false {
            Err([text(&v, "detail"), text(&v, "error")].into_iter().find(|e| !e.is_empty()).unwrap_or("TorBox refused the request").to_owned())
        } else { Ok(v) });
        match what {
            "me" => {
                self.torbox_error = answer.err().unwrap_or_default();
                self.local_notice();
            }
            "create" => {
                let Some(i) = self.job_at(rest) else { return };
                let id = answer.as_ref().ok().and_then(|v| ["torrent_id", "webdownload_id", "id"].iter().map(|k| &v["data"][*k]).find(|x| x.is_u64()).cloned());
                match (id, answer) {
                    (Some(id), _) => {
                        self.set(i, "torboxId", id);
                        self.set(i, "pollFails", json!(0));
                    }
                    (None, Ok(_)) if self.status(i) == "torbox" => self.fail(i, "TorBox took the request but named no download; look at your TorBox account.".into()),
                    (None, Err(e)) if self.status(i) == "torbox" => self.fail(i, format!("TorBox: {e}")),
                    _ => {}
                }
                self.save_jobs();
                self.refresh(false);
            }
            "poll" => {
                let Some(i) = self.job_at(rest) else { return };
                if self.status(i) != "torbox" { return; }
                let wanted = self.jobs[i]["torboxId"].clone();
                let item = answer.and_then(|v| {
                    let data = &v["data"];
                    let found = if data.is_array() { list(data, &[]).iter().find(|d| d["id"] == wanted).cloned() } else { Some(data.clone()) };
                    found.filter(Value::is_object).ok_or_else(|| "this download is no longer in your TorBox account".to_owned())
                });
                match item {
                    Err(e) => {
                        let fails = self.jobs[i]["pollFails"].as_u64().unwrap_or(0) + 1;
                        self.set(i, "pollFails", json!(fails));
                        if fails >= MAX_POLL_FAILURES {
                            // A retry asks TorBox for the download anew.
                            self.fail(i, format!("TorBox: {e}"));
                            self.set(i, "lost", json!(true));
                            self.save_jobs();
                        }
                    }
                    Ok(item) => self.torbox_progress(i, &item),
                }
            }
            "link" => {
                let Some((id, run)) = rest.split_once(':') else { return };
                let Some(i) = self.job_at(id) else { return };
                if self.status(i) != "linking" || self.run(i).to_string() != run { return; }
                match answer {
                    Ok(v) if text(&v, "data").starts_with("https://") => self.start_download(i, text(&v, "data").to_owned()),
                    Ok(_) => self.fail(i, "TorBox gave no download link.".into()),
                    Err(e) => self.fail(i, format!("TorBox: {e}")),
                }
                self.save_jobs();
                self.pump();
            }
            _ => {}
        }
    }

    /// How TorBox's download `item` of download `i` stands; once TorBox has
    /// it all, the download waits for a slot to come to this computer.
    fn torbox_progress(&mut self, i: usize, item: &Value) {
        let size = item["size"].as_f64().unwrap_or(0.0);
        self.set(i, "pollFails", json!(0));
        self.set(i, "total", json!(size));
        self.set(i, "received", json!(item["progress"].as_f64().unwrap_or(0.0).clamp(0.0, 1.0) * size));
        self.set(i, "speed", json!(item["download_speed"].as_f64().unwrap_or(0.0)));
        self.set(i, "phase", json!(text(item, "download_state")));
        let files = list(&item["files"], &[]);
        if item["download_finished"] != true || files.is_empty() { return; }
        let id = text(&self.jobs[i], "id").to_owned();
        let name = if let [file] = files {
            self.set(i, "fileId", file["id"].clone());
            self.set(i, "zip", json!(false));
            self.set(i, "total", json!(file["size"].as_f64().unwrap_or(size)));
            let short = Some(text(file, "short_name")).filter(|n| !n.is_empty()).unwrap_or_else(|| text(file, "name").rsplit('/').next().unwrap_or(""));
            file_name(short, &format!("{id}.bin"))
        } else {
            // Several files: TorBox hands them out as one zip, unpacked here.
            self.set(i, "zip", json!(true));
            file_name(&format!("{}.zip", stem(&file_name(text(item, "name"), &id))), &format!("{id}.zip"))
        };
        let name = self.own_name(i, name);
        self.set(i, "filename", json!(name));
        self.set(i, "received", json!(0));
        self.set(i, "speed", json!(0));
        self.set(i, "phase", json!(""));
        self.set(i, "ready", json!(true));
        self.set(i, "status", json!("queued"));
        self.save_jobs();
        self.pump();
    }

    /// Hand download `i` to TorBox: a link, a magnet, or a `.torrent` file
    /// that is fetched into the download folder first.
    fn torbox_create(&mut self, i: usize) {
        if self.context["torbox"] != true { return self.fail(i, NEEDS_KEY.into()); }
        self.set(i, "status", json!("torbox"));
        self.set(i, "phase", json!(""));
        let (id, source) = (text(&self.jobs[i], "id").to_owned(), text(&self.jobs[i], "source").to_owned());
        let name = format!("a.l.create:{id}");
        match text(&self.jobs[i], "kind") {
            "web" => self.torbox(&name, "POST", "webdl/createwebdownload", json!({}), Some(json!({"link":source})), None),
            "magnet" => self.torbox(&name, "POST", "torrents/createtorrent", json!({}), Some(json!({"magnet":source})), None),
            _ if text(&self.jobs[i], "torrentFile").is_empty() => {
                self.next_run(i);
                let task = self.task("t", i);
                self.requests_push(json!({"type":"download","task":task,"url":source,"file":format!("{id}.torrent")}));
            }
            _ => {
                let file = text(&self.jobs[i], "torrentFile").to_owned();
                self.torbox(&name, "POST", "torrents/createtorrent", json!({}), Some(json!({})), Some(file));
            }
        }
    }

    /// The host page a download's link came from, with the window's title:
    /// the one kept with the download, else the game's in the catalogue.
    pub(crate) fn job_page(&self, job: &Value) -> Option<(String, String)> {
        if text(job, "page").starts_with("https://") {
            return Some((archive_item_page(text(job, "page")).unwrap_or_else(|| text(job, "page").to_owned()), or(text(job, "pageTitle"), text(job, "title")).to_owned()));
        }
        if let Some(page) = archive_item_page(text(job, "source")) {
            return Some((page, format!("Archive.org: {}", text(job, "title"))));
        }
        let releases = &self.groups.iter().find(|(g, _)| g == text(job, "gameId") && !g.is_empty())?.1;
        if let Some(release) = releases.iter().find(|r| text(r, "url") == text(job, "source") && link_kind(text(r, "url")) == Ok("web")) {
            return Some((text(release, "url").to_owned(), format!("{}: {}", or_host(release), text(release, "title"))));
        }
        // A game has several downloads, on several hosts: the page is the one of
        // this file, on the host the link was on. Another file would be continued onto this one.
        let name = text(job, "filename").to_lowercase();
        let pages: Vec<&Value> = releases.iter()
            .filter(|r| text(r, "url").starts_with("https://") && crate::view::is_browser_provider(r) && !name.is_empty() && text(r, "filename").to_lowercase() == name).collect();
        let site = site_of(text(job, "source"));
        let release = pages.iter().find(|r| !site.is_empty() && site_of(text(r, "url")) == site).or(if pages.len() == 1 { pages.first() } else { None })?;
        Some((text(release, "url").to_owned(), format!("{}: {}", or_host(release), text(release, "title"))))
    }

    /// Whether a download that stopped can get a new link from its host page.
    pub(crate) fn can_refresh_link(&self, job: &Value) -> bool {
        self.context["download_page"] == true && matches!(text(job, "status"), "paused" | "cancelled" | "error")
            && text(job, "delivery") != "torbox" && text(job, "path").is_empty()
    }

    /// Delete download `i`'s file from its folder, and what came of one that
    /// did not end; false where the launcher cannot or no file is named.
    fn delete_file(&mut self, i: usize) -> bool {
        let job = &self.jobs[i];
        if self.context["delete"] != true || text(job, "filename").is_empty() { return false; }
        let mut request = json!({"type":"delete","file":text(job, "filename")});
        if !text(job, "dir").is_empty() { request["dir"] = json!(text(job, "dir")); }
        self.requests_push(request);
        true
    }

    /// Ask TorBox for the link to what it fetched for download `i`.
    fn request_link(&mut self, i: usize) {
        self.next_run(i);
        self.set(i, "status", json!("linking"));
        let web = text(&self.jobs[i], "kind") == "web";
        let mut query = json!({ if web { "web_id" } else { "torrent_id" }: self.jobs[i]["torboxId"] });
        if self.jobs[i]["zip"] == true { query["zip_link"] = json!(true); } else { query["file_id"] = self.jobs[i]["fileId"].clone(); }
        let name = format!("a.l.link:{}:{}", text(&self.jobs[i], "id"), self.run(i));
        self.torbox(&name, "GET", if web { "webdl/requestdl" } else { "torrents/requestdl" }, query, None, None);
    }

    /// Fetch `url` into the download folder as download `i`'s file; a part
    /// of it already there is kept and continued.
    fn start_download(&mut self, i: usize, url: String) {
        self.next_run(i);
        self.set(i, "status", json!("downloading"));
        let task = self.task("d", i);
        let mut request = json!({"type":"download","task":task,"url":url,"file":text(&self.jobs[i], "filename")});
        // The folder in use now is this download's until it ends, an unpacked archive included.
        let dir = self.download_dir();
        let chosen = dir != text(&self.context, "download_dir");
        if chosen { request["dir"] = json!(dir); }
        self.set(i, "dir", json!(if chosen { dir } else { String::new() }));
        self.requests_push(request);
    }

    /// Download `i`'s file is here: unpack it if it is an archive.
    fn finish_file(&mut self, i: usize) {
        let path = text(&self.jobs[i], "path").to_owned();
        if !is_archive(&path) {
            self.set(i, "status", json!("complete"));
            self.set(i, "output", json!(path));
            return;
        }
        self.next_run(i);
        self.set(i, "status", json!("extracting"));
        self.set(i, "extracted", json!(0));
        self.set(i, "extractTotal", Value::Null);
        // The folder must be new: the download's id makes its name one of its own.
        let job = &self.jobs[i];
        let mut name = file_name(Some(text(job, "title")).filter(|t| !t.is_empty()).unwrap_or_else(|| stem(text(job, "filename"))), "Download");
        while name.len() > 150 { name.pop(); }
        let mut request = json!({"type":"extract","task":self.task("x", i),"path":path,"folder":format!("{} ({})", name.trim_end(), text(job, "id"))});
        let mut password: String = text(job, "password").chars().filter(|c| !c.is_control()).collect();
        while password.len() > 256 { password.pop(); }
        if !password.is_empty() { request["password"] = json!(password); }
        if !text(job, "dir").is_empty() { request["dir"] = json!(text(job, "dir")); }
        self.requests_push(request);
    }

    /// Start download `i` at the step it is at: unpack what is here, wait
    /// for TorBox, or wait for a slot.
    fn restart(&mut self, i: usize) {
        self.set(i, "error", json!(""));
        if self.jobs[i]["lost"] == true {
            for key in ["torboxId", "lost", "ready"] { self.set(i, key, Value::Null); }
        }
        if !text(&self.jobs[i], "path").is_empty() {
            self.finish_file(i);
        } else if text(&self.jobs[i], "delivery") == "torbox" && self.jobs[i]["ready"] != true {
            if self.jobs[i]["torboxId"].is_u64() { self.set(i, "status", json!("torbox")); } else { self.torbox_create(i); }
        } else {
            self.set(i, "status", json!("queued"));
        }
    }

    /// Start waiting downloads while slots are free.
    pub(crate) fn pump(&mut self) {
        let mut started = false;
        loop {
            let active = self.jobs.iter().filter(|j| matches!(text(j, "status"), "downloading" | "linking")).count();
            if active >= self.max_active.clamp(1, MOST_ACTIVE) { break; }
            let Some(i) = self.jobs.iter().position(|j| text(j, "status") == "queued") else { break };
            started = true;
            if text(&self.jobs[i], "delivery") == "torbox" {
                self.request_link(i);
            } else {
                let url = text(&self.jobs[i], "source").to_owned();
                self.start_download(i, url);
            }
        }
        if started { self.save_jobs(); }
    }

    /// A `download` or `extract` message; false when it changes nothing.
    /// A download page closed: with a file's link, that file is queued and
    /// Downloads shows it; without one nothing is queued.
    pub(crate) fn local_page(&mut self, message: &Value) -> bool {
        if self.mode != Mode::Local || !self.page_wait.as_ref().is_some_and(|(task, _)| task == text(message, "task")) { return false; }
        let (_, release) = self.page_wait.take().unwrap();
        let url = text(message, "url");
        // The page was opened again for a download in the list: only its link changes.
        let refreshed = text(&release, "refreshJob");
        if !refreshed.is_empty() {
            let Some(i) = self.job_at(refreshed).filter(|&i| matches!(self.status(i), "paused" | "cancelled" | "error")) else { return true };
            if message["ok"] != true || link_kind(url) != Ok("web") {
                let why = text(message, "error");
                self.error = if why.is_empty() || why == "cancelled" { String::new() } else { format!("The download page: {why}") };
                self.requests_push(json!({"type":"status","text":"No download was started on the page: the link was not changed."}));
                return true;
            }
            // An item page can list several files; never resume a different file into this one.
            if archive_item_page(text(&release, "page")).is_some() {
                let expected = url_file(text(&self.jobs[i], "source"));
                let captured = if text(message, "file").is_empty() { url_file(url) } else { text(message, "file").to_owned() };
                if expected.is_empty() || captured != expected {
                    self.error = format!("Choose the original file ({}) on the Archive.org page. The download link was not changed.", text(&self.jobs[i], "filename"));
                    return true;
                }
            }
            // The file's name stays, so what was downloaded is continued.
            self.error.clear();
            self.set(i, "source", json!(url));
            self.set(i, "page", release["page"].clone());
            self.set(i, "pageTitle", release["pageTitle"].clone());
            self.restart(i);
            self.save_jobs();
            self.pump();
            self.refresh(false);
            self.page = DOWNLOADS.into();
            return true;
        }
        if message["ok"] != true || link_kind(url) != Ok("web") {
            let why = text(message, "error");
            self.error = if why.is_empty() || why == "cancelled" { String::new() } else { format!("The download page: {why}") };
            self.requests_push(json!({"type":"status","text":"No download was started on the page: nothing was queued."}));
            return true;
        }
        match self.add_job(text(&release, "title"), text(&release, "gameId"), url, "direct", text(&release, "password"), text(message, "file")) {
            Ok(()) => {
                // The page is kept with the download: its link can be asked for again.
                let i = self.jobs.len() - 1;
                self.set(i, "page", release["url"].clone());
                self.set(i, "pageTitle", json!(format!("{}: {}", or_host(&release), text(&release, "title"))));
                self.save_jobs();
                self.error.clear();
                self.page = DOWNLOADS.into();
                self.download_group = "All".into();
                self.detail = None;
            }
            Err(e) => self.error = e,
        }
        true
    }

    pub(crate) fn local_task(&mut self, message: &Value) -> bool {
        if self.mode != Mode::Local { return false; }
        let mut parts = text(message, "task").splitn(3, '|');
        let (Some(kind), Some(id), Some(run)) = (parts.next(), parts.next(), parts.next()) else { return false };
        let Some(i) = self.job_at(id) else { return false };
        let (expected, sender) = match kind { "d" => ("downloading", "download"), "x" => ("extracting", "extract"), "t" => ("torbox", "download"), _ => return false };
        if self.run(i).to_string() != run || self.status(i) != expected || text(message, "type") != sender { return false; }
        match text(message, "state") {
            "progress" => {
                match kind {
                    "x" => {
                        let written = message["written"].as_f64().unwrap_or(0.0);
                        self.set(i, "extracted", json!(written));
                        if let Some(total) = message["total"].as_f64().filter(|t| t.is_finite() && *t > 0.0) {
                            self.set(i, "extractTotal", json!(total));
                        }
                        let extract_total = self.jobs[i]["extractTotal"].as_f64().unwrap_or(0.0);
                        let title = text(&self.jobs[i], "title");
                        let status_text = if extract_total > 0.0 && written <= extract_total {
                            let pct = ((written / extract_total) * 100.0).min(99.0);
                            format!("Unpacking \"{title}\": {} / {} · {:.0}% · {} remaining", size(written), size(extract_total), pct, size((extract_total - written).max(0.0)))
                        } else if written > 0.0 {
                            format!("Unpacking \"{title}\": {} unpacked", size(written))
                        } else {
                            format!("Unpacking \"{title}\"…")
                        };
                        self.requests_push(json!({"type":"status","text":status_text}));
                    }
                    "d" => {
                        self.set(i, "received", json!(message["received"].as_f64().unwrap_or(0.0)));
                        if let Some(total) = message["total"].as_f64().filter(|t| *t > 0.0) { self.set(i, "total", json!(total)); }
                    }
                    _ => {}
                }
                return true;
            }
            "done" => match kind {
                "d" => {
                    let received = message["received"].as_f64().unwrap_or(0.0);
                    let total = message["total"].as_f64().unwrap_or(received);
                    if received <= 0.0 && total <= 0.0 {
                        self.fail(i, "Download failed: 0 bytes received or link invalid.".to_owned());
                    } else {
                        self.set(i, "received", json!(received));
                        self.set(i, "total", json!(total));
                        self.set(i, "path", message["path"].clone());
                        self.finish_file(i);
                    }
                }
                "x" => {
                    self.set(i, "output", message["path"].clone());
                    self.set(i, "extracted", json!(message["written"].as_f64().unwrap_or(0.0)));
                    self.set(i, "files", json!(message["files"].as_u64().unwrap_or(0)));
                    self.set(i, "askPassword", json!(false));
                    self.set(i, "status", json!("complete"));
                    let title = text(&self.jobs[i], "title");
                    self.requests_push(json!({"type":"status","text":format!("Finished unpacking \"{title}\"")}));
                    // The game is out: its archive only takes room.
                    if self.delete_file(i) { self.set(i, "archiveDeleted", json!(true)); }
                }
                _ => {
                    self.set(i, "torrentFile", message["path"].clone());
                    self.torbox_create(i);
                }
            },
            "failed" => {
                let raw_err = text(message, "error");
                let error = raw_err.to_lowercase();
                let password_error = ["password", "passphrase", "encrypted", "encryption", "wrong password"].iter().any(|word| error.contains(word));
                if kind == "x" && text(&self.jobs[i], "path").to_lowercase().ends_with(".rar") && password_error {
                    let mut tried: Vec<String> = list(&self.jobs[i]["rarPasswordsTried"], &[]).iter().filter_map(Value::as_str).map(str::to_owned).collect();
                    let current = text(&self.jobs[i], "password").to_owned();
                    if !current.is_empty() && !tried.contains(&current) { tried.push(current); }
                    if let Some(password) = self.rar_passwords.iter().find(|p| !tried.contains(p)).cloned() {
                        tried.push(password.clone());
                        self.set(i, "rarPasswordsTried", json!(tried));
                        self.set(i, "password", json!(password));
                        self.set(i, "askPassword", json!(false));
                        self.restart(i);
                        self.save_jobs();
                        return true;
                    }
                }
                let err_msg = if kind == "x" {
                    format_extraction_error(raw_err)
                } else if raw_err.is_empty() {
                    "The launcher could not finish this.".to_owned()
                } else {
                    raw_err.to_owned()
                };
                self.fail(i, err_msg);
                if kind == "x" { self.set(i, "askPassword", json!(password_error)); }
            }
            "cancelled" => self.set(i, "status", json!("cancelled")),
            _ => return false,
        }
        self.save_jobs();
        self.pump();
        true
    }

    /// Leaving standalone mode: what runs is stopped and waits as paused.
    pub(crate) fn local_suspend(&mut self) {
        for i in 0..self.jobs.len() {
            let kind = match self.status(i) {
                "downloading" => "d",
                "extracting" => "x",
                "torbox" if !self.jobs[i]["torboxId"].is_u64() => "t",
                "linking" | "queued" => "",
                _ => continue,
            };
            if !kind.is_empty() {
                let task = self.task(kind, i);
                self.requests_push(json!({"type":"cancel","task":task}));
            }
            self.set(i, "status", json!("paused"));
        }
        self.save_jobs();
    }

    /// The saved downloads arrive (at start, or coming back to standalone
    /// mode): what was running when the launcher closed goes on.
    pub(crate) fn local_load(&mut self, saved: &str) {
        let mut jobs: Vec<Value> = serde_json::from_str::<Value>(saved).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default();
        jobs.retain(|j| j.is_object() && !text(j, "id").is_empty() && self.job_at(text(j, "id")).is_none());
        let added = jobs.len();
        jobs.append(&mut self.jobs);
        self.jobs = jobs;
        for i in 0..added {
            let running = matches!(self.status(i), "downloading" | "linking" | "extracting" | "queued") || (self.status(i) == "torbox" && !self.jobs[i]["torboxId"].is_u64());
            if !running { continue; }
            // A task of a plugin that was restarted may still run in the launcher.
            for kind in ["d", "x", "t"] {
                let task = self.task(kind, i);
                self.requests_push(json!({"type":"cancel","task":task}));
            }
            self.restart(i);
        }
        if added > 0 { self.save_jobs(); }
        self.pump();
        self.refresh(false);
    }

    /// Download `source` (a link, a magnet, a link to a `.torrent`) `delivery`
    /// (`direct` or `torbox`).
    /// Queue `source`; `name` is the file's name when it is known (else the link's own).
    fn add_job(&mut self, title: &str, game: &str, source: &str, delivery: &str, password: &str, name: &str) -> Result<(), String> {
        let kind = link_kind(source)?;
        let delivery = if kind == "web" && delivery != "torbox" { "direct" } else { "torbox" };
        if delivery == "torbox" && self.context["torbox"] != true { return Err(NEEDS_KEY.into()); }
        if self.jobs.iter().any(|j| text(j, "source") == source && !matches!(text(j, "status"), "cancelled" | "error")) {
            return Err("This download is already in the list".into());
        }
        self.counter += 1;
        let id = format!("l{}", self.counter);
        let file = if name.trim().is_empty() { url_file(source) } else { name.to_owned() };
        // A torrent's file name is known once TorBox has read it.
        let (filename, named) = match kind {
            "web" => (file_name(&file, &format!("{id}.bin")), stem(&file).to_owned()),
            "torrent" => (String::new(), stem(&file).to_owned()),
            _ => (String::new(), source.split(['?', '&']).find_map(|p| p.strip_prefix("dn=")).map(|n| unescape(n, true)).unwrap_or_default()),
        };
        let title_clean = strip_dlpsgame(title);
        let named_clean = strip_dlpsgame(&named);
        let title: String = Some(title_clean.trim()).filter(|t| !t.is_empty()).or(Some(named_clean.trim()).filter(|t| !t.is_empty())).unwrap_or("Download").chars().filter(|c| !c.is_control()).take(120).collect();
        let initial_total = self.groups.iter()
            .find(|(g, _)| g == game && !g.is_empty())
            .and_then(|(_, releases)| releases.iter().find_map(|r| r["sizeBytes"].as_f64()).filter(|s| *s > 0.0))
            .unwrap_or(0.0);
        self.jobs.push(json!({"id":id,"title":title,"gameId":game,"source":source,"kind":kind,"delivery":delivery,"filename":"","password":password,
            "status":"queued","run":0,"received":0,"total":initial_total,"error":""}));
        let i = self.jobs.len() - 1;
        let filename = self.own_name(i, filename);
        self.set(i, "filename", json!(filename));
        self.restart(i);
        self.save();
        self.save_jobs();
        self.pump();
        self.refresh(false);
        Ok(())
    }

    /// Use standalone mode from now on.
    pub(crate) fn local_connect(&mut self) -> Result<(), String> {
        if self.mode != Mode::Local {
            self.reset(Mode::Local);
            self.page = if self.catalogues.is_empty() { DOWNLOADS.into() } else { crate::app::BROWSE.into() };
            self.save();
            self.requests_push(json!({"type":"read_state","name":JOBS}));
            self.refresh(true);
        }
        Ok(())
    }

    /// What the user did on a page in standalone mode; false when it is
    /// something every mode does the same way.
    pub(crate) fn local_act(&mut self, id: &str, fields: &Value) -> Result<bool, String> {
        if let Some(game) = id.strip_prefix("favorite:") {
            if !self.groups.iter().any(|(g, _)| g == game) { return Err("This game is gone".into()); }
            match self.favorites.iter().position(|f| f == game) {
                Some(at) => { self.favorites.remove(at); }
                None => self.favorites.push(game.to_owned()),
            }
            self.save();
            self.refilter();
        } else if id == "save-filter" {
            let name: String = text(fields, &self.used("preset_name")).trim().chars().take(40).collect();
            if name.is_empty() { return Err("Name the saved filters".into()); }
            self.counter += 1;
            self.saved.push(json!({"id":format!("p{}", self.counter),"page":"games","name":name,"filters":self.filters}));
            self.clear_used();
            self.save();
        } else if let Some(preset) = id.strip_prefix("delete-preset:") {
            self.saved.retain(|p| text(p, "id") != preset);
            self.save();
        } else if let Some(title) = id.strip_prefix("copy:") {
            self.notice = format!("Copied \"{title}\"");
            self.requests_push(json!({"type":"status","text":format!("Copied \"{title}\"")}));
            return Ok(true);
        } else if let Some(rel) = id.strip_prefix("release:") {
            if let Ok(idx) = rel.parse::<usize>() {
                self.detail_release_idx = Some(idx);
            } else {
                self.detail_release = Some(rel.to_owned());
            }
            return Ok(true);
        } else if let Some(del) = id.strip_prefix("delivery:") {
            self.detail_delivery = Some(del.to_owned());
            return Ok(true);
        } else if id == "download" || id == "provider" {
            if id == "provider" && self.detail.is_none() { return Err(ORBIT_ONLY.into()); }
            let releases = self.detail.as_ref().and_then(|d| self.groups.iter().find(|(g, _)| g == d)).map(|(_, r)| r.as_slice()).unwrap_or(&[]);
            let rel_str = text(fields, "release");
            let field_opt = Some(rel_str).filter(|r| !r.is_empty());
            let chosen_idx = field_opt
                .and_then(|id| releases.iter().position(|r| text(r, "id") == id))
                .or_else(|| self.detail_release_idx.filter(|&i| i < releases.len()))
                .or_else(|| self.detail_release.as_deref().and_then(|id| releases.iter().position(|r| text(r, "id") == id)))
                .unwrap_or_else(|| if field_opt.is_none() && self.detail_release.is_none() { 0 } else { usize::MAX });
            let release = releases.get(chosen_idx).ok_or("Select a download option")?.clone();
            let delivery = Some(text(fields, "delivery")).filter(|d| !d.is_empty()).unwrap_or(if self.always_torbox { "torbox" } else { "direct" }).to_owned();
            let (link, magnet) = (text(&release, "url"), text(&release, "magnet"));
            // A host that hands the file out on its own page after a
            // verification: fetched directly, the page itself would be saved
            // as the game. It opens in the user's browser instead.
            if delivery != "torbox" && link.starts_with("https://") && (id == "provider" || crate::view::is_browser_provider(&release)) {
                let host = or_host(&release).to_owned();
                if self.context["download_page"] == true {
                    // The launcher shows the page and says which file it starts
                    // to download; only that is queued (`local_page`).
                    if let Some((task, _)) = self.page_wait.take() { self.requests_push(json!({"type":"cancel","task":task})); }
                    self.counter += 1;
                    let task = format!("page|{}", self.counter);
                    self.requests_push(json!({"type":"download_page","task":task,"url":link,"title":format!("{host}: {}", text(&release, "title"))}));
                    self.page_wait = Some((task, release));
                } else {
                    self.requests_push(json!({"type":"open","target":link}));
                    self.requests_push(json!({"type":"status","text":format!("{host} opened in your browser.")}));
                }
                return Ok(true);
            }
            if id == "provider" { return Err(ORBIT_ONLY.into()); }
            // A magnet goes through TorBox whatever was chosen; a link goes the chosen way.
            let source = if link.is_empty() || (delivery == "torbox" && !magnet.is_empty()) { magnet } else { link };
            self.add_job(text(&release, "title"), text(&release, "gameId"), source, &delivery, text(&release, "password"), "")?;
            if delivery != "torbox" && link_kind(link) == Ok("web") {
                let i = self.jobs.len() - 1;
                self.set(i, "page", json!(link));
                self.set(i, "pageTitle", json!(format!("{}: {}", or_host(&release), text(&release, "title"))));
                self.save_jobs();
            }
            self.page = DOWNLOADS.into();
            self.download_group = "All".into();
            self.detail = None;
        } else if id == "add-link" {
            let link = text(fields, &self.used("download_link")).trim().to_owned();
            let title = text(fields, &self.used("link_title")).to_owned();
            let delivery = Some(text(fields, "delivery")).filter(|d| !d.is_empty()).unwrap_or(if self.always_torbox { "torbox" } else { "direct" }).to_owned();
            self.add_job(&title, "", &link, &delivery, "", "")?;
            self.download_group = "All".into();
            self.clear_used();
        } else if id == "catalogue-add" {
            let url = text(fields, &self.used("catalogue_url")).trim().to_owned();
            if link_kind(&url) != Ok("web") || url.len() > 2048 { return Err("Enter the https:// address of a catalogue (a JSON file)".into()); }
            if self.catalogues.iter().any(|c| c.url == url) { return Err("This catalogue is in the list already".into()); }
            if self.catalogues.len() >= MAX_CATALOGUES { return Err(format!("At most {MAX_CATALOGUES} catalogues")); }
            self.counter += 1;
            let key = self.counter;
            self.catalogues.push(Catalogue { key, url: url.clone(), name: String::new(), releases: vec![], error: String::new(), loaded: false });
            self.clear_used();
            self.save();
            self.fetch_catalogue(key, url);
            self.local_notice();
        } else if let Some(key) = id.strip_prefix("catalogue-remove:") {
            self.catalogues.retain(|c| c.key.to_string() != key);
            self.save();
            self.local_rebuild();
        } else if id == "download_folder" {
            let folder = text(fields, "download_folder");
            if !self.library_folders().iter().any(|f| f == folder) { return Err("This folder is no longer in your NitroLeaps library".into()); }
            self.download_folder = folder.to_owned();
            self.folder_wanted.clear();
            self.save();
        } else if id == "folder-use" {
            let path = text(fields, &self.used("folder_path")).trim().to_owned();
            let full = path.starts_with('/') || path.as_bytes().get(1..3).is_some_and(|b| b[0] == b':' && (b[1] == b'\\' || b[1] == b'/'));
            if !full || path.split(['/', '\\']).any(|part| part == "..") || path.chars().any(char::is_control) { return Err("Give the folder's full path, such as /Volumes/Games/PS5".into()); }
            let wanted = crate::normalize_path(&path);
            match self.library_folders().into_iter().find(|f| crate::normalize_path(f) == wanted) {
                Some(folder) => {
                    self.download_folder = folder;
                    self.folder_wanted.clear();
                    self.save();
                }
                None => {
                    // The launcher asks the user; the folder is used once it is in the library.
                    self.requests_push(json!({"type":"add_library_folder","path":path}));
                    self.folder_wanted = path;
                }
            }
            self.clear_used();
        } else if let Some(way) = id.strip_prefix("slots:") {
            // Fewer: running downloads go on, waiting ones wait for a slot.
            self.max_active = match way { "+" => self.max_active + 1, "-" => self.max_active.saturating_sub(1), _ => return Err("Unknown action".into()) }.clamp(1, MOST_ACTIVE);
            self.save();
            self.pump();
        } else if id == "torbox-pref" {
            self.always_torbox = fields["always_torbox"] == true;
            self.save();
        } else if let Some(rest) = id.strip_prefix("job:") {
            let (action, job) = rest.split_once(':').ok_or("Unknown download action")?;
            let i = self.job_at(job).ok_or("This download is gone")?;
            self.job_act(action, i, fields)?;
        } else if matches!(id, "provider" | "cancel-browser" | "confirm" | "sources-save" | "pair" | "map" | "unmap" | "add-folder") || id.starts_with("account:") {
            return Err(ORBIT_ONLY.into());
        } else {
            return Ok(false);
        }
        Ok(true)
    }

    fn job_act(&mut self, action: &str, i: usize, fields: &Value) -> Result<(), String> {
        let status = self.status(i).to_owned();
        let cancel = |app: &mut App, kind: &str| {
            let task = app.task(kind, i);
            app.requests_push(json!({"type":"cancel","task":task}));
        };
        match action {
            "pause" => {
                match status.as_str() {
                    "downloading" => cancel(self, "d"),
                    "torbox" if !self.jobs[i]["torboxId"].is_u64() => cancel(self, "t"),
                    "queued" | "linking" | "torbox" => {}
                    _ => return Err("This download cannot be paused now".into()),
                }
                self.set(i, "status", json!("paused"));
            }
            "resume" | "retry" => {
                if !matches!(status.as_str(), "paused" | "cancelled" | "error") { return Err("This download is running".into()); }
                self.set(i, "error", json!(""));
                self.set(i, "extracted", json!(0));
                if action == "retry" {
                    if is_archive(text(&self.jobs[i], "path")) {
                        self.set(i, "rarPasswordsTried", json!([]));
                        let password = if self.jobs[i]["askPassword"] == true { self.rar_passwords.first().cloned().unwrap_or_default() } else { String::new() };
                        self.set(i, "password", json!(password));
                        self.set(i, "askPassword", json!(false));
                    }
                }
                self.restart(i);
            }
            "refresh-link" => {
                if !self.can_refresh_link(&self.jobs[i]) { return Err("This download has no page to get a new link from".into()); }
                let (url, title) = match self.job_page(&self.jobs[i]) {
                    Some(page) => page,
                    None => {
                        let url = text(fields, &format!("refresh-page:{}", text(&self.jobs[i], "id"))).trim();
                        if link_kind(url) != Ok("web") { return Err("Enter the original HTTPS download page for this file, then press Refresh link".into()); }
                        (url.to_owned(), text(&self.jobs[i], "title").to_owned())
                    }
                };
                let url = archive_item_page(&url).unwrap_or(url);
                let title = format!("{title} — {}", text(&self.jobs[i], "filename"));
                if let Some((task, _)) = self.page_wait.take() { self.requests_push(json!({"type":"cancel","task":task})); }
                self.counter += 1;
                let task = format!("page|{}", self.counter);
                self.requests_push(json!({"type":"download_page","task":task,"url":url,"title":title}));
                self.requests_push(json!({"type":"status","text":"Start the download on the page: its new link is used for this download."}));
                self.page_wait = Some((task, json!({"refreshJob":text(&self.jobs[i], "id"),"page":url,"pageTitle":title})));
                return Ok(());
            }
            "archive-password" => {
                if status != "error" || text(&self.jobs[i], "path").is_empty() { return Err("This download has no archive waiting for a password".into()); }
                let password = text(fields, &self.secret("archive_password")).to_owned();
                self.set(i, "password", json!(password));
                self.restart(i);
            }
            "cancel" => {
                if TERMINAL.contains(&status.as_str()) { return Err("This download has ended".into()); }
                for kind in ["d", "x", "t"] { cancel(self, kind); }
                self.set(i, "status", json!("cancelled"));
            }
            "forget" => {
                if !TERMINAL.contains(&status.as_str()) && status != "paused" { return Err("Pause or cancel this download before removing it".into()); }
                // What did not become a game goes with it: the part that came, or an archive never unpacked.
                if status != "complete" { self.delete_file(i); }
                self.jobs.remove(i);
            }
            "install-local" => {
                let job = &self.jobs[i];
                if status != "complete" || !is_package(text(job, "output")) { return Err("This download is not a finished package".into()); }
                let request = json!({"type":"install_package","path":job["output"],"title":job["title"]});
                self.requests_push(request);
                return Ok(());
            }
            "open" => {
                // An unpacked folder itself; for a file, the folder it is in.
                let job = &self.jobs[i];
                let target = if !text(job, "output").is_empty() && text(job, "output") != text(job, "path") { text(job, "output") } else if !text(job, "dir").is_empty() { text(job, "dir") } else { text(&self.context, "download_dir") };
                if target.is_empty() { return Err("The download folder is not known".into()); }
                let request = json!({"type":"open","target":target});
                self.requests_push(request);
                return Ok(());
            }
            _ => return Err("Unknown download action".into()),
        }
        self.save_jobs();
        self.pump();
        self.refresh(false);
        Ok(())
    }
}

/// Summarize raw extraction output into a short user-friendly error message.
pub fn format_extraction_error(raw_error: &str) -> String {
    let lower = raw_error.to_lowercase();
    if ["password", "passphrase", "wrong password", "cannot open encrypted", "data error in encrypted"].iter().any(|w| lower.contains(w)) {
        "Extraction failed: Passphrase required or wrong password.".to_owned()
    } else if ["encrypted", "encryption"].iter().any(|w| lower.contains(w)) {
        "Extraction failed: Password required to decrypt archive.".to_owned()
    } else if ["corrupt", "crc", "checksum", "header", "data error", "damaged", "unexpected end", "bad archive"].iter().any(|w| lower.contains(w)) {
        "Extraction failed: Corrupt archive or bad data block.".to_owned()
    } else if ["unsupported", "method", "unknown compression", "rar5"].iter().any(|w| lower.contains(w)) {
        "Extraction failed: Unsupported archive format or method.".to_owned()
    } else if ["space", "disk full", "permission", "denied", "access"].iter().any(|w| lower.contains(w)) {
        "Extraction failed: Insufficient disk space or permission error.".to_owned()
    } else {
        "Extraction failed: Unable to unpack archive.".to_owned()
    }
}

fn or<'a>(value: &'a str, none: &'a str) -> &'a str { if value.is_empty() { none } else { value } }
/// The name of the host a release's page is on.
fn or_host(release: &Value) -> &str { or(text(release, "provider"), "The download page") }
/// The site an address is on, without its servers' names and its ending: `akirabox` for `https://eeur1.akirabox.com/…`.
fn site_of(url: &str) -> String {
    let host = url.split("://").nth(1).unwrap_or("").split(['/', '?', '#', ':']).next().unwrap_or("").to_lowercase();
    let mut labels = host.rsplit('.');
    labels.next();
    labels.next().unwrap_or("").to_owned()
}

#[test]
fn test_strip_dlpsgame() {
    assert_eq!(strip_dlpsgame("[DLPSGAME.COM]-CUSA12345.pkg"), "CUSA12345.pkg");
    assert_eq!(strip_dlpsgame("[dlpsgame.com]-CUSA12345.pkg"), "CUSA12345.pkg");
    assert_eq!(strip_dlpsgame("[DLPSGAME.COM] CUSA12345.pkg"), "CUSA12345.pkg");
    assert_eq!(strip_dlpsgame("[DLPSGAME.COM]_CUSA12345.pkg"), "CUSA12345.pkg");
    assert_eq!(strip_dlpsgame("CUSA12345_DLPSGAME.COM.pkg"), "CUSA12345.pkg");
    assert_eq!(strip_dlpsgame("DLPSGAME.COM-CUSA12345.pkg"), "CUSA12345.pkg");
    assert_eq!(strip_dlpsgame("[DLPSGAME.COM]-Sugar_Rush_Rescue.zip"), "Sugar_Rush_Rescue.zip");
}

#[test]
fn test_format_extraction_error() {
    assert_eq!(format_extraction_error("Cannot open encrypted archive. Wrong password?"), "Extraction failed: Passphrase required or wrong password.");
    assert_eq!(format_extraction_error("CRC failed in encrypted file. Wrong password?"), "Extraction failed: Passphrase required or wrong password.");
    assert_eq!(format_extraction_error("Data error in file (CRC failed)"), "Extraction failed: Corrupt archive or bad data block.");
    assert_eq!(format_extraction_error("Unsupported compression method"), "Extraction failed: Unsupported archive format or method.");
}

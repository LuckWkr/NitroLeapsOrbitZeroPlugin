//! NitroLeaps Orbit Store plugin: a sandboxed WebAssembly module
//! (`wasm32-unknown-unknown`) for the NitroLeaps launcher.
//!
//! The launcher's plugin ABI (see `docs/PLUGINS.md` in the launcher):
//! - the manifest is JSON in the custom section `nlps.manifest`, the logo
//!   a picture in the custom section `nlps.logo`;
//! - the module exports `memory`, `nlps_alloc` and `nlps_handle`;
//! - it may import nothing except `nlps.log` (this plugin imports nothing);
//! - every message and reply is UTF-8 JSON; network and disk work are
//!   requests in the reply, answered later by another message.
//!
//! This file holds the ABI glue and the pure catalogue logic; `app.rs` holds
//! the plugin's state and what it does, `view.rs` what it draws, `local.rs`
//! standalone downloads (no Orbit app), `zero.rs` the Orbit Zero connection.

mod app;
mod local;
mod view;
mod zero;

use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::Mutex;
use url::Url;

/// Games on a page: six rows of six.
pub const PAGE_SIZE: usize = 36;

const MANIFEST_LEN: usize = include_bytes!("plugin.json").len();
/// The manifest the launcher reads without running any plugin code.
#[cfg_attr(target_arch = "wasm32", link_section = "nlps.manifest")]
#[used]
pub static MANIFEST: [u8; MANIFEST_LEN] = *include_bytes!("plugin.json");

const LOGO_LEN: usize = include_bytes!("logo.png").len();
/// The plugin's logo, shown on its tab and on the launcher's Plugins page.
#[cfg_attr(target_arch = "wasm32", link_section = "nlps.logo")]
#[used]
pub static LOGO: [u8; LOGO_LEN] = *include_bytes!("logo.png");

static INPUT: Mutex<Vec<u8>> = Mutex::new(Vec::new());
static REPLY: Mutex<Vec<u8>> = Mutex::new(Vec::new());
static APP: Mutex<Option<app::App>> = Mutex::new(None);

/// A buffer of `len` bytes the launcher writes its next message into.
#[no_mangle]
pub extern "C" fn nlps_alloc(len: i32) -> i32 {
    let mut input = INPUT.lock().unwrap();
    input.clear();
    input.resize((len.max(0) as usize).max(1), 0);
    input.as_mut_ptr() as i32
}

/// Handle the message at `ptr..ptr+len`; returns the reply as
/// `ptr << 32 | len` (`0`: no reply). The reply stays valid until the next call.
#[no_mangle]
pub extern "C" fn nlps_handle(ptr: i32, len: i32) -> i64 {
    let message: Option<Value> = {
        let input = INPUT.lock().unwrap();
        let len = (len.max(0) as usize).min(input.len());
        if ptr != input.as_ptr() as i32 { None } else { serde_json::from_slice(&input[..len]).ok() }
    };
    let Some(message) = message else { return 0 };
    let mut app = APP.lock().unwrap();
    let Some(reply) = app.get_or_insert_with(app::App::new).handle(&message) else { return 0 };
    let mut out = REPLY.lock().unwrap();
    *out = reply.to_string().into_bytes();
    ((out.as_ptr() as u32 as i64) << 32) | out.len() as i64
}

/// `value[key]` as text ("" when absent or not text).
pub fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

/// The list in `value`: itself, or its first member among `keys` that is one.
pub fn list<'a>(value: &'a Value, keys: &[&str]) -> &'a [Value] {
    value.as_array().or_else(|| keys.iter().find_map(|k| value.get(k).and_then(Value::as_array))).map_or(&[], Vec::as_slice)
}

/// `1.23 GB`.
pub fn size(bytes: f64) -> String {
    format!("{:.2} GB", bytes / 1e9)
}

pub fn safe_base(value: &str) -> Result<String, String> {
    let trimmed = value.trim().trim_end_matches('/');
    let parsed = Url::parse(trimmed).map_err(|_| "Enter a valid HTTP(S) server URL".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none()
        || !parsed.username().is_empty() || parsed.password().is_some()
        || parsed.query().is_some() || parsed.fragment().is_some() {
        return Err("Enter an HTTP(S) server URL without credentials, query or fragment".into());
    }
    if !matches!(parsed.path(), "" | "/") {
        return Err("Enter the server origin, without /api/v1".into());
    }
    let host = parsed.host_str().unwrap();
    let host = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.to_owned() };
    Ok(format!("{}://{}{}", parsed.scheme(), host,
        parsed.port().map(|p| format!(":{p}")).unwrap_or_default()))
}

/// Path-encode one URL segment.
pub fn quote(segment: &str) -> String {
    segment.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// The catalogue's releases by game, in catalogue order.
pub fn group_releases(catalog: &Value) -> Vec<(String, Vec<Value>)> {
    let mut groups: Vec<(String, Vec<Value>)> = Vec::new();
    let mut index = std::collections::HashMap::new();
    for release in list(catalog, &["releases", "catalog", "items"]) {
        let id = text(release, "gameId");
        if id.is_empty() || text(release, "id").is_empty() { continue; }
        let at = *index.entry(id.to_owned()).or_insert_with(|| { groups.push((id.to_owned(), Vec::new())); groups.len() - 1 });
        groups[at].1.push(release.clone());
    }
    groups
}

fn normalize_path(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part { "" | "." => {}, ".." => { parts.pop(); }, _ => parts.push(part) }
    }
    if path.starts_with('/') { format!("/{}", parts.join("/")) } else { parts.join("/") }
}

/// The library folders the launcher exports, normalised.
pub fn library_roots(context: &Value) -> Vec<String> {
    let mut roots: Vec<String> = list(&context["library_roots"], &[]).iter().filter_map(Value::as_str).map(normalize_path).collect();
    let games = normalize_path(text(context, "games_dir"));
    if !roots.contains(&games) { roots.push(games); }
    roots.retain(|r| !r.is_empty());
    roots
}

/// The Orbit storage locations whose local path (their own, or the one
/// `mounts` maps them to) is a library folder of the launcher.
pub fn shared_storage(storage: &Value, context: &Value, mounts: &Value) -> Vec<(Value, String)> {
    let roots = library_roots(context);
    list(storage, &["locations", "items", "drives"]).iter().filter_map(|drive| {
        let raw = mounts.get(text(drive, "id")).and_then(Value::as_str).unwrap_or_else(|| text(drive, "path"));
        let path = normalize_path(raw);
        (!path.is_empty() && roots.contains(&path)).then(|| (drive.clone(), path))
    }).collect()
}

/// Where the finished file of `job` is on this computer: its server path
/// under its drive, moved under the drive's local folder. None when the job's
/// drive is not shared or the path leaves it.
pub fn local_job_path(job: &Value, locations: &[(Value, String)]) -> Option<String> {
    let (drive, root) = locations.iter().find(|(d, _)| text(d, "id") == text(job, "storageId") && !text(d, "id").is_empty())?;
    let raw = Some(text(job, "output")).filter(|p| !p.is_empty()).unwrap_or_else(|| text(job, "path"));
    let base = normalize_path(text(drive, "path"));
    if raw.split('/').any(|p| p == "..") || base.is_empty() { return None; }
    let relative = normalize_path(raw).strip_prefix(&base)?.strip_prefix('/')?.to_owned();
    (!relative.is_empty()).then(|| format!("{}/{relative}", root.trim_end_matches('/')))
}

pub fn release_format(release: &Value) -> &str {
    if text(release, "assetCompression") == "ZSTD" { return "ZSTD"; }
    [text(release, "contentFormat"), text(release, "format")].into_iter().find(|f| !f.is_empty()).unwrap_or("Unknown")
}

/// The genres of a `"A / B, C"` text, under their catalogue names.
pub fn genres(value: &str) -> BTreeSet<String> {
    value.split(" / ").flat_map(|s| s.split(',')).map(str::trim).filter(|s| !s.is_empty()).map(|s| match s {
        "Sports" => "Sport",
        "Simulator" => "Simulation",
        "Racing" | "Driving" => "Driving/Racing",
        "RPG" | "Role-playing" => "Role Playing Games",
        other => other,
    }.to_owned()).collect()
}

pub fn score(release: &Value) -> Option<f64> {
    release.get("insights")?.get("metacritic")?.get("score")?.as_f64()
}

/// Minutes to finish in `style` (`main`, `extras`, `completionist`).
pub fn playtime(release: &Value, style: &str) -> Option<f64> {
    release.get("insights")?.get("howLongToBeat")?.get(format!("{style}Minutes"))?.as_f64()
}

/// The filter `key` as text (a list joined with commas, a number as digits).
pub fn filter_text(filters: &Value, key: &str) -> String {
    match filters.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(","),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn filter_list(filters: &Value, key: &str) -> Vec<String> {
    filter_text(filters, key).split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect()
}

/// A game that passes the filters.
#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    /// Index in the groups.
    pub group: usize,
    /// Indices of its releases that pass.
    pub options: Vec<usize>,
    /// Its smallest download.
    pub size: f64,
    pub score: Option<f64>,
    pub minutes: Option<f64>,
}

/// The games of `groups` that pass `filters`, sorted as they ask.
/// `installed` are title ids in the launcher's library, `torbox` the sources
/// TorBox can fetch.
pub fn filtered(groups: &[(String, Vec<Value>)], filters: &Value, favorites: &[String], installed: &[String], torbox: &[String]) -> Vec<Match> {
    let query = text(filters, "query").trim().to_lowercase();
    let favorites_only = text(filters, "collection") == "favorites";
    let hide_installed = filters.get("hideInstalled").and_then(Value::as_bool).unwrap_or(false);
    let (wanted_genres, wanted_tags) = (filter_list(filters, "genres"), filter_list(filters, "tags"));
    let (sources, formats) = (filter_list(filters, "source"), filter_list(filters, "format"));
    let (region, platform) = (text(filters, "region"), text(filters, "platform"));
    let minimum = filter_text(filters, "minimumScore").parse::<f64>().ok();
    let style = Some(text(filters, "playStyle")).filter(|s| !s.is_empty()).unwrap_or("main");
    let hours = |lo: f64, hi: f64| Some((lo * 60.0, hi * 60.0));
    let time_range = match text(filters, "playtimeRange") {
        "under5" => hours(0.0, 5.0), "5to10" => hours(5.0, 10.0), "10to20" => hours(10.0, 20.0),
        "20to40" => hours(20.0, 40.0), "40plus" => hours(40.0, f64::INFINITY), _ => None,
    };
    let size_range = match text(filters, "size") {
        "small" => Some((0.0, 10.0)), "medium" => Some((10.0, 50.0)), "large" => Some((50.0, 100.0)),
        "huge" => Some((100.0, f64::INFINITY)), _ => None,
    };
    let bytes = |r: &Value| r.get("sizeBytes").and_then(Value::as_f64).unwrap_or(0.0);
    let mut result = Vec::new();
    for (group, (game_id, releases)) in groups.iter().enumerate() {
        let Some(first) = releases.first() else { continue };
        if !query.is_empty() {
            let ids = releases.iter().map(|r| text(r, "titleId")).collect::<Vec<_>>().join(" ");
            if !format!("{} {ids}", text(first, "title")).to_lowercase().contains(&query) { continue; }
        }
        if favorites_only && !favorites.contains(game_id) { continue; }
        if hide_installed && releases.iter().any(|r| !text(r, "titleId").is_empty() && installed.iter().any(|i| i == text(r, "titleId"))) { continue; }
        if !wanted_genres.is_empty() && !genres(text(first, "genre")).iter().any(|g| wanted_genres.contains(g)) { continue; }
        if !wanted_tags.is_empty() && !releases.iter().flat_map(|r| list(&r["tags"], &[])).filter_map(Value::as_str).any(|t| wanted_tags.iter().any(|w| w == t)) { continue; }
        let game_score = score(first);
        if minimum.is_some_and(|m| game_score.is_none_or(|s| s < m)) { continue; }
        let minutes = playtime(first, style);
        if time_range.is_some_and(|(lo, hi)| minutes.is_none_or(|m| m < lo || m >= hi)) { continue; }
        let options: Vec<usize> = releases.iter().enumerate().filter(|(_, r)| {
            let source = text(r, "sourceId");
            (platform.is_empty() || Some(text(r, "platform")).filter(|p| !p.is_empty()).unwrap_or("ps5") == platform)
                && (sources.is_empty() || sources.iter().any(|s| s == source) || (sources.iter().any(|s| s == "torbox") && torbox.iter().any(|t| t == source)))
                && (formats.is_empty() || formats.iter().any(|f| f == release_format(r) || *f == text(r, "compression").to_uppercase()))
                && (region.is_empty() || Some(text(r, "region")).filter(|p| !p.is_empty()).unwrap_or("unknown") == region)
                && size_range.is_none_or(|(lo, hi)| (lo..hi).contains(&(bytes(r) / 1e9)))
        }).map(|(i, _)| i).collect();
        if options.is_empty() { continue; }
        let size = options.iter().map(|&i| bytes(&releases[i])).fold(f64::INFINITY, f64::min);
        result.push(Match { group, options, size, score: game_score, minutes });
    }
    let first = |m: &Match| &groups[m.group].1[m.options[0]];
    let sort = Some(text(filters, "sort")).filter(|s| !s.is_empty()).unwrap_or("release");
    result.sort_by_cached_key(|m| text(first(m), "title").to_lowercase());
    let descending = sort.ends_with("-desc");
    // Games without a score or playtime come last either way.
    let number = |value: Option<f64>| (value.is_none(), if descending { -value.unwrap_or(0.0) } else { value.unwrap_or(0.0) });
    match sort {
        "release" | "added" => {
            let key = if sort == "release" { "releaseDate" } else { "addedAt" };
            result.sort_by(|a, b| text(first(b), key).cmp(text(first(a), key)));
        }
        "title-desc" => result.reverse(),
        "size" | "size-desc" => result.sort_by(|a, b| if descending { b.size.total_cmp(&a.size) } else { a.size.total_cmp(&b.size) }),
        "score" | "score-desc" => result.sort_by(|a, b| { let (x, y) = (number(a.score), number(b.score)); x.0.cmp(&y.0).then(x.1.total_cmp(&y.1)) }),
        "time" | "time-desc" => result.sort_by(|a, b| { let (x, y) = (number(a.minutes), number(b.minutes)); x.0.cmp(&y.0).then(x.1.total_cmp(&y.1)) }),
        _ => {}
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn catalogue() -> Vec<(String, Vec<Value>)> {
        group_releases(&json!([
            {"id":"a1","gameId":"a","title":"Alpha","titleId":"PPSA00001","sourceId":"s1","platform":"ps5","region":"EU","sizeBytes":5e9,"genre":"RPG / Action","releaseDate":"2024-01-01","tags":["Co-op"],
             "insights":{"metacritic":{"score":85},"howLongToBeat":{"mainMinutes":400}}},
            {"id":"a2","gameId":"a","title":"Alpha","titleId":"CUSA00001","sourceId":"s2","platform":"ps4","sizeBytes":60e9,"compression":"zip"},
            {"id":"b1","gameId":"b","title":"beta","titleId":"PPSA00002","sourceId":"s2","sizeBytes":20e9,"genre":"Racing","releaseDate":"2025-06-01","contentFormat":"PKG"},
            {"id":"","gameId":"c","title":"No id"},
        ]))
    }

    fn ids(groups: &[(String, Vec<Value>)], filters: Value) -> Vec<String> {
        filtered(groups, &filters, &["b".into()], &["PPSA00001".into()], &["s2".into()]).iter().map(|m| groups[m.group].0.clone()).collect()
    }

    #[test]
    fn filters_narrow_games_and_their_releases() {
        let g = catalogue();
        assert_eq!(g.len(), 2);
        assert_eq!(ids(&g, json!({})), ["b", "a"], "newest first");
        assert_eq!(ids(&g, json!({"sort":"title"})), ["a", "b"]);
        assert_eq!(ids(&g, json!({"sort":"title-desc"})), ["b", "a"]);
        assert_eq!(ids(&g, json!({"sort":"size-desc"})), ["b", "a"]);
        assert_eq!(ids(&g, json!({"sort":"score-desc"})), ["a", "b"], "no score comes last");
        assert_eq!(ids(&g, json!({"sort":"score"})), ["a", "b"]);
        assert_eq!(ids(&g, json!({"query":"cusa"})), ["a"]);
        assert_eq!(ids(&g, json!({"collection":"favorites"})), ["b"]);
        assert_eq!(ids(&g, json!({"hideInstalled":true})), ["b"]);
        assert_eq!(ids(&g, json!({"genres":["Role Playing Games"]})), ["a"]);
        assert_eq!(ids(&g, json!({"genres":"Driving/Racing"})), ["b"]);
        assert_eq!(ids(&g, json!({"tags":"Co-op"})), ["a"]);
        assert_eq!(ids(&g, json!({"minimumScore":"80"})), ["a"]);
        assert_eq!(ids(&g, json!({"minimumScore":90})), [] as [&str; 0]);
        assert_eq!(ids(&g, json!({"playtimeRange":"5to10"})), ["a"]);
        assert_eq!(ids(&g, json!({"region":"unknown","sort":"title"})), ["a", "b"]);
        assert_eq!(ids(&g, json!({"source":"torbox","sort":"title"})), ["a", "b"]);
        assert_eq!(ids(&g, json!({"format":"ZIP"})), ["a"]);
        let large = filtered(&g, &json!({"size":"large"}), &[], &[], &[]);
        assert_eq!((large.len(), &large[0].options, large[0].size), (1, &vec![1], 60e9));
        assert_eq!(ids(&g, json!({"platform":"ps4"})), ["a"]);
    }

    #[test]
    fn shared_folders_and_local_paths() {
        let context = json!({"library_roots":["/games/", "/mnt/ps5"],"games_dir":"/games"});
        let storage = json!([{"id":"d1","path":"/games"},{"id":"d2","path":"/data/orbit"},{"id":"d3","path":"/elsewhere"}]);
        let shared = shared_storage(&storage, &context, &json!({"d2":"/mnt/ps5"}));
        assert_eq!(shared.iter().map(|(d, p)| (text(d, "id"), p.as_str())).collect::<Vec<_>>(), [("d1", "/games"), ("d2", "/mnt/ps5")]);
        assert_eq!(local_job_path(&json!({"storageId":"d2","output":"/data/orbit/Game/a.pkg"}), &shared).as_deref(), Some("/mnt/ps5/Game/a.pkg"));
        assert_eq!(local_job_path(&json!({"storageId":"d2","path":"/data/orbit/../x.pkg"}), &shared), None);
        assert_eq!(local_job_path(&json!({"storageId":"d2","path":"/data/other/x.pkg"}), &shared), None);
        assert_eq!(local_job_path(&json!({"storageId":"d3","path":"/elsewhere/x.pkg"}), &shared), None);
    }

    #[test]
    fn server_urls_are_origins() {
        assert_eq!(safe_base(" http://127.0.0.1:34179/ ").unwrap(), "http://127.0.0.1:34179");
        assert_eq!(safe_base("http://[::1]:8080").unwrap(), "http://[::1]:8080");
        for bad in ["ftp://x", "http://u:p@x", "http://x/api/v1", "http://x?a=1", "x"] {
            assert!(safe_base(bad).is_err(), "{bad}");
        }
        assert_eq!(quote("a b/..%"), "a%20b%2F..%25");
    }
}

//! What the plugin draws: its three pages as the launcher's widgets.

use crate::app::{App, Mode, ACCOUNTS, BROWSE, CONFIG, DEVICES, DOWNLOADS, RAR_PASSWORDS, TERMINAL, ZERO_PORT};
use crate::local::{is_archive, is_package};
use crate::{filter_text, list, local_job_path, release_format, size, text, PAGE_SIZE};
use serde_json::{json, Value};

/// Game cards in one row of a page.
const COLUMNS: usize = 6;

/// `text` on one line of a card: cut with "…" past `most` characters.
fn one_line(text: &str, most: usize) -> String {
    if text.chars().count() <= most { text.to_owned() } else { format!("{}…", text.chars().take(most - 1).collect::<String>().trim_end()) }
}

/// One game of a page: its cover, its title and a line of facts, sized to `cover_size`.
fn game_card(game: &str, title: &str, facts: &str, picture: Option<&str>, cover_size: f32, extra: Vec<Value>) -> Value {
    let open = format!("details:{game}");
    let title_chars = (cover_size / 7.5).max(12.0) as usize;
    let facts_chars = (cover_size / 5.5).max(18.0) as usize;
    let mut lines = vec![
        match picture {
            Some(src) => json!({"type":"image","src":src,"width":cover_size,"height":cover_size,"id":open}),
            None => json!({"type":"image","src":"","width":cover_size,"height":cover_size,"id":open}),
        },
        json!({"type":"link","id":open,"text":one_line(title, title_chars)}),
        styled(one_line(facts, facts_chars), "small"),
    ];
    lines.extend(extra);
    // The card's children go one under the other whatever the layout around it.
    json!({"type":"card","width":cover_size + 4.0,"children":[{"type":"column","children":lines}]})
}

/// The Browse list: `cards` in rows of [`COLUMNS`], drawn as they scroll into
/// view; with `more`, the launcher says when its end is reached.
fn game_list(id: String, cards: Vec<Value>, row_height: f32, more: bool) -> Value {
    let rows: Vec<Value> = cards.chunks(COLUMNS).enumerate().map(|(n, row)| json!({"type":"grid","id":format!("{id}:{n}"),"columns":COLUMNS,"children":row})).collect();
    json!({"type":"list","id":id,"row_height":row_height,"rows":rows,"more":more})
}

/// The same list with as many cards on a line as the window's width takes, sized dynamically by `cover_size`.
fn fitted_game_list(id: String, cards: Vec<Value>, row_height: f32, cover_size: f32, more: bool) -> Value {
    json!({"type":"list","id":id,"row_height":row_height,"item_width":cover_size + 30.0,"rows":cards,"more":more})
}

fn label(text: impl Into<String>) -> Value { json!({"type":"text","text":text.into()}) }
fn styled(text: impl Into<String>, style: &str) -> Value { json!({"type":"text","text":text.into(),"style":style}) }
fn heading(text: &str) -> Value { json!({"type":"heading","text":text}) }
fn button(id: impl Into<String>, text: &str) -> Value { json!({"type":"button","id":id.into(),"text":text}) }
fn primary(id: impl Into<String>, text: &str, enabled: bool) -> Value { json!({"type":"button","id":id.into(),"text":text,"primary":true,"enabled":enabled}) }
fn enabled(id: impl Into<String>, text: &str, enabled: bool) -> Value { json!({"type":"button","id":id.into(),"text":text,"enabled":enabled}) }
fn row(children: Vec<Value>) -> Value { json!({"type":"row","children":children}) }
fn card(children: Vec<Value>) -> Value { json!({"type":"card","children":children}) }
fn input(id: impl Into<String>, label: &str, value: &str, width: f32) -> Value { json!({"type":"input","id":id.into(),"label":label,"value":value,"width":width}) }
fn secret(id: String, label: &str) -> Value { json!({"type":"input","id":id,"label":label,"value":"","secret":true,"width":260.0}) }
fn space(size: f32) -> Value { json!({"type":"space","size":size}) }

fn select(id: &str, label: &str, value: &str, options: Vec<(String, String)>) -> Value {
    let options: Vec<Value> = options.into_iter().map(|(value, label)| json!({"value":value,"label":label})).collect();
    json!({"type":"select","id":id,"label":label,"value":value,"options":options})
}

fn pairs(options: &[(&str, &str)]) -> Vec<(String, String)> {
    options.iter().map(|(v, l)| (v.to_string(), l.to_string())).collect()
}

/// A first choice meaning "any", then one per value.
fn any(first: &str, values: impl IntoIterator<Item = String>) -> Vec<(String, String)> {
    std::iter::once((String::new(), first.to_owned())).chain(values.into_iter().map(|v| (v.clone(), v))).collect()
}

/// The picture of a game: an https address of its cover.
fn cover(release: &Value) -> Option<&str> {
    ["cover", "coverUrl", "coverFallback", "thumbnail", "image"].into_iter().map(|k| text(release, k)).find(|u| u.starts_with("https://"))
}

/// The release's link is a page of its host where the user starts the
/// download in a browser (a verification first), not the file itself.
pub(crate) fn is_browser_provider(release: &Value) -> bool {
    if release["browserAvailable"] == true || release["browser_available"] == true || release["browserAvailable"] == "true" {
        return true;
    }
    let source = text(release, "sourceId").to_lowercase();
    let provider = text(release, "provider").to_lowercase();
    source.contains("viking") || source.contains("akira") || source.contains("datanode")
        || provider.contains("viking") || provider.contains("akira") || provider.contains("datanode")
}

fn number(value: &Value, key: &str) -> f64 { value.get(key).and_then(Value::as_f64).unwrap_or(0.0) }
fn or<'a>(value: &'a str, none: &'a str) -> &'a str { if value.is_empty() { none } else { value } }

impl App {
    fn rar_passwords_page(&self, widgets: &mut Vec<Value>) {
        widgets.push(heading(RAR_PASSWORDS));
        widgets.push(label("Password-protected RAR downloads try these passwords in order. Add or remove passwords below; changes are saved automatically."));
        if self.mode != Mode::Local { widgets.push(styled("Automatic retries apply to downloads handled by this plugin. Orbit manages extraction for its own downloads.", "small")); }
        for (index, password) in self.rar_passwords.iter().enumerate() {
            widgets.push(row(vec![styled(format!("{}. {}", index + 1, password), "mono"), button(format!("rar-password-remove:{index}"), "Remove")]));
        }
        if self.rar_passwords.is_empty() { widgets.push(label("No saved passwords. If a RAR needs one, you can enter it in Downloads.")); }
        widgets.push(row(vec![input(self.used("rar_password"), "New password", "", 300.0), button("rar-password-add", "Add password")]));
    }

    pub(crate) fn render(&self) -> Vec<Value> {
        let tab = |name: &str| json!({"type":"button","id":format!("tab:{name}"),"text":name,"primary":self.page == name});
        let mut widgets = vec![
            json!({"type":"title","text":"Orbit Store","subtitle":self.page}),
            row(vec![tab(BROWSE), tab(DOWNLOADS), tab(ACCOUNTS), tab(RAR_PASSWORDS), tab(CONFIG), button("refresh", "Refresh")]),
            styled(if self.busy() { format!("{} · working…", self.notice) } else { self.notice.clone() }, "weak"),
        ];
        if !self.offline.is_empty() { widgets.push(styled(if self.mode == Mode::Local { self.offline.clone() } else { format!("Orbit: {}", self.offline) }, "error")); }
        if let Some(loading) = &self.loading {
            let (what, done) = loading.progress();
            widgets.push(json!({"type":"progress","value":done,"text":what}));
        }
        if !self.error.is_empty() { widgets.push(styled(format!("Error: {}", self.error), "error")); }
        if self.browser["active"] == true {
            let provider = or(text(&self.browser, "provider"), "Provider");
            let msg = format!("Complete verification on {provider}, then wait. Orbit Zero captures the download link and returns automatically.");
            widgets.push(card(vec![
                heading(&format!("{provider} · Orbit Zero")),
                label(or(text(&self.browser, "message"), &msg)),
                row(vec![
                    button("cancel-browser", "Cancel verification"),
                    button("back", "Return to download page"),
                ]),
            ]));
        }
        widgets.push(space(6.0));
        // Browse is a list that scrolls by itself, under its filters.
        if self.page == BROWSE && !self.detail.as_ref().is_some_and(|d| self.groups.iter().any(|(g, _)| g == d)) {
            self.browse_page(&mut widgets);
            return widgets;
        }
        // The other pages scroll under the tabs; each page (and each game) keeps its own place.
        let mut page = Vec::new();
        let mut place = format!("page:{}", self.page);
        match self.page.as_str() {
            RAR_PASSWORDS => self.rar_passwords_page(&mut page),
            CONFIG => self.config_page(&mut page),
            DEVICES => self.devices_page(&mut page),
            ACCOUNTS => self.accounts_page(&mut page),
            DOWNLOADS => self.downloads_page(&mut page),
            _ => match self.detail.as_ref().and_then(|d| self.groups.iter().find(|(g, _)| g == d)) {
                Some((game, releases)) => {
                    place = format!("game:{game}");
                    self.game_page(&mut page, game, releases);
                }
                None => self.browse_page(&mut page),
            },
        }
        widgets.push(json!({"type":"scroll","id":place,"children":page}));
        widgets
    }

    fn storage_select(&self, label: &str, locations: &[(Value, String)]) -> Value {
        let options = locations.iter().map(|(d, root)| (text(d, "id").to_owned(), if self.mode == Mode::Zero {
            format!("{root} ({} free)", size(number(d, "freeBytes")))
        } else {
            format!("{} → {root} ({} free)", or(text(d, "label"), text(d, "id")), size(number(d, "freeBytes")))
        })).collect();
        select("storage", label, locations.first().map_or("", |(d, _)| text(d, "id")), options)
    }

    fn browse_page(&self, widgets: &mut Vec<Value>) {
        if self.mode == Mode::Zero { return self.zero_browse_page(widgets); }
        let f = &self.filters;
        let choice = |key: &str, options: Vec<(String, String)>| select(&format!("filter:{key}"), "", &filter_text(f, key), options);
        let mut top_row = vec![
            choice("collection", pairs(&[("all", "All games"), ("favorites", "Favourites")])),
            input("query", "Search", text(f, "query"), 280.0),
            button("apply", "Search"),
            choice("source", { let mut s = any("All sources", self.choices.sources.iter().cloned()); s.push(("torbox".into(), "TorBox available".into())); s }),
            input(self.used("preset_name"), "Saved filters", "", 160.0),
            button("save-filter", "Save"),
        ];
        for preset in self.saved.iter().filter(|p| text(p, "page") == "games") {
            top_row.push(button(format!("preset:{}", text(preset, "id")), text(preset, "name")));
            top_row.push(json!({"type":"button","id":format!("delete-preset:{}", text(preset, "id")),"text":"✕","hint":format!("Delete {}", text(preset, "name"))}));
        }
        widgets.push(row(top_row));

        let hide = if f["hideInstalled"] == true { "hide" } else { "" };
        widgets.push(row(vec![
            choice("format", any("All formats", self.choices.formats.iter().cloned())),
            choice("genres", any("All genres", self.choices.genres.iter().cloned())),
            choice("tags", any("All tags", self.choices.tags.iter().cloned())),
            choice("minimumScore", pairs(&[("", "Any score"), ("60", "Score 60+"), ("70", "Score 70+"), ("80", "Score 80+"), ("90", "Score 90+")])),
            choice("playtimeRange", pairs(&[("", "Any playtime"), ("under5", "Under 5h"), ("5to10", "5–10h"), ("10to20", "10–20h"), ("20to40", "20–40h"), ("40plus", "40h+")])),
            choice("playStyle", pairs(&[("main", "Main story"), ("extras", "Main + extras"), ("completionist", "Completionist")])),
            choice("region", any("All regions", self.choices.regions.iter().cloned())),
        ]));
        let size_options = pairs(&[
            ("120", "Card size: Small (120px)"),
            ("150", "Card size: Medium (150px)"),
            ("180", "Card size: Large (180px)"),
            ("220", "Card size: X-Large (220px)"),
            ("260", "Card size: Max (260px)"),
        ]);
        let current_size = format!("{:.0}", self.card_size);

        widgets.push(row(vec![
            select("filter:platform", "", text(f, "platform"), std::iter::once((String::new(), "All platforms".to_owned())).chain(self.choices.platforms.iter().map(|p| (p.clone(), p.to_uppercase()))).collect()),
            choice("size", pairs(&[("", "Any size"), ("small", "Under 10 GB"), ("medium", "10–50 GB"), ("large", "50–100 GB"), ("huge", "100+ GB")])),
            choice("sort", pairs(&[("release", "Newest first"), ("added", "Recently added"), ("title", "Title A–Z"), ("title-desc", "Title Z–A"), ("size", "Smallest download"),
                ("size-desc", "Largest download"), ("score-desc", "Highest score"), ("score", "Lowest score"), ("time", "Shortest playtime"), ("time-desc", "Longest playtime")])),
            select("filter:hideInstalled", "", hide, pairs(&[("", "Include installed"), ("hide", "Hide installed")])),
            select("filter:card_size", "", &current_size, size_options.clone()),
            button("reset", "Reset filters"),
        ]));
        let shown = self.shown.min(self.matches.len());
        widgets.push(styled(format!("{} games · {shown} shown, more as you scroll", self.matches.len()), "weak"));
        let card_row_height = self.card_size + 140.0;
        let cards: Vec<Value> = self.matches.iter().take(shown).map(|m| {
            let (game, releases) = &self.groups[m.group];
            let release = &releases[m.options[0]];
            let favourite = self.favorites.contains(game);
            let mut facts = vec![or(text(release, "platform"), "ps5").to_uppercase()];
            // A catalogue of the user's may leave sizes out.
            if m.size > 0.0 || self.mode != Mode::Local { facts.push(size(m.size)); }
            // A second line, on every card so that all are the same height.
            let mut rating = Vec::new();
            if let Some(score) = m.score { rating.push(format!("Score {score:.0}")); }
            if let Some(minutes) = m.minutes { rating.push(format!("About {:.1} h", minutes / 60.0)); }
            let rating = styled(if rating.is_empty() { "—".to_owned() } else { rating.join(" · ") }, "small");
            let star = json!({"type":"button","id":format!("favorite:{game}"),"text":if favourite { "★" } else { "☆" },"hint":if favourite { "Remove favourite" } else { "Favourite" }});
            game_card(game, or(text(release, "title"), game), &facts.join(" · "), cover(&releases[0]), self.card_size, vec![rating, star])
        }).collect();
        if cards.is_empty() {
            widgets.push(label(if !self.groups.is_empty() { "No game passes these filters." }
                else if self.mode == Mode::Local && self.catalogues.is_empty() { "No catalogue yet. Add one in Sources & accounts, or paste a link in Downloads." }
                else { "No catalogue loaded yet." }));
        }
        let more = shown < self.matches.len();
        widgets.push(if self.mode == Mode::Local { fitted_game_list(self.list_id(), cards, card_row_height, self.card_size, more) } else { game_list(self.list_id(), cards, card_row_height, more) });
    }

    fn game_page(&self, widgets: &mut Vec<Value>, game: &str, releases: &[Value]) {
        let first = &releases[0];
        let favourite = self.favorites.iter().any(|f| f == game);
        let chosen_idx = self.detail_release_idx
            .filter(|&i| i < releases.len())
            .or_else(|| self.detail_release.as_deref().and_then(|id| releases.iter().position(|r| text(r, "id") == id)))
            .unwrap_or(0);
        let release = &releases[chosen_idx];

        // Top game info section
        let game_title = or(text(first, "title"), game);
        let title_row = row(vec![
            heading(game_title),
            json!({
                "type": "button",
                "id": format!("copy:{game_title}"),
                "text": "📋",
                "hint": "Copy game title"
            }),
        ]);
        let mut about = vec![title_row];
        for key in ["tagline", "description"] {
            if !text(first, key).is_empty() { about.push(label(text(first, key))); }
        }
        let facts: Vec<&str> = ["publisher", "genre", "releaseDate"].into_iter().map(|k| text(first, k)).filter(|v| !v.is_empty()).collect();
        if !facts.is_empty() { about.push(styled(facts.join(" · "), "weak")); }

        let mut top = Vec::new();
        if let Some(src) = cover(first) { top.push(json!({"type":"image","src":src,"width":220.0,"height":220.0})); }
        top.push(json!({"type":"column","children":about}));

        let mut header_row = vec![button("back", "← Browse")];
        if self.mode != Mode::Zero {
            header_row.push(button(format!("favorite:{game}"), if favourite { "★ Remove favourite" } else { "☆ Favourite" }));
        }
        widgets.push(row(header_row));
        widgets.push(row(top));

        // Download Options Dialog / Section (matching Screenshot 1)
        let mut sheet = vec![heading("Download options")];

        for r in releases.iter().filter(|r| !text(r, "notes").is_empty() || !text(r, "requiredFirmware").is_empty()) {
            let mut parts = Vec::new();
            if !text(r, "notes").is_empty() { parts.push(text(r, "notes").to_owned()); }
            if !text(r, "requiredFirmware").is_empty() { parts.push(format!("Required firmware: {}", text(r, "requiredFirmware"))); }
            sheet.push(styled(format!("{}: {}", or(text(r, "provider"), text(r, "sourceId")), parts.join(" · ")), "small"));
        }

        // 1. Release Option Panel Cards ("Version" / options)
        sheet.push(styled("Version", "weak"));
        let mut choice_cards = Vec::new();
        for (i, r) in releases.iter().enumerate() {
            let is_selected = i == chosen_idx;
            let provider = or(text(r, "provider"), or(text(r, "sourceId"), "Unknown"));
            let format_str = format!("{} · {} · {}", release_format(r), or(text(r, "region"), "Region unknown"), size(number(r, "sizeBytes")));
            let version_str = format!("{} · Version {}", or(text(r, "titleId"), ""), or(text(r, "version"), "01.001.001")).trim_matches(' ').trim_start_matches('·').trim().to_owned();
            let fw_str = if !text(r, "requiredFirmware").is_empty() {
                format!("Required firmware: {}", text(r, "requiredFirmware"))
            } else {
                String::new()
            };

            // The whole panel is the choice: a click anywhere on it picks the
            // release, and the picked one has the accent border.
            let mut card_children = vec![styled(provider, "strong"), styled(format_str, "weak")];
            if !version_str.is_empty() { card_children.push(styled(version_str, "weak")); }
            if !fw_str.is_empty() { card_children.push(styled(fw_str, "weak")); }

            let card_widget = json!({
                "type": "card",
                "id": format!("release:{i}"),
                "selected": is_selected,
                "width": 240.0,
                "children": [{
                    "type": "column",
                    "children": card_children
                }]
            });
            choice_cards.push(card_widget);
        }
        sheet.push(json!({"type":"list","id":"release","row_height":125.0,"item_width":250.0,"rows":choice_cards,"more":false}));

        // 2. "Save to" selector
        let locations = self.locations();
        if self.mode == Mode::Local {
            sheet.push(styled(format!("Saved to {}; an archive is unpacked there.", or(&self.download_dir(), "the download folder")), "small"));
        } else {
            sheet.push(self.storage_select(if self.mode == Mode::Zero { "Save to" } else { "Shared library destination" }, &locations));
            sheet.push(styled(if self.mode == Mode::Zero {
                "Downloads to this computer and keeps it in the download folder. Send it to your PS5 later from Downloads."
            } else {
                "Downloads directly to your PS5 storage location."
            }, "small"));
        }

        // 3. "Download using" selector (Original source vs TorBox)
        let debrid = self.account("debrid");
        let delivery_choice = self.detail_delivery.as_deref().unwrap_or(if self.prefers_torbox() { "torbox" } else { "direct" });
        let is_torbox = delivery_choice == "torbox";

        let provider_name = or(text(release, "provider"), or(text(release, "sourceId"), "Original source"));
        sheet.push(heading("Download using"));
        sheet.push(row(vec![
            json!({"type":"button","id":"delivery:direct","text":"Original source","primary":!is_torbox}),
            json!({"type":"button","id":"delivery:torbox","text":"TorBox","primary":is_torbox}),
        ]));
        // Legacy select widget for automated tests looking for "delivery" select ID
        sheet.push(select("delivery", "Download using", delivery_choice, pairs(&[("direct", "Direct"), ("torbox", "TorBox")])));

        if is_torbox {
            sheet.push(styled(if debrid["connected"] == true || self.context["torbox"] == true {
                "Uses your TorBox account. Follow progress in Downloads."
            } else {
                "Connect TorBox in Download settings first."
            }, "small"));
        } else {
            sheet.push(styled(format!("Uses {provider_name} directly."), "small"));
        }

        // 4. Instructions box ("Vikingfile: start here") if browser verification is needed for original source
        let browser_available = is_browser_provider(release);
        let use_browser = self.mode != Mode::Local && browser_available && !is_torbox;

        // Standalone downloads have no browser of their own: the host's page
        // opens in the user's browser.
        let own_browser = self.mode == Mode::Local && browser_available && !is_torbox && text(release, "url").starts_with("https://");
        if own_browser {
            let waiting = self.page_wait.is_some();
            let window = self.context["download_page"] == true;
            let mut steps = vec![heading(&format!("{provider_name}: start here"))];
            if waiting {
                steps.push(styled(format!("The {provider_name} page is open in its own window. Complete the verification there and start the download: the window closes by itself and the download appears in Downloads."), "small"));
                steps.push(styled("Closing the window yourself queues nothing.", "small"));
            } else if window {
                steps.push(styled(format!("1. Select Open download page: {provider_name} opens in a window."), "small"));
                steps.push(styled("2. Complete the verification there and start the download.", "small"));
                steps.push(styled("3. The window closes by itself and the download appears in Downloads with its progress. Nothing is queued if no download starts.", "small"));
            } else {
                steps.push(styled(format!("1. Select Open download page: {provider_name} opens in your browser."), "small"));
                steps.push(styled("2. Complete the verification there and start the download, or copy the file's link.", "small"));
                steps.push(styled("3. A copied link goes in Downloads, under Add download. TorBox, chosen above, fetches the file for you instead.", "small"));
            }
            sheet.push(card(steps));
        }

        if use_browser {
            let mut steps = vec![
                heading(&format!("{provider_name}: start here")),
                styled("1. Choose where to save, then select Open download page.", "small"),
                styled(format!("2. Complete verification on {provider_name}, then wait. Orbit Zero captures the download link and returns automatically."), "small"),
                styled("3. Open Downloads to follow progress once the file has been checked.", "small"),
            ];
            let src_lower = text(release, "sourceId").to_lowercase();
            if src_lower.contains("viking") || src_lower.contains("akira") {
                steps.push(button("account:viking-account", &format!("{provider_name} account")));
            }
            sheet.push(card(steps));
        }

        // 5. Bottom Action Button
        let action_btn_id = if use_browser || own_browser { "provider" } else { "download" };
        let action_label = if use_browser || own_browser { "Open download page" } else { "Download" };
        let mut start_row = vec![primary(action_btn_id, action_label, !locations.is_empty())];
        if self.mode == Mode::Console {
            start_row.push(enabled("provider", "Open provider verification on server", !locations.is_empty() && self.browser["available"] == true));
        } else if use_browser && !locations.is_empty() {
            start_row.push(button("download", "Download directly"));
        }
        sheet.push(row(start_row));

        if locations.is_empty() {
            sheet.push(styled(if self.mode == Mode::Zero {
                "Orbit Zero offers no destination yet."
            } else {
                "No shared destination. Configure a matching Orbit drive or mounted-folder mapping in Config."
            }, "error"));
        }

        widgets.push(card(sheet));
    }

    fn job_total_size(&self, job: &Value) -> f64 {
        let total = number(job, "total");
        if total > 0.0 {
            return total;
        }
        let game_id = text(job, "gameId");
        if !game_id.is_empty() {
            if let Some((_, releases)) = self.groups.iter().find(|(g, _)| g == game_id) {
                if let Some(s) = releases.iter().find_map(|r| r["sizeBytes"].as_f64()).filter(|s| *s > 0.0) {
                    return s;
                }
            }
        }
        0.0
    }

    fn downloads_page(&self, widgets: &mut Vec<Value>) {
        if self.mode == Mode::Zero { return self.zero_downloads_page(widgets); }
        if self.mode == Mode::Local { return self.local_downloads_page(widgets); }
        let locations = self.locations();
        widgets.push(card(vec![
            row(vec![input(self.used("download_link"), "Direct HTTPS link / replacement link", "", 420.0), enabled("add-link", "Add download", !locations.is_empty())]),
            self.storage_select("Shared destination", &locations),
        ]));
        for item in list(&self.links["items"], &[]) {
            widgets.push(styled(format!("{}: {} {}", text(item, "filename"), text(item, "state"), text(item, "message")), "small"));
        }
        if let Some((action, _)) = &self.confirm {
            widgets.push(card(vec![
                label(if action == "cancel-delete" { "Cancel this download and delete its partial file? This cannot be undone." } else { "Remove this download from the list? Completed game files are kept." }),
                row(vec![primary("confirm", "Confirm", true), button("dismiss", "Go back")]),
            ]));
        }
        widgets.push(select("download_group", "Show", &self.download_group, pairs(&[("All", "All"), ("Active", "Active"), ("Finished", "Finished"), ("Failed", "Failed"), ("Cancelled", "Cancelled")])));
        let jobs: Vec<&Value> = self.jobs.iter().filter(|j| {
            match self.download_group.as_str() {
                "All" => true,
                "Finished" => text(j, "status") == "complete",
                "Failed" => text(j, "status") == "error",
                "Cancelled" => text(j, "status") == "cancelled",
                _ => !TERMINAL.contains(&text(j, "status")),
            }
        }).collect();
        let offset = self.download_offset.min(jobs.len().saturating_sub(1) / PAGE_SIZE * PAGE_SIZE);
        for job in jobs.iter().skip(offset).take(PAGE_SIZE) {
            let (id, status) = (text(job, "id"), or(text(job, "status"), "unknown"));
            let act = |action: &str, label: &str| button(format!("job:{action}:{id}"), label);
            let raw_received = number(job, "received");
            let raw_total = self.job_total_size(job);
            let total = if raw_total > 0.0 { raw_total } else { raw_received };
            let received = if total > 0.0 { raw_received.min(total) } else { raw_received };
            let done = if total > 0.0 && received > 0.0 {
                (received / total).min(1.0)
            } else if status == "complete" && received > 0.0 {
                1.0
            } else {
                number(job, "progress").clamp(0.0, 1.0)
            };
            let amount = if total > 0.0 && received > 0.0 {
                format!("{} / {} · {:.0}%", size(received), size(total), done * 100.0)
            } else if received > 0.0 {
                format!("{} downloaded", size(received))
            } else if status == "complete" {
                "Finished".to_string()
            } else if status == "error" {
                "Failed".to_string()
            } else {
                "0.00 GB".to_string()
            };
            let mut about = vec![
                heading(or(or(text(job, "title"), text(job, "filename")), "Download")),
                styled(format!("{status} · {} · {} · {}/s", text(job, "filename"), or(text(job, "delivery"), "direct"), size(number(job, "speed"))), "weak"),
                json!({"type":"progress","value":done,"text":amount}),
            ];
            if status == "extracting" || number(job, "extracted") > 0.0 || number(job, "extractTotal") > 0.0 {
                let extracted = number(job, "extracted");
                let extract_total = if number(job, "extractTotal") > 0.0 {
                    number(job, "extractTotal")
                } else {
                    total
                };
                let x_done = if extract_total > 0.0 && extracted > 0.0 {
                    (extracted / extract_total).min(1.0)
                } else if extracted > 0.0 {
                    0.5
                } else {
                    0.0
                };
                let x_amount = if extract_total > 0.0 && extracted > 0.0 {
                    format!("Unpacking · Unpacked so far: {} / {} · {:.0}%", size(extracted), size(extract_total), x_done * 100.0)
                } else if extracted > 0.0 {
                    format!("Unpacking · Unpacked so far: {}", size(extracted))
                } else {
                    "Unpacking…".to_string()
                };
                about.push(json!({"type":"progress","value":x_done,"text":x_amount}));
            }
            for key in ["error", "verification"] {
                if !text(job, key).is_empty() { about.push(styled(text(job, key), if key == "error" { "error" } else { "small" })); }
            }
            let mut controls = Vec::new();
            if ["queued", "downloading", "retrying"].contains(&status) { controls.push(act("pause", "Pause")); }
            if ["paused", "cancelled"].contains(&status) { controls.push(act("resume", "Resume")); }
            if status == "error" { controls.push(act("retry", "Retry")); }
            if !["complete", "cancelled"].contains(&status) {
                controls.push(act("cancel", "Cancel, keep partial"));
                controls.push(act("cancel-delete", "Cancel, delete partial…"));
            }
            if TERMINAL.contains(&status) { controls.push(act("forget", "Remove from Downloads…")); }
            if ["queued", "retrying", "waiting-extraction"].contains(&status) {
                controls.push(act("move-up", "↑ Move up"));
                controls.push(act("move-down", "↓ Move down"));
            }
            if job["canReplaceLink"] == true { controls.push(act("replace-link", "Use replacement link")); }
            if job["canRefreshLink"] == true { controls.push(act("refresh-link", "Refresh link")); }
            if job["canEnterArchivePassword"] == true {
                about.push(secret(self.secret("archive_password"), "Archive password"));
                controls.push(act("archive-password", "Retry extraction"));
            }
            if status == "complete" {
                match local_job_path(job, &locations) {
                    Some(path) => {
                        if is_package(&path) && !self.path_in_library(&path) { controls.push(json!({"type":"button","id":format!("job:install-local:{id}"),"text":"Install in NitroLeaps","primary":true})); }
                        about.push(styled(format!("Shared file: {path}"), "mono"));
                    }
                    None => about.push(styled("This job has no accessible shared-library mapping.", "small")),
                }
            }
            about.push(row(controls));
            let picture = self.groups.iter().find(|(g, _)| g == text(job, "gameId") && !g.is_empty()).and_then(|(_, r)| cover(&r[0]));
            widgets.push(card(match picture {
                Some(src) => vec![row(vec![json!({"type":"image","src":src,"width":90.0,"height":90.0}), json!({"type":"column","children":about})])],
                None => about,
            }));
        }
        if jobs.is_empty() { widgets.push(label("No downloads in this group.")); }
        widgets.push(row(vec![enabled("jobs-previous", "Previous", offset > 0), enabled("jobs-next", "Next", offset + PAGE_SIZE < jobs.len())]));
    }

    /// The server and which of its drives are library folders here.
    fn config_page(&self, widgets: &mut Vec<Value>) {
        if self.mode == Mode::Local { return self.local_config_page(widgets); }
        let zero = self.mode == Mode::Zero;
        let state = if !zero { "Not in use: NitroLeaps talks to a PS5 directly." }
            else if !self.zero_token.is_empty() && self.offline.is_empty() && self.system["apiVersion"].is_number() { "Connected." }
            else if !self.zero_token.is_empty() { "Connected before; Orbit Zero does not answer now. Is it running?" }
            else if self.zero_request.is_some() { "Waiting for your approval in Orbit Zero: Settings → Devices → Connected apps → NitroLeaps." }
            else if self.zero_auto { "Not connected yet. NitroLeaps keeps asking Orbit Zero by itself." }
            else { "Not connected." };
        let mut orbit = vec![heading("Orbit Zero"), label(state)];
        if zero && !self.zero_token.is_empty() && self.system["apiVersion"].is_number() {
            orbit.push(label(format!("Your PS5: {}", if self.system["ps5Connected"] == true { "connected" } else { "not connected (set it up in Orbit Zero)" })));
        }
        let mut buttons = vec![primary("zero-connect", if self.zero_token.is_empty() { "Connect to Orbit Zero" } else { "Connect again" }, true)];
        if zero && (!self.zero_token.is_empty() || self.zero_request.is_some()) { buttons.push(button("zero-disconnect", "Disconnect")); }
        buttons.push(button("local-connect", "Use standalone downloads instead"));
        orbit.push(row(buttons));
        if self.zero_token.is_empty() {
            orbit.push(styled("Orbit Zero lets another app in only when you say so, once: in Orbit Zero → Settings → Devices turn on \"Allow other apps\", then approve NitroLeaps under Connected apps. The catalogue then shows in Browse.", "small"));
        }
        widgets.push(card(orbit));
        if zero {
            let roots = crate::library_roots(&self.context);
            let mut library = vec![heading("Shared game library")];
            if self.zero_folder.is_empty() {
                library.push(label("Orbit Zero's download folder is not known yet: it shows here after its first download to this computer."));
            } else if roots.iter().any(|r| self.zero_folder == *r || self.zero_folder.starts_with(&format!("{}/", r.trim_end_matches('/')))) {
                library.push(label(format!("Orbit Zero downloads to {}", self.zero_folder)));
                library.push(styled("This folder is in your NitroLeaps library: finished games appear in Games by themselves.", "weak"));
            } else {
                library.push(label(format!("Orbit Zero downloads to {}", self.zero_folder)));
                library.push(styled("This folder is not in your NitroLeaps library yet, so finished games would not appear in Games.", "weak"));
                library.push(primary("add-folder", "Add this folder to the NitroLeaps library", true));
            }
         //   library.push(styled("To download somewhere else, choose the folder in Orbit Zero → Settings → Downloads; any NitroLeaps library folder works:", "small"));
         //   library.extend(roots.iter().map(|r| styled(r.clone(), "mono")));
            widgets.push(card(library));
            return;
        }
        let roots = crate::library_roots(&self.context);
        let mut library = vec![heading("Shared game library"), styled("NitroLeaps exports these folders automatically:", "weak")];
        library.extend(roots.iter().map(|r| styled(r.clone(), "mono")));
        library.push(label(format!("Default install folder: {}", or(text(&self.context, "games_dir"), "Not configured"))));
        let locations = self.locations();
        library.extend(locations.iter().map(|(drive, root)| label(format!("{} → {root}", or(text(drive, "label"), text(drive, "id"))))));
        if locations.is_empty() {
            library.push(styled("No Orbit storage path matches the library. Configure the server's storage path, or map an already-mounted share below.", "error"));
        }
        let drives: Vec<(String, String)> = list(&self.storage, &["locations", "items", "drives"]).iter()
            .map(|d| (text(d, "id").to_owned(), format!("{}: {}", or(text(d, "label"), text(d, "id")), text(d, "path")))).collect();
        let first_drive = drives.first().map(|d| d.0.clone()).unwrap_or_default();
        library.push(select("map_storage", "Orbit drive", &first_drive, drives));
        library.push(select("map_root", "Local mount of the same folder", roots.first().map_or("", String::as_str), roots.iter().map(|r| (r.clone(), r.clone())).collect()));
        library.push(styled("Only map folders that already refer to the same files. Mapping does not copy downloads between machines.", "small"));
        library.push(row(vec![button("map", "Use this shared-folder mapping"), button("unmap", "Clear mappings")]));
        widgets.push(card(library));
    }

    /// The sources and the accounts they use.
    fn accounts_page(&self, widgets: &mut Vec<Value>) {
        if self.mode == Mode::Local { return self.local_accounts_page(widgets); }
        if self.mode == Mode::Zero {
            widgets.push(card(vec![
                heading("Sources & accounts"),
                styled("This computer", "weak"),
                label("With Orbit Zero, the sources and the TorBox, Archive.org and Vikingfile accounts are set in Orbit Zero itself (Settings → Sources & accounts). It does not let other apps read or change them."),
                styled("Downloads started here use those accounts.", "weak"),
            ]));
        }
        widgets.push(styled("This computer", "weak"));
        if self.mode != Mode::Zero {
            let enabled_sources: Vec<&str> = list(&self.sources["enabled"], &[]).iter().filter_map(Value::as_str).collect();
            let mut sources = vec![heading("Sources")];
            for source in list(&self.sources["options"], &[]) {
                let id = text(source, "id");
                sources.push(json!({"type":"checkbox","id":format!("source:{id}"),"text":or(text(source, "label"), id),"value":enabled_sources.contains(&id)}));
            }
            sources.push(styled("Enable sources you intend to use. Provider access and account restrictions still apply.", "small"));
            sources.push(button("sources-save", "Save source selection"));
            widgets.push(card(sources));
        }

        let debrid = self.account("debrid");
        let mut torbox = vec![
            heading("TorBox"),
            styled("Connect TorBox to download supported links on this computer, then transfer them to your PS5.", "small"),
            styled("TorBox plan, host and file-size limits apply. Orbit does not purchase a plan or remove files from your TorBox account.", "small"),
            label(if !text(debrid, "error").is_empty() { text(debrid, "error") } else if debrid["connected"] == true { "TorBox connected" } else { "TorBox not connected" }),
            secret(self.secret("api_key"), "TorBox API key"),
            row(vec![button("account:debrid:connect", "Connect TorBox"), button("account:debrid:refresh", "Refresh account"), button("account:debrid:disconnect", "Disconnect")]),
            json!({"type":"checkbox","id":"always_torbox","text":"Always use TorBox","value":debrid["alwaysUseTorBox"] == true}),
            styled("Use TorBox for new downloads. Turn this off to choose Direct or TorBox.", "small"),
            styled("Your TorBox key is encrypted on this computer. It is never sent to your PS5 or a download provider.", "small"),
            button("account:debrid:preferences", "Save delivery preference"),
        ];
        for host in list(&debrid["hosts"], &[]) {
            torbox.push(styled(format!("{}: {}, file limit {}", text(host, "sourceId"), if host["available"] == true { "available" } else { "unavailable" }, size(number(host, "maxFileSize"))), "small"));
        }
        widgets.push(card(torbox));

        let archive = self.account("archive-account");
        let signed = if !text(archive, "error").is_empty() { text(archive, "error").to_owned() }
            else if archive["signedIn"] == true { format!("Signed in: {}", text(archive, "name")) } else { "Not signed in".to_owned() };
        widgets.push(card(vec![
            heading("Archive.org"),
            styled("Some Archive.org games only download for signed-in accounts. Sign in with your Archive.org account to download them.", "small"),
            label(signed),
            input("email", "Email", "", 260.0),
            secret(self.secret("password"), "Password"),
            styled("Orbit Zero sends these to Archive.org once and keeps only the sign-in on this computer, never your password.", "small"),
            styled("No account? Create one for free at archive.org.", "small"),
            row(vec![enabled("account:archive-account:sign-in", "Sign in", archive["busy"] != true), button("account:archive-account:sign-out", "Sign out")]),
        ]));

        let viking = self.account("viking-pass");
        let account = self.browser["vikingAccountAvailable"] == true;
        widgets.push(card(vec![
            heading("Vikingfile"),
            styled("Sign in once to use your Vikingfile account for computer downloads. Your PS5 has its own sign-in.", "small"),
            label(or(or(text(viking, "error"), text(viking, "state")), or(text(&self.browser, "vikingBrowserState"), "Not signed in"))),
            secret(self.secret("viking_pass"), "Vikingfile account hash"),
            styled("Vikingfile uses an account hash instead of an email and password. Enter it here, then complete verification on Vikingfile if asked.", "small"),
            row(vec![enabled("account:browser:viking-account", "Open account on server", account), enabled("account:browser:viking-check", "Check sign-in", account)]),
            label(or(or(text(viking, "error"), text(viking, "state")), "No saved pass")),
            row(vec![button("account:viking-pass:save", "Sign in"), button("account:viking-pass:check", "Check pass"), button("account:viking-pass:forget", "Sign out")]),
            styled("Orbit keeps the browser session on this computer. Premium benefits depend on your Vikingfile account.", "small"),
        ]));
    }

    /// What the plugin is connected to: Orbit Zero on this computer, or a PS5 directly.
    fn devices_page(&self, widgets: &mut Vec<Value>) {
        let zero = self.mode == Mode::Zero;
        let state = if !zero { "Not in use: NitroLeaps talks to your PS5 directly." }
            else if !self.zero_token.is_empty() && self.offline.is_empty() && self.system["apiVersion"].is_number() { "Connected." }
            else if !self.zero_token.is_empty() { "Connected before; Orbit Zero does not answer now." }
            else if self.zero_request.is_some() { "Waiting for your approval in Orbit Zero." }
            else { "Not connected." };
        let mut orbit = vec![heading("Orbit Zero on this computer"), label(state)];
        if zero && !self.zero_token.is_empty() {
            orbit.push(label(format!("Your PS5: {}", if self.system["ps5Connected"] == true { "connected" } else { "not connected" })));
            orbit.push(styled("The PS5's IP address and Orbit port are set in Orbit Zero → Settings → Devices.", "small"));
        }
        orbit.push(input("zero_port", "Orbit Zero port", &self.zero_port.to_string(), 90.0));
        let mut buttons = vec![primary("zero-connect", if self.zero_token.is_empty() { "Connect to Orbit Zero" } else { "Connect again" }, true)];
        if zero && (!self.zero_token.is_empty() || self.zero_request.is_some()) { buttons.push(button("zero-disconnect", "Disconnect")); }
        orbit.push(row(buttons));
        orbit.push(heading("Connected apps"));
        orbit.push(styled(format!("Orbit Zero decides which apps may use it. In Orbit Zero → Settings → Devices turn on \"Allow other apps\", press Connect to Orbit Zero here, then approve NitroLeaps under Connected apps there. Port {ZERO_PORT} unless you changed it."), "small"));
        widgets.push(card(orbit));

        let (address, port) = self.server.strip_prefix("http://").and_then(|rest| rest.rsplit_once(':')).filter(|_| self.configured).unwrap_or(("", "34177"));
        let ps5 = if zero { "Not in use: NitroLeaps talks to Orbit Zero." }
            else if self.system["paired"] == true && self.offline.is_empty() { "Connected." }
            else if self.system.get("paired").is_some() { "Reached; not paired yet." }
            else { "Not connected." };
        widgets.push(card(vec![
            heading("Your PS5"),
            label(ps5),
            input("ps5_address", "PS5 IP address", address, 180.0),
            input("ps5_port", "Orbit port", port, 90.0),
            secret(self.secret("token"), "Existing pairing token (optional)"),
            primary("console-connect", "Connect to Orbit", true),
            row(vec![secret(self.secret("pair_code"), "Pairing code"), enabled("pair", "Pair", !zero)]),
            styled(if self.token.is_empty() { "Not paired." } else { "A pairing token is saved." }, "small"),
            styled("Connects to the Orbit Store service running on the PS5, without Orbit Zero. Downloads then run on the PS5.", "small"),
        ]));
    }

    /// Browse with Orbit Zero: it searches, filters and pages the catalogue.
    fn zero_browse_page(&self, widgets: &mut Vec<Value>) {
        if self.zero_token.is_empty() {
            widgets.push(label("Connect NitroLeaps to Orbit Zero in Config to see the catalogue."));
            return;
        }
        let f = &self.filters;
        let choice = |key: &str, options: Vec<(String, String)>| select(&format!("filter:{key}"), "", &filter_text(f, key), options);
        let size_options = pairs(&[
            ("120", "Card size: Small (120px)"),
            ("150", "Card size: Medium (150px)"),
            ("180", "Card size: Large (180px)"),
            ("220", "Card size: X-Large (220px)"),
            ("260", "Card size: Max (260px)"),
        ]);
        let current_size = format!("{:.0}", self.card_size);

        widgets.push(row(vec![
            input("query", "Search", text(f, "query"), 280.0),
            button("apply", "Search"),
            choice("platform", pairs(&[("", "All platforms"), ("ps5", "PS5"), ("ps4", "PS4")])),
            choice("source", any("All sources", self.choices.sources.iter().cloned())),
            choice("format", any("All formats", self.choices.formats.iter().cloned())),
            select("filter:card_size", "", &current_size, size_options.clone()),
            button("reset", "Reset filters"),
        ]));
        widgets.push(styled(format!("{} games by title · {} shown, more as you scroll", self.zero_total, self.matches.len()), "weak"));
        let card_row_height = self.card_size + 86.0;
        let cards: Vec<Value> = self.matches.iter().map(|m| {
            let (game, rows) = &self.groups[m.group];
            let first = &rows[0];
            let mut facts = vec![or(text(first, "platform"), "ps5").to_uppercase()];
            if m.size.is_finite() { facts.push(size(m.size)); }
            if rows.len() > 1 { facts.push(format!("{} options", rows.len())); }
            game_card(game, or(text(first, "title"), game), &facts.join(" · "), cover(first), self.card_size, vec![])
        }).collect();
        if cards.is_empty() { widgets.push(label(if self.zero_loaded.is_none() { "Loading the catalogue…" } else { "No game passes these filters." })); }
        widgets.push(game_list(self.list_id(), cards, card_row_height, self.zero_seen < self.zero_total));
    }

    /// Downloads with Orbit Zero: to this computer, or on their way to the PS5.
    fn zero_downloads_page(&self, widgets: &mut Vec<Value>) {
        if self.zero_token.is_empty() {
            widgets.push(label("Connect NitroLeaps to Orbit Zero in Config to see its downloads."));
            return;
        }
        let drives: Vec<(String, String)> = self.locations().iter().filter(|(d, _)| text(d, "type") == "ps5")
            .map(|(d, name)| (text(d, "id").to_owned(), format!("{name} ({} free)", size(number(d, "freeBytes"))))).collect();
        widgets.push(row(vec![
            select("download_group", "Show", &self.download_group, pairs(&[("All", "All"), ("Active", "Active"), ("Finished", "Finished"), ("Failed", "Failed"), ("Cancelled", "Cancelled")])),
            select("send_drive", "Send to PS5 drive", drives.first().map_or("", |d| d.0.as_str()), drives.clone()),
        ]));
        let jobs: Vec<&Value> = self.jobs.iter().filter(|j| {
            match self.download_group.as_str() {
                "All" => true,
                "Finished" => text(j, "status") == "complete",
                "Failed" => text(j, "status") == "error",
                "Cancelled" => text(j, "status") == "cancelled",
                _ => !TERMINAL.contains(&text(j, "status")),
            }
        }).collect();
        let offset = self.download_offset.min(jobs.len().saturating_sub(1) / PAGE_SIZE * PAGE_SIZE);
        for job in jobs.iter().skip(offset).take(PAGE_SIZE) {
            let (id, status) = (text(job, "id"), or(text(job, "status"), "unknown"));
            let act = |action: &str, label: &str| button(format!("job:{action}:{id}"), label);
            let raw_received = number(job, "received");
            let raw_total = self.job_total_size(job);
            let total = if raw_total > 0.0 { raw_total } else { raw_received };
            let received = if total > 0.0 { raw_received.min(total) } else { raw_received };
            let done = if total > 0.0 && received > 0.0 {
                (received / total).min(1.0)
            } else if status == "complete" && received > 0.0 {
                1.0
            } else {
                0.0
            };
            let amount = if total > 0.0 && received > 0.0 {
                format!("{} / {} · {:.0}%", size(received), size(total), done * 100.0)
            } else if received > 0.0 {
                format!("{} downloaded", size(received))
            } else if status == "complete" {
                "Finished".to_string()
            } else if status == "error" {
                "Failed".to_string()
            } else {
                "0.00 GB".to_string()
            };
            let place = if job["onPs5"] == true { "Download on the PS5" } else if job["toPs5"] == true { "Download to computer, then to the PS5" } else { "Download to computer" };
            let mut about = vec![
                heading(or(text(job, "title"), "Download")),
                styled(format!("{place} · {status} · {} · {}/s", or(text(job, "delivery"), "direct"), size(number(job, "speed"))), "weak"),
                json!({"type":"progress","value":done,"text":amount}),
            ];
            if job["toPs5"] == true && job["onPs5"] != true && number(job, "sendTotal") > 0.0 {
                about.push(json!({"type":"progress","value":(number(job, "sent") / number(job, "sendTotal")).min(1.0),
                    "text":format!("Sent to PS5: {} · {}/s", size(number(job, "sent")), size(number(job, "sendSpeed")))}));
            }
            if !text(job, "error").is_empty() { about.push(styled(text(job, "error"), "error")); }
            let mut controls = Vec::new();
            if !TERMINAL.contains(&status) && status != "paused" { controls.push(act("pause", "Pause")); }
            if status == "paused" { controls.push(act("resume", "Resume")); }
            if status == "error" { controls.push(act("retry", "Retry")); }
            if status == "complete" && job["onPs5"] != true {
                if let Some(path) = self.zero_files[id].as_str() {
                    if is_package(&path) && !self.path_in_library(&path) { controls.push(json!({"type":"button","id":format!("job:install-local:{id}"),"text":"Install in NitroLeaps","primary":true})); }
                    about.push(styled(format!("Kept on this computer: {path}"), "mono"));
                }
                if job["toPs5"] != true { controls.push(enabled(format!("job:send:{id}"), "Send to PS5", !drives.is_empty())); }
            }
            about.push(row(controls));
            let picture = self.groups.iter().find(|(g, _)| g == text(job, "gameId") && !g.is_empty()).and_then(|(_, r)| cover(&r[0]));
            widgets.push(card(match picture {
                Some(src) => vec![row(vec![json!({"type":"image","src":src,"width":90.0,"height":90.0}), json!({"type":"column","children":about})])],
                None => about,
            }));
        }
        if jobs.is_empty() { widgets.push(label("No downloads in this group.")); }
        widgets.push(row(vec![enabled("jobs-previous", "Previous", offset > 0), enabled("jobs-next", "Next", offset + PAGE_SIZE < jobs.len())]));
        widgets.push(styled("To cancel a download or remove it from the list, use Orbit Zero: it does not offer that to other apps.", "small"));
    }

    /// Standalone mode: the downloads the plugin runs itself.
    fn local_downloads_page(&self, widgets: &mut Vec<Value>) {
        let torbox = self.context["torbox"] == true;
        widgets.push(card(vec![
            row(vec![input(self.used("download_link"), "Link (https, magnet or .torrent)", "", 420.0), input(self.used("link_title"), "Title (optional)", "", 200.0)]),
            row(vec![
                select("delivery", "Download using", if self.prefers_torbox() { "torbox" } else { "direct" }, pairs(&[("direct", "Direct"), ("torbox", "TorBox")])),
                primary("add-link", "Add download", true),
            ]),
            styled(format!("Saved to {}. Archives (zip, 7z, rar, tar) are unpacked when they arrive. {}", or(&self.download_dir(), "the download folder"),
                if torbox { "Magnets and torrents go through your TorBox account." } else { "Magnets, torrents and TorBox delivery need your TorBox API key on the Plugins page of NitroLeaps." }), "small"),
        ]));
        widgets.push(select("download_group", "Show", &self.download_group, pairs(&[("All", "All"), ("Active", "Active"), ("Finished", "Finished"), ("Failed", "Failed"), ("Cancelled", "Cancelled")])));
        let jobs: Vec<&Value> = self.jobs.iter().filter(|j| {
            match self.download_group.as_str() {
                "All" => true,
                "Finished" => text(j, "status") == "complete",
                "Failed" => text(j, "status") == "error",
                "Cancelled" => text(j, "status") == "cancelled",
                _ => !TERMINAL.contains(&text(j, "status")),
            }
        }).collect();
        let offset = self.download_offset.min(jobs.len().saturating_sub(1) / PAGE_SIZE * PAGE_SIZE);
        for job in jobs.iter().skip(offset).take(PAGE_SIZE) {
            let (id, status) = (text(job, "id"), text(job, "status"));
            let act = |action: &str, label: &str| button(format!("job:{action}:{id}"), label);
            let raw_received = number(job, "received");
            let raw_total = self.job_total_size(job);
            let total = if raw_total > 0.0 { raw_total } else { raw_received };
            let received = if total > 0.0 { raw_received.min(total) } else { raw_received };
            let on_torbox = status == "torbox";
            let state = match status {
                "queued" => "Waiting for a free slot".to_owned(),
                "torbox" if job["torboxId"].is_null() => "Sending to TorBox".to_owned(),
                "torbox" => format!("TorBox is fetching it{}", if text(job, "phase").is_empty() { String::new() } else { format!(" ({})", text(job, "phase")) }),
                "linking" => "Asking TorBox for the link".to_owned(),
                "downloading" => "Downloading".to_owned(),
                "extracting" => "Unpacking".to_owned(),
                "paused" => "Paused".to_owned(),
                "complete" => "Finished".to_owned(),
                "cancelled" => "Cancelled".to_owned(),
                _ => "Failed".to_owned(),
            };
            let mut facts = vec![state, if text(job, "delivery") == "torbox" { "TorBox".to_owned() } else { "Direct".to_owned() }];
            if !text(job, "filename").is_empty() { facts.push(text(job, "filename").to_owned()); }
            if on_torbox && number(job, "speed") > 0.0 { facts.push(format!("{:.1} MB/s", number(job, "speed") / 1e6)); }
            let done = if total > 0.0 && received > 0.0 {
                (received / total).min(1.0)
            } else if status == "complete" && received > 0.0 {
                1.0
            } else {
                0.0
            };
            let amount = if total > 0.0 && received > 0.0 {
                format!("{} / {} · {:.0}%", size(received), size(total), done * 100.0)
            } else if received > 0.0 {
                format!("{} downloaded", size(received))
            } else if status == "complete" {
                "Finished".to_string()
            } else if status == "error" {
                "Failed".to_string()
            } else {
                "0.00 GB".to_string()
            };
            let mut about = vec![
                heading(or(text(job, "title"), "Download")),
                styled(facts.join(" · "), "weak"),
                json!({"type":"progress","value":done,"text":if on_torbox { format!("On TorBox: {amount}") } else { amount }}),
            ];
            if status == "extracting" {
                let extracted = number(job, "extracted");
                let extract_total = if number(job, "extractTotal") > 0.0 {
                    number(job, "extractTotal")
                } else {
                    total
                };
                let x_done = if extract_total > 0.0 && extracted > 0.0 {
                    (extracted / extract_total).min(1.0)
                } else if extracted > 0.0 {
                    0.5
                } else {
                    0.0
                };
                let x_amount = if extract_total > 0.0 && extracted > 0.0 {
                    format!("Unpacking · Unpacked so far: {} / {} · {:.0}%", size(extracted), size(extract_total), x_done * 100.0)
                } else if extracted > 0.0 {
                    format!("Unpacking · Unpacked so far: {}", size(extracted))
                } else {
                    "Unpacking…".to_string()
                };
                about.push(json!({"type":"progress","value":x_done,"text":x_amount}));
            }
            if !text(job, "error").is_empty() { about.push(styled(text(job, "error"), "error")); }
            let mut controls = Vec::new();
            if ["queued", "torbox", "linking", "downloading"].contains(&status) { controls.push(act("pause", "Pause")); }
            if ["paused", "cancelled"].contains(&status) { controls.push(act("resume", "Resume")); }
            if status == "error" {
                let retry_label = if is_archive(text(job, "path")) { "Retry unpacking" } else { "Retry" };
                controls.push(act("retry", retry_label));
            }
            if self.can_refresh_link(job) {
                if self.job_page(job).is_none() {
                    about.push(input(format!("refresh-page:{id}"), "Original download page for this file", "", 460.0));
                    about.push(styled("This download has no saved source page. Paste its original file page to retrieve a fresh URL.", "small"));
                }
                controls.push(json!({"type":"button","id":format!("job:refresh-link:{id}"),"text":"Refresh link","hint":"Opens the download page again to get a new link; what was downloaded is kept"}));
            }
            if status == "error" && job["askPassword"] == true {
                about.push(secret(self.secret("archive_password"), "Archive password"));
                controls.push(act("archive-password", "Unpack with this password"));
            }
            if !TERMINAL.contains(&status) { controls.push(json!({"type":"button","id":format!("job:cancel:{id}"),"text":"Cancel","hint":"Stops it; what was downloaded stays in the download folder"})); }
            // A paused download runs nothing, so it can go as an ended one can.
            if TERMINAL.contains(&status) || status == "paused" {
                let hint = if status == "complete" { "What was downloaded stays in the download folder" }
                    else if self.context["delete"] == true { "Deletes what was downloaded of it" } else { "Files stay in the download folder" };
                controls.push(json!({"type":"button","id":format!("job:forget:{id}"),"text":"Remove from the list","hint":hint}));
            }
            let (output, file) = (text(job, "output"), text(job, "path"));
            if status == "complete" {
                if is_package(output) && !self.path_in_library(output) { controls.push(json!({"type":"button","id":format!("job:install-local:{id}"),"text":"Install in NitroLeaps","primary":true})); }
                controls.push(act("open", "Show folder"));
                about.push(styled(output, "mono"));
                if is_archive(file) && output != file && job["archiveDeleted"] != true { about.push(styled(format!("The archive is kept as {file}; delete it when you no longer need it."), "small")); }
            } else if !file.is_empty() {
                controls.push(act("open", "Show folder"));
            }
            about.push(row(controls));
            let picture = self.groups.iter().find(|(g, _)| g == text(job, "gameId") && !g.is_empty()).and_then(|(_, r)| cover(&r[0]));
            widgets.push(card(match picture {
                Some(src) => vec![row(vec![json!({"type":"image","src":src,"width":90.0,"height":90.0}), json!({"type":"column","children":about})])],
                None => about,
            }));
        }
        if jobs.is_empty() { widgets.push(label("No downloads in this group.")); }
        widgets.push(row(vec![enabled("jobs-previous", "Previous", offset > 0), enabled("jobs-next", "Next", offset + PAGE_SIZE < jobs.len())]));
    }

    /// Standalone mode: the user's catalogues and their TorBox account.
    fn local_accounts_page(&self, widgets: &mut Vec<Value>) {
        let mut catalogues = vec![heading("Catalogues"), styled("A catalogue is a JSON file at an https address that lists downloads you may fetch: your own files, homebrew, anything free to share. The README describes its format.", "small")];
        for catalogue in &self.catalogues {
            let state = if !catalogue.loaded { "reading…".to_owned() } else if !catalogue.error.is_empty() { catalogue.error.clone() } else { format!("{} downloads", catalogue.releases.len()) };
            catalogues.push(row(vec![
                label(format!("{}: {state}", or(&catalogue.name, "Catalogue"))),
                json!({"type":"button","id":format!("catalogue-remove:{}", catalogue.key),"text":"Remove","hint":"Its downloads already in the list stay"}),
            ]));
            catalogues.push(styled(catalogue.url.clone(), "mono"));
        }
        if self.catalogues.is_empty() { catalogues.push(label("No catalogue yet.")); }
        catalogues.push(row(vec![input(self.used("catalogue_url"), "Catalogue address", "", 420.0), primary("catalogue-add", "Add catalogue", true)]));
        widgets.push(card(catalogues));

        let state = if self.context["torbox"] != true { "No TorBox key is set. Paste yours on the Plugins page of NitroLeaps; this plugin never sees it." }
            else if self.torbox_error.is_empty() { "Your TorBox key is set in NitroLeaps." } else { "Your TorBox key is set, but TorBox did not accept the last call:" };
        let mut torbox = vec![heading("TorBox"), label(state)];
        if self.context["torbox"] == true && !self.torbox_error.is_empty() { torbox.push(styled(self.torbox_error.clone(), "error")); }
        torbox.push(json!({"type":"checkbox","id":"always_torbox","text":"Offer TorBox first when starting a download","value":self.always_torbox}));
        torbox.push(button("torbox-pref", "Save"));
        torbox.push(styled("TorBox fetches magnets, torrents and links on its servers; the result is then downloaded here.", "small"));
        widgets.push(card(torbox));

        let archive = self.account("archive-account");
        let signed = if !text(archive, "error").is_empty() { text(archive, "error").to_owned() }
            else if archive["signedIn"] == true { format!("Signed in: {}", text(archive, "name")) } else { "Not signed in".to_owned() };
        widgets.push(card(vec![
            heading("Archive.org"),
            styled("Some Archive.org games only download for signed-in accounts. Sign in with your Archive.org account to download them.", "small"),
            label(signed),
            input("email", "Email", "", 260.0),
            secret(self.secret("password"), "Password"),
            styled("Orbit Zero sends these to Archive.org once and keeps only the sign-in on this computer, never your password.", "small"),
            styled("No account? Create one for free at archive.org.", "small"),
            row(vec![enabled("account:archive-account:sign-in", "Sign in", archive["busy"] != true), button("account:archive-account:sign-out", "Sign out")]),
        ]));

        let viking = self.account("viking-pass");
        let account = self.browser["vikingAccountAvailable"] == true;
        widgets.push(card(vec![
            heading("Vikingfile"),
            styled("Sign in once to use your Vikingfile account for computer downloads. Your PS5 has its own sign-in.", "small"),
            label(or(or(text(viking, "error"), text(viking, "state")), or(text(&self.browser, "vikingBrowserState"), "Not signed in"))),
            secret(self.secret("viking_pass"), "Vikingfile account hash"),
            styled("Vikingfile uses an account hash instead of an email and password. Enter it here, then complete verification on Vikingfile if asked.", "small"),
            row(vec![button("account:viking-pass:save", "Sign in"), enabled("account:browser:viking-check", "Check sign-in", account), button("account:viking-pass:forget", "Sign out")]),
            styled("Orbit keeps the browser session on this computer. Premium benefits depend on your Vikingfile account.", "small"),
        ]));
    }

    /// Standalone mode: where downloads go, and the optional Orbit connection.
    fn local_config_page(&self, widgets: &mut Vec<Value>) {
        let folders: Vec<(String, String)> = self.library_folders().into_iter().map(|f| (f.clone(), f)).collect();
        let mut lines = vec![heading("Standalone downloads")];
        if !folders.is_empty() { lines.push(select("download_folder", "Download folder", &self.download_dir(), folders)); }
        lines.push(row(vec![input(self.used("folder_path"), "Another folder (full path)", "", 420.0), button("folder-use", "Use this folder")]));
        if !self.folder_wanted.is_empty() { lines.push(styled(format!("Waiting for you to add {} to the NitroLeaps library.", self.folder_wanted), "small")); }
        lines.push(row(vec![
            label("Simultaneous computer downloads"),
            enabled("slots:-", "−", self.max_active > 1),
            styled(self.max_active.to_string(), "strong"),
            enabled("slots:+", "+", self.max_active < crate::local::MOST_ACTIVE),
        ]));
        lines.push(styled("How many downloads run at once; the others wait in Downloads for a free place.", "small"));
        lines.push(primary("zero-connect", "Connect to Orbit Zero", true));
        widgets.push(card(lines));
    }
}

# RustPS5Emu (RPS5E)
# Copyright (C) 2026 Vladislav Tislenko aka keklick1337
# SPDX-License-Identifier: GPL-2.0-only

"""Orbit client plugin. Native widgets over NitroLeaps' process-plugin protocol."""

import json
import os
from pathlib import Path, PurePosixPath
import queue
import re
import sys
import threading
import time
from urllib.error import HTTPError
from urllib.parse import quote, urlsplit
from urllib.request import Request, build_opener, HTTPRedirectHandler

MAX_RESPONSE = 64 * 1024 * 1024
PAGE_SIZE = 40
TERMINAL = {"complete", "cancelled", "error"}
DEFAULTS = dict(query="", source=[], format=[], tags=[], genres=[], region="", platform="",
                size="", collection="all", hideInstalled=False, sort="release",
                minimumScore="", playtimeRange="", playStyle="main")
SECRET_FIELDS = ["password", "api_key", "viking_pass", "pair_code", "archive_password", "token"]


def label(text):
    return {"type": "label", "text": str(text)}


def heading(text):
    return {"type": "heading", "text": str(text)}


def button(id_, text, enabled=True):
    return {"type": "button", "id": id_, "text": text, "enabled": enabled}


def row(*children):
    return {"type": "row", "children": list(children)}


def field(id_, title, value="", secret=False):
    return {"type": "input", "id": id_, "label": title, "value": str(value), "secret": secret}


def select(id_, title, value, choices):
    return {"type": "select", "id": id_, "label": title, "value": str(value),
            "options": [{"value": str(v), "label": str(t)} for v, t in choices]}


def size(n):
    return f"{(n or 0) / 1e9:.2f} GB"


def safe_base(value):
    value = value.strip().rstrip("/")
    u = urlsplit(value)
    if u.scheme not in ("http", "https") or not u.hostname or u.username or u.password or u.query or u.fragment:
        raise ValueError("Enter an HTTP(S) server URL without credentials, query or fragment")
    if u.path not in ("", "/"):
        raise ValueError("Enter the server origin, without /api/v1")
    return value


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise ValueError("Orbit redirected the API request; configure its final server URL")


class Client:
    def __init__(self, base="http://127.0.0.1:34177", token=""):
        self.base = safe_base(base)
        self.token = token
        self.opener = build_opener(NoRedirect())

    def api(self, path, body=None):
        headers = {"Accept": "application/json"}
        if self.token:
            headers["Authorization"] = "Bearer " + self.token
        data = None
        if body is not None:
            data = json.dumps(body).encode()
            headers["Content-Type"] = "application/json"
        req = Request(self.base + "/api/v1" + path, data=data, headers=headers)
        try:
            with self.opener.open(req, timeout=20) as response:
                raw = response.read(MAX_RESPONSE + 1)
                if len(raw) > MAX_RESPONSE:
                    raise ValueError("Orbit response exceeds 64 MiB")
                return json.loads(raw)
        except HTTPError as exc:
            try:
                message = json.loads(exc.read(65536)).get("error", f"HTTP {exc.code}")
            except (ValueError, AttributeError):
                message = f"HTTP {exc.code}"
            raise ValueError(str(message)) from None


def group_releases(releases):
    groups = {}
    for release in releases:
        if not isinstance(release, dict) or not release.get("id") or not release.get("gameId"):
            continue
        groups.setdefault(release["gameId"], []).append(release)
    return groups


def genres(value):
    aliases = {"Sports": "Sport", "Simulator": "Simulation", "Racing": "Driving/Racing",
               "Driving": "Driving/Racing", "RPG": "Role Playing Games", "Role-playing": "Role Playing Games"}
    return {aliases.get(s.strip(), s.strip()) for s in re.split(r" / |,", value or "") if s.strip()}


def playtime(release, style):
    return ((release.get("insights") or {}).get("howLongToBeat") or {}).get(style + "Minutes")


def release_format(r):
    return r.get("assetCompression") if r.get("assetCompression") == "ZSTD" else r.get("contentFormat") or r.get("format", "Unknown")


def filtered(groups, filters, favorites, installed, torbox=()):
    result = []
    query = filters.get("query", "").strip().casefold()
    for game_id, releases in groups.items():
        r = releases[0]
        if query and query not in (r.get("title", "") + " " + " ".join(x.get("titleId", "") for x in releases)).casefold():
            continue
        if filters.get("collection") == "favorites" and game_id not in favorites:
            continue
        if filters.get("hideInstalled") and any(x.get("titleId") in installed for x in releases):
            continue
        if filters.get("genres") and not genres(r.get("genre")).intersection(filters["genres"]):
            continue
        if filters.get("tags") and not set(filters["tags"]).intersection(t for x in releases for t in x.get("tags", [])):
            continue
        score = ((r.get("insights") or {}).get("metacritic") or {}).get("score")
        minimum = filters.get("minimumScore", "")
        if minimum and (score is None or score < int(minimum)):
            continue
        minutes = playtime(r, filters.get("playStyle", "main"))
        bounds = {"under5": (0, 300), "5to10": (300, 600), "10to20": (600, 1200),
                  "20to40": (1200, 2400), "40plus": (2400, float("inf"))}
        if filters.get("playtimeRange"):
            lo, hi = bounds[filters["playtimeRange"]]
            if minutes is None or not lo <= minutes < hi:
                continue
        options = []
        for x in releases:
            if filters.get("platform") and x.get("platform", "ps5") != filters["platform"]:
                continue
            if filters.get("source") and x.get("sourceId") not in filters["source"] and not ("torbox" in filters["source"] and x.get("sourceId") in torbox):
                continue
            if filters.get("format") and not {release_format(x), (x.get("compression") or "").upper()}.intersection(filters["format"]):
                continue
            if filters.get("region") and (x.get("region") or "unknown") != filters["region"]:
                continue
            gb = x.get("sizeBytes", 0) / 1e9
            size_range = {"small": (0, 10), "medium": (10, 50), "large": (50, 100), "huge": (100, float("inf"))}
            if filters.get("size"):
                lo, hi = size_range[filters["size"]]
                if not lo <= gb < hi:
                    continue
            options.append(x)
        if options:
            result.append((game_id, options, min(x.get("sizeBytes", 0) for x in options), score, minutes))
    sort = filters.get("sort", "release")
    result.sort(key=lambda g: g[1][0].get("title", "").casefold())
    if sort in ("release", "added"):
        result.sort(key=lambda g: g[1][0].get("releaseDate" if sort == "release" else "addedAt") or "", reverse=True)
    elif sort == "title-desc":
        result.reverse()
    elif sort.startswith("size"):
        result.sort(key=lambda g: g[2], reverse=sort.endswith("-desc"))
    elif sort.startswith(("score", "time")):
        index = 3 if sort.startswith("score") else 4
        sign = -1 if sort.endswith("-desc") else 1
        result.sort(key=lambda g: (g[index] is None, sign * (g[index] or 0)))
    return result


def shared_storage(storage, context, mapping=None):
    """Return only locations whose local path is a host-exported library root."""
    roots = [str(Path(p).resolve()) for p in context.get("library_roots", [])]
    if context.get("games_dir"):
        roots.append(str(Path(context["games_dir"]).resolve()))
    result = []
    for drive in storage:
        path = (mapping or {}).get(drive["id"], drive.get("path", ""))
        if path and str(Path(path).resolve()) in roots:
            result.append((drive, str(Path(path).resolve())))
    return result


class Orbit:
    def __init__(self, emit):
        self.emit = emit
        self.context = {}
        self.client = Client()
        self.config = {}
        self.system = {}
        self.sources = {}
        self.groups = {}
        self.catalog_key = None
        self.jobs = []
        self.storage = []
        self.favorites = []
        self.saved = []
        self.browser = {}
        self.accounts = {}
        self.filters = dict(DEFAULTS)
        self.matches = []
        self.page = "Browse"
        self.offset = 0
        self.download_offset = 0
        self.download_group = "Active"
        self.detail = None
        self.confirm = None
        self.error = ""
        self.notice = "Configure your Orbit server in Sources & accounts."
        self.reset = {}
        self.last_view = None
        self.connected = False
        self.finished = set()
        self.links = {}

    def config_path(self):
        root = self.context.get("state_dir")
        return Path(root) / "connection.json" if root else None

    def save(self):
        path = self.config_path()
        if path:
            path.parent.mkdir(parents=True, exist_ok=True)
            temporary = path.with_suffix(".new")
            fd = os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
            with os.fdopen(fd, "w") as output:
                json.dump(self.config, output)
            os.replace(temporary, path)

    def update_context(self, context):
        first = not self.context
        self.context = context
        if first:
            path = self.config_path()
            if path and path.exists():
                self.config = json.loads(path.read_text())
            self.client = Client(self.config.get("server", "http://127.0.0.1:34177"), self.config.get("token", ""))
            self.page = "Browse" if self.config.get("server") else "Sources & accounts"
        self.refilter()

    def refilter(self):
        installed = {g.get("title_id") for g in self.context.get("games", [])}
        debrid = self.accounts.get("debrid", {})
        torbox = {h["sourceId"] for h in debrid.get("hosts", []) if h.get("available")} if debrid.get("connected") else set()
        self.matches = filtered(self.groups, self.filters, self.favorites, installed, torbox)
        self.offset = min(self.offset, max(0, (len(self.matches) - 1) // PAGE_SIZE * PAGE_SIZE))

    def refresh(self, force=False):
        if not self.config.get("server"):
            return
        api = self.client.api
        system = api("/system")
        if not system.get("paired") and system.get("localSessionAvailable"):
            session = api("/session")
            self.client.token = session["token"]
            self.config["token"] = session["token"]
            self.save()
            system = api("/system")
        self.system = system
        self.connected = True
        if not system.get("paired"):
            self.notice = "Pair with Orbit using the code shown by your server."
            return
        self.sources = api("/sources")
        key = json.dumps([system.get("version"), system.get("catalogueRevision"), self.sources], sort_keys=True)
        changed = force or key != self.catalog_key
        if changed:
            self.groups = group_releases(api("/catalog"))
            self.catalog_key = key
            self.favorites = api("/favorites")
            self.saved = api("/filters")
            self.storage = api("/storage")
        jobs = api("/downloads")
        completed = {j["id"] for j in jobs if j.get("status") == "complete"}
        if completed - self.finished:
            self.emit({"type": "request", "action": "rescan"})
        self.finished = completed
        self.jobs = jobs
        self.browser = api("/browser")
        if self.page == "Sources & accounts" or force:
            for endpoint in ("archive-account", "viking-pass", "debrid"):
                try:
                    self.accounts[endpoint] = api("/" + endpoint)
                except ValueError as exc:
                    self.accounts[endpoint] = {"error": str(exc)}
        if self.links.get("state") == "checking":
            self.links = api("/links")
        if changed:
            self.refilter()
        self.error = ""
        self.notice = f"Connected to Orbit {system.get('version', '')} · {len(self.groups)} games"

    def locations(self):
        return shared_storage(self.storage, self.context, self.config.get("mounts"))

    def chosen_storage(self, fields):
        locations = self.locations()
        selected = fields.get("storage", locations[0][0]["id"] if locations else "")
        match = next((d for d, _ in locations if d["id"] == selected), None)
        if not match:
            raise ValueError("Select an Orbit storage location that shares a NitroLeaps library folder")
        return match["id"]

    def act(self, event):
        id_ = event["id"]
        f = event.get("fields", {})
        self.error = ""
        api = self.client.api
        if id_.startswith("tab:"):
            self.page = id_[4:]
            self.detail = None
        elif id_ == "connect":
            base = safe_base(f.get("server", ""))
            token = f.get("token", "") or (self.client.token if base == self.client.base else "")
            self.client = Client(base, token)
            self.config.update(server=base, token=token)
            self.catalog_key = None
            self.groups = {}
            self.jobs = []
            self.storage = []
            self.accounts = {}
            self.save()
        elif id_ == "pair":
            response = api("/pair", {"code": f.get("pair_code", "").strip()})
            self.client.token = response["token"]
            self.config["token"] = response["token"]
            self.save()
        elif id_ == "map":
            storage_id = f.get("map_storage", "")
            root = f.get("map_root", "")
            roots = self.context.get("library_roots", []) + [self.context.get("games_dir", "")]
            if not any(d["id"] == storage_id for d in self.storage) or root not in roots:
                raise ValueError("Choose a server drive and a NitroLeaps library folder")
            self.config.setdefault("mounts", {})[storage_id] = root
            self.save()
            self.reset["storage"] = storage_id
        elif id_ == "unmap":
            self.config["mounts"] = {}
            self.save()
            self.reset["storage"] = ""
        elif id_ in ("apply", "reset") or id_.startswith("filter:"):
            if id_ == "reset":
                self.filters = dict(DEFAULTS)
                self.reset.update({"query": "", **{"filter:" + k: ("all" if k == "collection" else "release" if k == "sort" else "main" if k == "playStyle" else "") for k in DEFAULTS if k != "query"}})
            else:
                self.filters["query"] = f.get("query", "")
                for key in DEFAULTS:
                    if key == "query":
                        continue
                    value = f.get("filter:" + key, self.filters[key])
                    if key in ("source", "format", "tags", "genres"):
                        value = [v.strip() for v in value.split(",") if v.strip()] if isinstance(value, str) else value
                    if key == "hideInstalled":
                        value = value == "hide"
                    self.filters[key] = value
            self.offset = 0
            self.refilter()
        elif id_ in ("next", "previous"):
            self.offset = max(0, self.offset + (PAGE_SIZE if id_ == "next" else -PAGE_SIZE))
        elif id_.startswith("details:"):
            self.detail = id_[8:]
            self.reset["release"] = self.groups[self.detail][0]["id"]
        elif id_ == "back":
            self.detail = None
        elif id_.startswith("favorite:"):
            game = id_[9:]
            self.favorites = api("/favorites", {"gameId": game, "favorite": game not in self.favorites})
            self.refilter()
        elif id_ == "save-filter":
            self.saved = api("/filters", {"action": "save", "page": "games", "name": f.get("preset_name", "").strip(), "filters": self.filters})
        elif id_.startswith("preset:"):
            preset = next(p for p in self.saved if p["id"] == id_[7:])
            self.filters = {**DEFAULTS, **preset["filters"]}
            self.reset.update({("query" if k == "query" else "filter:" + k): ",".join(v) if isinstance(v, list) else "hide" if v is True else "" if v is False else str(v) for k, v in self.filters.items()})
            self.refilter()
        elif id_.startswith("delete-preset:"):
            self.saved = api("/filters", {"action": "delete", "id": id_[14:]})
        elif id_ in ("download", "provider"):
            release = next((r for r in self.groups.get(self.detail, []) if r["id"] == f.get("release")), None)
            if not release:
                raise ValueError("Select a download option")
            storage = self.chosen_storage(f)
            if id_ == "provider":
                self.browser = api("/browser", {"action": "start", "returnToOrbit": True, "releaseId": release["id"], "storageId": storage})
            else:
                delivery = f.get("delivery", "direct")
                if delivery == "torbox":
                    debrid = self.accounts.get("debrid", {})
                    host = next((h for h in debrid.get("hosts", []) if h.get("sourceId") == release.get("sourceId")), {})
                    if not debrid.get("connected") or not host.get("available") or (host.get("maxFileSize") and release.get("sizeBytes", 0) > host["maxFileSize"]):
                        raise ValueError("TorBox is unavailable for this source or file size")
                api("/downloads", {"releaseId": release["id"], "storageId": storage, "delivery": delivery})
                self.page = "Downloads"
                self.detail = None
        elif id_ == "add-link":
            link = f.get("download_link", "").strip()
            if not link.startswith("https://") or any(c.isspace() for c in link):
                raise ValueError("Enter a direct HTTPS download link")
            self.links = api("/links", {"urls": [link], "storageId": self.chosen_storage(f)})
            self.reset["download_link"] = ""
        elif id_ == "cancel-browser":
            self.browser = api("/browser", {"action": "cancel", "id": self.browser["id"]})
        elif id_ == "download_group":
            self.download_group = event["value"]
            self.download_offset = 0
        elif id_ in ("jobs-next", "jobs-previous"):
            self.download_offset = max(0, self.download_offset + (PAGE_SIZE if id_ == "jobs-next" else -PAGE_SIZE))
        elif id_.startswith("job:"):
            _, action, job_id = id_.split(":", 2)
            job = next(j for j in self.jobs if j["id"] == job_id)
            if action in ("cancel-delete", "remove", "forget"):
                self.confirm = (action, job_id)
            elif action == "install-local":
                path = self.local_job_path(job)
                if not path or not path.is_file():
                    raise ValueError("The completed package is not accessible in the shared library")
                self.emit({"type": "request", "action": "install_package", "value": str(path), "title": job.get("title", "")})
            else:
                body = {"deletePartial": False}
                if action == "replace-link":
                    body = {"url": f.get("download_link", "").strip()}
                    self.reset["download_link"] = ""
                if action == "archive-password":
                    body["password"] = f.get("archive_password", "")
                api("/downloads/" + quote(job_id, safe="") + "/" + quote(action, safe=""), body)
        elif id_ == "confirm":
            if self.confirm:
                action, job_id = self.confirm
                if action in ("forget", "remove") and self.system.get("historyRemovalAvailable"):
                    api("/history", {"action": "remove", "ids": [job_id], "choice": "keep", "remember": False})
                else:
                    job = next(j for j in self.jobs if j["id"] == job_id)
                    command = "cancel" if action == "cancel-delete" else "forget" if job.get("status") == "cancelled" else "remove"
                    api("/downloads/" + quote(job_id, safe="") + "/" + command, {"deletePartial": action == "cancel-delete"})
                self.confirm = None
        elif id_ == "dismiss":
            self.confirm = None
        elif id_ == "sources-save":
            enabled = [s["id"] for s in self.sources.get("options", []) if f.get("source:" + s["id"], "on" if s["id"] in self.sources.get("enabled", []) else "off") == "on"]
            self.sources = api("/sources", {"enabled": enabled, "acknowledged": True, "noticeVersion": self.sources.get("noticeVersion", 0)})
            self.catalog_key = None
        elif id_.startswith("account:"):
            _, endpoint, action = id_.split(":", 2)
            body = {"action": action}
            if endpoint == "archive-account" and action == "sign-in":
                body.update(email=f.get("email", "").strip(), password=f.get("password", ""))
            elif endpoint == "debrid" and action == "connect":
                body["apiKey"] = f.get("api_key", "").strip()
            elif endpoint == "debrid" and action == "preferences":
                body["alwaysUseTorBox"] = f.get("always_torbox") == "yes"
            elif endpoint == "viking-pass" and action == "save":
                body["pass"] = f.get("viking_pass", "").strip()
            elif endpoint == "browser":
                body["returnTarget"] = "browser"
            self.accounts[endpoint] = api("/" + endpoint, body)
        self.refresh(force=id_ in ("connect", "pair", "refresh", "sources-save") or id_.startswith("account:") or id_ == "tab:Sources & accounts")

    def local_job_path(self, job):
        location = next(((drive, root) for drive, root in self.locations() if drive["id"] == job.get("storageId")), None)
        if not location:
            return None
        drive, root = location
        raw = job.get("output") or job.get("path", "")
        # Server paths use POSIX separators even when a client runs Windows.
        try:
            relative = PurePosixPath(raw).relative_to(PurePosixPath(drive["path"]))
        except ValueError:
            return None
        if ".." in relative.parts:
            return None
        result = (Path(root) / str(relative)).resolve()
        return result if result.is_relative_to(Path(root).resolve()) else None

    def browse_widgets(self):
        if self.detail in self.groups:
            options = self.groups[self.detail]
            game = options[0]
            widgets = [button("back", "← Browse"), heading(game.get("title", "")), label(game.get("tagline") or ""), label(game.get("description") or ""),
                       label(" · ".join(str(game.get(k) or "") for k in ("publisher", "genre", "releaseDate"))),
                       button("favorite:" + self.detail, "Remove favourite" if self.detail in self.favorites else "Favourite")]
            widgets.append(select("release", "Download option", options[0]["id"], [(r["id"], f"{r.get('provider', r.get('sourceId', ''))} · {r.get('platform', 'ps5')} · {release_format(r)} · {r.get('region') or '?'} · v{r.get('version') or '?'} · {size(r.get('sizeBytes'))}") for r in options]))
            for r in options:
                if r.get("notes") or r.get("requiredFirmware"):
                    widgets.append(label(f"{r.get('provider', '')}: {r.get('notes') or ''} Required firmware: {r.get('requiredFirmware') or 'unknown'}"))
            locations = self.locations()
            widgets += [select("storage", "Shared library destination", locations[0][0]["id"] if locations else "", [(d["id"], f"{d.get('label', d['id'])} → {root} ({size(d.get('freeBytes'))} free)") for d, root in locations]),
                        select("delivery", "Download using", "torbox" if self.accounts.get("debrid", {}).get("alwaysUseTorBox") else "direct", [("direct", "Direct"), ("torbox", "TorBox")]),
                        row(button("download", "Download", bool(locations)), button("provider", "Open provider verification on server", bool(locations) and self.browser.get("available", False)))]
            if not locations:
                widgets.append(label("No shared destination. Configure a matching Orbit drive or mounted-folder mapping in Sources & accounts."))
            return widgets
        f = self.filters
        widgets = [row(field("query", "Search", f["query"]), button("apply", "Search / apply"), button("reset", "Reset filters"))]
        values = {key: sorted({str(r.get(key) or "unknown") for rs in self.groups.values() for r in rs}) for key in ("sourceId", "region", "platform")}
        choices = {
            "collection": [("all", "All games"), ("favorites", "Favourites")],
            "source": [("", "All sources")] + [(x, x) for x in values["sourceId"]] + [("torbox", "TorBox available")],
            "format": [("", "All formats")] + [(x, x) for x in sorted({release_format(r) for rs in self.groups.values() for r in rs} | {"ZIP", "7Z", "RAR"})],
            "region": [("", "All regions")] + [(x, x) for x in values["region"]],
            "platform": [("", "All platforms")] + [(x, x.upper()) for x in values["platform"]],
            "size": [("", "Any size"), ("small", "Under 10 GB"), ("medium", "10–50 GB"), ("large", "50–100 GB"), ("huge", "100+ GB")],
            "sort": [(v, t) for v, t in [("release", "Newest first"), ("added", "Recently added"), ("title", "Title A–Z"), ("title-desc", "Title Z–A"), ("size", "Smallest download"), ("size-desc", "Largest download"), ("score-desc", "Highest score"), ("score", "Lowest score"), ("time", "Shortest playtime"), ("time-desc", "Longest playtime")]],
            "minimumScore": [("", "Any score")] + [(str(n), f"Score {n}+") for n in (60, 70, 80, 90)],
            "playtimeRange": [("", "Any playtime"), ("under5", "Under 5h"), ("5to10", "5–10h"), ("10to20", "10–20h"), ("20to40", "20–40h"), ("40plus", "40h+")],
            "playStyle": [("main", "Main story"), ("extras", "Main + extras"), ("completionist", "Completionist")],
            "hideInstalled": [("", "Include installed"), ("hide", "Hide installed")],
        }
        controls = []
        for key, options in choices.items():
            value = f[key]
            if isinstance(value, list): value = ",".join(value)
            if isinstance(value, bool): value = "hide" if value else ""
            controls.append(select("filter:" + key, "", value, options))
        widgets += [row(*controls[i:i + 4]) for i in range(0, len(controls), 4)]
        widgets += [row(field("filter:genres", "Genres (comma separated)", ",".join(f["genres"])), field("filter:tags", "Tags (comma separated)", ",".join(f["tags"]))),
                    row(field("preset_name", "Preset name"), button("save-filter", "Save filters"))]
        for p in self.saved:
            if p.get("page") == "games":
                widgets.append(row(button("preset:" + p["id"], p["name"]), button("delete-preset:" + p["id"], "Delete preset")))
        widgets.append(label(f"{len(self.matches)} games · showing {self.offset + 1 if self.matches else 0}–{min(self.offset + PAGE_SIZE, len(self.matches))}"))
        for game_id, options, download_size, score, minutes in self.matches[self.offset:self.offset + PAGE_SIZE]:
            r = options[0]
            widgets.append(row(button("details:" + game_id, r.get("title", game_id)),
                               label(f"{r.get('platform', 'ps5').upper()} · {size(download_size)} · {r.get('releaseDate') or ''} · Score {score if score is not None else '—'} · {round(minutes / 60, 1) if minutes is not None else '—'}h"),
                               button("favorite:" + game_id, "★" if game_id in self.favorites else "☆")))
        widgets.append(row(button("previous", "Previous", self.offset > 0), button("next", "Next", self.offset + PAGE_SIZE < len(self.matches))))
        return widgets

    def downloads_widgets(self):
        widgets = [select("download_group", "", self.download_group, [(x, x) for x in ("Active", "Finished", "Failed", "Cancelled")])]
        locations = self.locations()
        widgets += [row(field("download_link", "Direct HTTPS link / replacement link"), button("add-link", "Add download", bool(locations))),
                    select("storage", "Shared destination", locations[0][0]["id"] if locations else "", [(d["id"], root) for d, root in locations])]
        for item in self.links.get("items", []):
            widgets.append(label(f"{item.get('filename', '')}: {item.get('state', '')} {item.get('message', '')}"))
        groups = {"Finished": "complete", "Failed": "error", "Cancelled": "cancelled"}
        jobs = [j for j in self.jobs if (j.get("status") not in TERMINAL if self.download_group == "Active" else j.get("status") == groups[self.download_group])]
        self.download_offset = min(self.download_offset, max(0, (len(jobs) - 1) // PAGE_SIZE * PAGE_SIZE))
        for j in jobs[self.download_offset:self.download_offset + PAGE_SIZE]:
            status = j.get("status", "unknown")
            prefix = "job:"
            def act(action, text): return button(prefix + action + ":" + j["id"], text)
            widgets += [heading(j.get("title", j.get("filename", "Download"))),
                        label(f"{status} · {j.get('filename', '')} · {j.get('delivery', 'direct')} · {size(j.get('speed'))}/s"),
                        {"type": "progress", "value": min(1, j.get("received", 0) / max(1, j.get("total", 0))), "text": f"{size(j.get('received'))} / {size(j.get('total'))}"}]
            if j.get("extractTotal"):
                widgets.append({"type": "progress", "value": min(1, j.get("extracted", 0) / j["extractTotal"]), "text": "Extraction: " + size(j.get("extracted"))})
            if j.get("error"): widgets.append(label(j["error"]))
            if j.get("verification"): widgets.append(label(j["verification"]))
            controls = []
            if status in ("queued", "downloading", "retrying"): controls.append(act("pause", "Pause"))
            if status in ("paused", "cancelled"): controls.append(act("resume", "Resume"))
            if status == "error": controls.append(act("retry", "Retry"))
            if status not in ("complete", "cancelled"):
                controls += [act("cancel", "Cancel, keep partial"), act("cancel-delete", "Cancel, delete partial…")]
            if status in TERMINAL: controls.append(act("forget", "Remove history…"))
            if status in ("queued", "retrying", "waiting-extraction"):
                controls += [act("move-up", "↑ Move up"), act("move-down", "↓ Move down")]
            if j.get("canReplaceLink"): controls.append(act("replace-link", "Use replacement link"))
            if j.get("canRefreshLink"): controls.append(act("refresh-link", "Refresh link"))
            if j.get("canEnterArchivePassword"):
                widgets.append(field("archive_password", "Archive password", secret=True))
                controls.append(act("archive-password", "Retry extraction"))
            if status == "complete":
                path = self.local_job_path(j)
                if path and path.suffix.lower() in (".pkg", ".ffpkg"):
                    controls.append(act("install-local", "Install in NitroLeaps"))
                widgets.append(label("Shared file: " + str(path) if path else "This job has no accessible shared-library mapping."))
            widgets += [row(*controls), {"type": "separator"}]
        if not jobs: widgets.append(label("No downloads in this group."))
        widgets.append(row(button("jobs-previous", "Previous", self.download_offset > 0), button("jobs-next", "Next", self.download_offset + PAGE_SIZE < len(jobs))))
        if self.confirm:
            widgets += [label("Confirm removal? Completed game files are kept; deleting a partial file cannot be undone."), row(button("confirm", "Confirm"), button("dismiss", "Go back"))]
        return widgets

    def accounts_widgets(self):
        widgets = [heading("Orbit connection"), field("server", "Server", self.client.base), field("token", "Existing pairing token (optional)", secret=True),
                   button("connect", "Connect / save"), row(field("pair_code", "Pairing code", secret=True), button("pair", "Pair")),
                   heading("Shared game library"), label("NitroLeaps exports these folders automatically:")]
        for root in self.context.get("library_roots", []): widgets.append(label(root))
        widgets.append(label("Default install folder: " + self.context.get("games_dir", "Not configured")))
        locations = self.locations()
        for drive, root in locations: widgets.append(label(f"{drive.get('label', drive['id'])} → {root}"))
        if not locations: widgets.append(label("No Orbit storage path matches the library. Configure the server's storage path, or map an already-mounted share below."))
        roots = self.context.get("library_roots", []) + [self.context.get("games_dir", "")]
        widgets += [select("map_storage", "Orbit drive", "", [(d["id"], f"{d.get('label', d['id'])}: {d.get('path', '')}") for d in self.storage]),
                    select("map_root", "Local mount of the same folder", "", [(p, p) for p in roots if p]),
                    label("Only map folders that already refer to the same files. Mapping does not copy downloads between machines."),
                    row(button("map", "Use this shared-folder mapping"), button("unmap", "Clear mappings")), heading("Sources")]
        for s in self.sources.get("options", []):
            widgets.append(select("source:" + s["id"], s.get("label", s["id"]), "on" if s["id"] in self.sources.get("enabled", []) else "off", [("on", "Enabled"), ("off", "Disabled")]))
        widgets += [label("Enable sources you intend to use. Provider access and account restrictions still apply."), button("sources-save", "Save source selection")]
        archive = self.accounts.get("archive-account", {})
        widgets += [heading("Archive.org"), label(archive.get("error") or ("Signed in: " + archive.get("name", "") if archive.get("signedIn") else "Not signed in")),
                    field("email", "Email"), field("password", "Password", secret=True),
                    row(button("account:archive-account:sign-in", "Sign in", not archive.get("busy", False)), button("account:archive-account:sign-out", "Sign out"))]
        viking = self.accounts.get("viking-pass", {})
        widgets += [heading("Vikingfile"), label(self.browser.get("vikingBrowserState", "Sign-in unknown")),
                    row(button("account:browser:viking-account", "Open account on server", self.browser.get("vikingAccountAvailable", False)), button("account:browser:viking-check", "Check sign-in", self.browser.get("vikingAccountAvailable", False))),
                    label(viking.get("error") or viking.get("state", "No saved pass")), field("viking_pass", "Sign-in pass", secret=True),
                    row(button("account:viking-pass:save", "Save pass"), button("account:viking-pass:check", "Check pass"), button("account:viking-pass:forget", "Forget pass"))]
        debrid = self.accounts.get("debrid", {})
        widgets += [heading("TorBox"), label(debrid.get("error") or ("Connected" if debrid.get("connected") else "Not connected")), field("api_key", "API key", secret=True),
                    row(button("account:debrid:connect", "Connect"), button("account:debrid:refresh", "Refresh account"), button("account:debrid:disconnect", "Disconnect")),
                    select("always_torbox", "Always use TorBox", "yes" if debrid.get("alwaysUseTorBox") else "no", [("no", "No"), ("yes", "Yes")]), button("account:debrid:preferences", "Save delivery preference")]
        for host in debrid.get("hosts", []):
            widgets.append(label(f"{host.get('sourceId')}: {'available' if host.get('available') else 'unavailable'}, file limit {size(host.get('maxFileSize'))}"))
        return widgets

    def render(self):
        widgets = [row(*(button("tab:" + tab, tab) for tab in ("Browse", "Downloads", "Sources & accounts")), button("refresh", "Refresh")), label(self.notice)]
        if self.error: widgets.append(label("Error: " + self.error))
        if self.browser.get("active"):
            widgets += [label(self.browser.get("message", "Provider verification pending on server")), button("cancel-browser", "Cancel verification")]
        if self.page == "Sources & accounts": widgets += self.accounts_widgets()
        elif self.page == "Downloads": widgets += self.downloads_widgets()
        else: widgets += self.browse_widgets()
        view = {"type": "view", "title": "Orbit Store · " + self.page, "widgets": widgets, "reset_fields": self.reset}
        encoded = json.dumps(view, ensure_ascii=False)
        if encoded != self.last_view:
            self.emit(view)
            self.last_view = encoded
        self.reset = {}


def run():
    inbox = queue.Queue(maxsize=64)
    def reader():
        while True:
            line = sys.stdin.buffer.readline(4 * 1024 * 1024 + 1)
            if not line or len(line) > 4 * 1024 * 1024:
                inbox.put(None)
                return
            try: inbox.put(json.loads(line))
            except ValueError: inbox.put(None); return
    threading.Thread(target=reader, daemon=True).start()
    def emit(value):
        print(json.dumps(value, ensure_ascii=False), flush=True)
    app = Orbit(emit)
    deadline = time.monotonic() + 3
    while True:
        try:
            message = inbox.get(timeout=max(0, deadline - time.monotonic()))
            if message is None: return
            if message.get("type") == "context":
                app.update_context(message)
                app.render()
                app.refresh()
            elif message.get("type") == "event":
                try:
                    app.act(message)
                finally:
                    app.reset.update({key: "" for key in SECRET_FIELDS})
            deadline = time.monotonic() + 3
        except queue.Empty:
            try: app.refresh()
            except (ValueError, OSError, KeyError, TypeError) as exc:
                app.error = str(exc)
            finally: deadline = time.monotonic() + (3 if app.page == "Downloads" or app.browser.get("active") else 10)
        except (ValueError, OSError, KeyError, TypeError, StopIteration) as exc:
            app.error = str(exc) or "Orbit returned an unexpected response"
            deadline = time.monotonic() + 10
        app.render()


if __name__ == "__main__":
    run()

# RustPS5Emu (RPS5E)
# Copyright (C) 2026 Vladislav Tislenko aka keklick1337
# SPDX-License-Identifier: GPL-2.0-only

"""Protocol, Orbit contract and shared-folder regression tests; no real accounts."""

import copy
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import unittest
from unittest.mock import patch
import orbit_plugin as plugin


def release(id_, game="game", **values):
    return dict(id=id_, gameId=game, title="Example", titleId="PPSA00001", sourceId="archive",
                platform="ps5", sizeBytes=20_000_000_000, format="PKG", **values)


class FakeClient:
    base = "http://127.0.0.1:34177"
    token = ""

    def __init__(self):
        self.calls = []
        self.data = {
            "/system": {"paired": True, "version": "1.9.7", "catalogueRevision": 1, "historyRemovalAvailable": True},
            "/sources": {"enabled": ["archive"], "options": [{"id": "archive", "label": "Archive"}], "noticeVersion": 1},
            "/catalog": [release("release")], "/favorites": [], "/filters": [],
            "/storage": [{"id": "shared", "path": "/library", "label": "Library"}],
            "/downloads": [], "/browser": {"available": True}, "/archive-account": {},
            "/viking-pass": {}, "/debrid": {}, "/links": {"state": "done", "items": []},
        }

    def api(self, path, body=None):
        self.calls.append((path, copy.deepcopy(body)))
        return copy.deepcopy(self.data.get(path, {}))


def app():
    output = []
    result = plugin.Orbit(output.append)
    result.context = {"games_dir": "/install", "library_roots": ["/library"], "games": []}
    result.config = {"server": "http://127.0.0.1:34177"}
    result.client = FakeClient()
    result.refresh(True)
    result.client.calls.clear()
    return result, output


class Filtering(unittest.TestCase):
    def test_identity_groups_options_without_title_guessing(self):
        rows = [release("a"), release("b"), release("c", "different")]
        self.assertEqual([len(x) for x in plugin.group_releases(rows).values()], [2, 1])

    def test_filters_must_match_same_release(self):
        a = release("a", region="USA")
        b = release("b", region="EUR")
        b["sourceId"] = "vikingfile"
        f = {**plugin.DEFAULTS, "source": ["archive"], "region": "EUR"}
        self.assertEqual(plugin.filtered(plugin.group_releases([a, b]), f, [], []), [])

    def test_search_title_id_favorite_and_installed(self):
        groups = plugin.group_releases([release("a")])
        f = {**plugin.DEFAULTS, "query": "ppsa00001", "collection": "favorites"}
        self.assertEqual(len(plugin.filtered(groups, f, ["game"], [])), 1)
        self.assertEqual(plugin.filtered(groups, f, [], []), [])
        f["hideInstalled"] = True
        self.assertEqual(plugin.filtered(groups, f, ["game"], ["PPSA00001"]), [])

    def test_unknown_scores_remain_last_both_directions(self):
        a = release("a", "unknown")
        b = release("b", "known", insights={"metacritic": {"score": 70}})
        for sort in ("score", "score-desc"):
            found = plugin.filtered(plugin.group_releases([a, b]), {**plugin.DEFAULTS, "sort": sort}, [], [])
            self.assertEqual([g[0] for g in found], ["known", "unknown"])

    def test_playtime_and_size_boundaries(self):
        a = release("a", insights={"howLongToBeat": {"mainMinutes": 300}})
        groups = plugin.group_releases([a])
        self.assertEqual(plugin.filtered(groups, {**plugin.DEFAULTS, "playtimeRange": "under5"}, [], []), [])
        self.assertEqual(len(plugin.filtered(groups, {**plugin.DEFAULTS, "playtimeRange": "5to10", "size": "medium"}, [], [])), 1)


class Storage(unittest.TestCase):
    def test_automatic_host_library_reuse(self):
        a, _ = app()
        self.assertEqual(a.chosen_storage({}), "shared")
        self.assertEqual(a.local_job_path({"storageId": "shared", "path": "/library/a.pkg"}), Path("/library/a.pkg"))

    def test_remote_paths_are_not_silently_local(self):
        a, _ = app()
        a.storage[0]["path"] = "/server/games"
        self.assertEqual(a.locations(), [])
        with self.assertRaises(ValueError): a.chosen_storage({})
        a.config["mounts"] = {"shared": "/library"}
        self.assertEqual(a.local_job_path({"storageId": "shared", "path": "/server/games/a.pkg"}), Path("/library/a.pkg"))

    def test_parent_escape_is_rejected(self):
        a, _ = app()
        self.assertIsNone(a.local_job_path({"storageId": "shared", "path": "/library/../secret.pkg"}))
        self.assertIsNone(a.local_job_path({"storageId": "shared", "path": "/other/file.pkg"}))

    def test_mapping_only_accepts_exported_roots(self):
        a, _ = app()
        with self.assertRaises(ValueError):
            a.act({"id": "map", "fields": {"map_storage": "shared", "map_root": "/unshared"}})


class Contract(unittest.TestCase):
    def test_revision_cache_does_not_fetch_catalog_each_poll(self):
        a, _ = app()
        a.refresh()
        self.assertNotIn(("/catalog", None), a.client.calls)
        a.client.data["/system"]["catalogueRevision"] = 2
        a.refresh()
        self.assertIn(("/catalog", None), a.client.calls)

    def test_download_goes_to_shared_storage(self):
        a, _ = app()
        a.detail = "game"
        a.act({"id": "download", "fields": {"release": "release", "storage": "shared", "delivery": "direct"}})
        self.assertIn(("/downloads", {"releaseId": "release", "storageId": "shared", "delivery": "direct"}), a.client.calls)

    def test_mismatched_storage_never_starts_download(self):
        a, _ = app()
        a.detail = "game"
        with self.assertRaises(ValueError):
            a.act({"id": "download", "fields": {"release": "release", "storage": "elsewhere"}})
        self.assertFalse(any(path == "/downloads" and body for path, body in a.client.calls))

    def test_pause_resume_retry_contract(self):
        a, _ = app()
        a.jobs = [{"id": "job/1", "status": "paused"}]
        for action in ("pause", "resume", "retry", "move-up", "move-down"):
            a.client.data["/downloads"] = a.jobs
            a.act({"id": f"job:{action}:job/1", "fields": {}})
            self.assertIn(("/downloads/job%2F1/" + action, {"deletePartial": False}), a.client.calls)

    def test_destructive_cancel_requires_explicit_confirmation(self):
        a, _ = app()
        a.jobs = [{"id": "one", "status": "paused"}]
        a.client.data["/downloads"] = a.jobs
        a.act({"id": "job:cancel-delete:one"})
        self.assertFalse(any(path.endswith("/cancel") for path, _ in a.client.calls))
        a.act({"id": "confirm"})
        self.assertIn(("/downloads/one/cancel", {"deletePartial": True}), a.client.calls)

    def test_history_removal_keeps_files(self):
        a, _ = app()
        a.jobs = [{"id": "one", "status": "complete"}]
        a.client.data["/downloads"] = a.jobs
        a.act({"id": "job:forget:one"})
        a.act({"id": "confirm"})
        self.assertIn(("/history", {"action": "remove", "ids": ["one"], "choice": "keep", "remember": False}), a.client.calls)

    def test_new_completion_rescans_once(self):
        a, emitted = app()
        a.client.data["/downloads"] = [{"id": "one", "status": "complete"}]
        a.refresh()
        a.refresh()
        self.assertEqual(emitted.count({"type": "request", "action": "rescan"}), 1)

    def test_account_secrets_go_only_to_matching_endpoint(self):
        a, _ = app()
        a.act({"id": "account:archive-account:sign-in", "fields": {"email": "e", "password": "p"}})
        self.assertIn(("/archive-account", {"action": "sign-in", "email": "e", "password": "p"}), a.client.calls)
        self.assertNotIn("p", a.config.values())
        a.act({"id": "account:debrid:connect", "fields": {"api_key": "secret"}})
        self.assertIn(("/debrid", {"action": "connect", "apiKey": "secret"}), a.client.calls)
        a.act({"id": "account:viking-pass:save", "fields": {"viking_pass": "pass"}})
        self.assertIn(("/viking-pass", {"action": "save", "pass": "pass"}), a.client.calls)

    def test_native_view_is_bounded_by_page_size(self):
        a, output = app()
        a.groups = plugin.group_releases([release(str(i), str(i)) for i in range(10000)])
        a.refilter()
        a.render()
        encoded = json.dumps(output[-1])
        self.assertLess(len(encoded), 50000)
        self.assertEqual(encoded.count('"id": "details:'), plugin.PAGE_SIZE)

    def test_native_protocol_starts_without_service_or_backend(self):
        context = {"type": "context", "library_roots": [], "games_dir": "/library", "games": [], "state_dir": None}
        proc = subprocess.run([sys.executable, "-B", str(Path(plugin.__file__))], input=json.dumps(context) + "\n", text=True, capture_output=True, timeout=5)
        self.assertEqual(proc.returncode, 0, proc.stderr)
        view = json.loads(proc.stdout.splitlines()[0])
        self.assertEqual(view["type"], "view")
        self.assertIn("Sources & accounts", view["title"])


class Http(unittest.TestCase):
    def test_credentials_in_url_and_redirects_rejected(self):
        for value in ("file:///tmp/a", "https://user:pass@host", "https://host/api/v1", "http://host?token=secret"):
            with self.assertRaises(ValueError): plugin.safe_base(value)
        with self.assertRaises(ValueError): plugin.NoRedirect().redirect_request(None, None, 302, "", {}, "http://elsewhere")

    def test_bearer_is_header_and_post_body_is_json(self):
        client = plugin.Client("https://example.test", "token")
        class Response(io.BytesIO):
            def __enter__(self): return self
            def __exit__(self, *args): self.close()
        with patch.object(client.opener, "open", return_value=Response(b'{"ok":true}')) as opening:
            self.assertEqual(client.api("/pair", {"code": "123"}), {"ok": True})
            request = opening.call_args.args[0]
            self.assertEqual(request.get_header("Authorization"), "Bearer token")
            self.assertNotIn("token", request.full_url)
            self.assertEqual(json.loads(request.data), {"code": "123"})


if __name__ == "__main__":
    unittest.main()

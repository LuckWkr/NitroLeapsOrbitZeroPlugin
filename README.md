# NitroLeaps Orbit Store plugin (Rust → WebAssembly)

A NitroLeaps launcher plugin, written in Rust and compiled to one sandboxed WebAssembly module.

By default it works **standalone**: no Orbit app has to be installed. You give it links or the address of a catalogue of your own, and the launcher downloads, unpacks and installs for it (see [Standalone downloads](#standalone-downloads)). It holds no catalogue and no file-host logic of its own: it fetches only what you point it at.

It can instead talk to an Orbit backend that you already run:

- **Orbit Zero on this computer**: through Orbit Zero's interface for other apps, `http://127.0.0.1:34179/api/integrations/v1`. Orbit Zero keeps the catalogue, downloads to this computer and sends games to the PS5.
- **The Orbit Store service of a PS5**, directly: `http://<PS5 address>:34177/api/v1`. Downloads then run on the PS5.

## Build

Requires Rust and Cargo from [rustup](https://rustup.rs/) (a Homebrew `rust` install has no wasm targets). The script adds the `wasm32-unknown-unknown` target if it is missing.

```sh
./build.sh
```

The plugin is written to `dist/orbit-store.wasm`. In NitroLeaps open **Plugins → Install plugin…** and select that `.wasm` file (not `plugin.json`). A plugin with the same id must be uninstalled before a new build is installed.

## How it fits the launcher

The module follows the launcher's plugin ABI (`docs/PLUGINS.md` in the launcher):

- `plugin.json` is embedded as the custom section `nlps.manifest`; the launcher refuses unknown manifest keys.
- `logo.png` is embedded as the custom section `nlps.logo` and shown on the plugin's tab and on the Plugins page. It is white on a transparent background, so the launcher draws it in the colour of the text around it. `logo.svg` is its source; rasterise it again to 128×128 after changing it.
- The module exports `memory`, `nlps_alloc` and `nlps_handle`, and imports nothing.
- Messages and replies are JSON. The plugin never blocks: a call is an `http` or `torbox` request in its reply, and the result arrives later as a message; `download` and `extract` report their progress the same way; a `timer` request brings it back to look again. Settings (mode, catalogues, favourites, saved filters, server URL, token, mounts) are kept with `read_state`/`write_state` in `settings.json`, the standalone downloads in `jobs.json`.

To check a build against the launcher without opening it, run in the launcher checkout (release mode):

```sh
RPS5E_PLUGIN_WASM=/path/to/dist/orbit-store.wasm cargo test --release -p nitro_leaps-gui load_built_plugin -- --ignored --nocapture
```

That harness has no configuration directory, so it ends with `no configuration directory` after the plugin has loaded, started and drawn its view; any other message is a real failure.

## Launcher requirements

The plugin needs a NitroLeaps launcher whose plugin API has the `http`, `timer`, `add_library_folder`, `download`, `extract` and `torbox` requests, the `more` flag and `item_width` of lists and the `local_network` and `torbox` permissions (older launchers refuse the manifest). Plain http is sent only to `127.0.0.1` (Orbit Zero) or to a literal local address (a PS5), and only when you connect one.

## Standalone downloads

Nothing to set up. The plugin opens on **Downloads**:

- **Add a link**: an `https://` link to a file, a magnet link, or an `https://` link to a `.torrent` file, with an optional title. **Direct** fetches an https link with the launcher's `download` request. **TorBox** hands the link, magnet or torrent to your TorBox account (`webdl/createwebdownload`, `torrents/createtorrent`), waits until TorBox has it, asks for the link to the result (`requestdl`) and downloads that. Magnets and torrents always go through TorBox. A torrent of several files comes as one zip.
- **Archives** (zip, 7z, rar, tar and their compressed forms) are unpacked when they arrive, with the launcher's `extract` request, into a new folder named after the download and its id. If an archive needs a password, the failed download asks for it. Once the game is out the archive is deleted; removing a download that did not finish from the list deletes what came of it (both need a launcher with the `delete` request; an older one leaves the files). Split archives are not read by the launcher.
- **Packages** (`.pkg`, `.ffpkg`) saved outside the NitroLeaps library folders get **Install in NitroLeaps**; everything gets **Show folder**.
- **Controls**: pause, resume, retry, cancel, remove from the list. Two files download at a time; the others wait. A paused or failed download continues its part file. The plugin cannot delete files: what was downloaded stays in the download folder.
- Downloads are kept in the plugin's state folder and go on from their step when the launcher starts again.

Everything is saved to the launcher's download folder (its first library folder) unless you choose another in **Config**: any folder of the NitroLeaps library, or a full path you type, which NitroLeaps asks to add to the library first. Finished games appear in Games by themselves. Choosing a folder needs a launcher whose `download` and `extract` requests know `dir`.

**TorBox**: paste your API key once on the launcher's Plugins page. The launcher adds it to each call; the plugin never sees it. Without a key, only direct https downloads work. *Sources & accounts* shows whether the key is set and lets TorBox be the delivery offered first.

### Catalogues

A catalogue fills **Browse** (covers, search, filters, favourites, saved filters, a page per game). The Orbit catalogue-v8 URL is added by default; you can add up to 15 more HTTPS catalogue URLs in *Sources & accounts* and each is read at start and on Refresh (at most 40 MiB, no redirect). It may be plain JSON you write or host yourself, or Orbit’s encrypted catalogue-v8 feed (AES-256-GCM) for files you may fetch (your own dumps, homebrew, anything free to share): a list of downloads, or an object with a `name` and the list under `releases`:

```json
{
  "name": "My shelf",
  "releases": [
    {
      "title": "My Homebrew",
      "url": "https://example.org/files/my-homebrew.pkg",
      "magnet": "magnet:?xt=urn:btih:…",
      "id": "my-homebrew-1.02",
      "gameId": "my-homebrew",
      "titleId": "ABCD00001",
      "platform": "ps5",
      "version": "01.02",
      "region": "EU",
      "contentFormat": "PKG",
      "sizeBytes": 123456789,
      "cover": "https://example.org/covers/my-homebrew.jpg",
      "description": "What it is.",
      "genre": "Action",
      "tags": ["Co-op"],
      "releaseDate": "2026-01-31",
      "password": "archive password, if any"
    }
  ]
}
```

Only `title` and one of `url` (https) or `magnet` are required; rows without them are left out. Rows with the same `gameId` (else `titleId`) are download options of one game. `sourceId` names the source in the filter (the catalogue's name unless given). The plugin reads no other catalogue format.

Not in this mode: sign-in in the browser (`sign_in`). No service is built in that needs one; a catalogue or link behind a login is not reachable yet.

## Connect to Orbit Zero (optional)

Press **Connect to Orbit Zero instead** in Config; **Use standalone downloads instead** goes back. Standalone downloads pause while an Orbit connection is in use. The plugin then asks Orbit Zero on this computer (port 34179) for a connection. Orbit Zero lets another app in only when you say so, once:

1. In Orbit Zero open Settings → Devices and turn on **Allow other apps**.
2. Approve **NitroLeaps** under Connected apps there.

The plugin notices by itself and opens Browse. Orbit Zero gives it a token of its own, kept in the plugin's state folder; it stays valid until you disconnect NitroLeaps in Orbit Zero. **Disconnect** in the plugin's Config tab stops it asking; **Connect to Orbit Zero** asks again. The PS5's address and pairing stay in Orbit Zero.

The direct connection to a PS5's Orbit service is still in the plugin, but its page (Devices) is hidden for now.

## Shared game library

Orbit Zero keeps the games it downloads to this computer in its download folder (Orbit Zero → Settings → Downloads; other apps cannot change it). When that folder is one of NitroLeaps' library folders, a finished game appears in the library: the plugin asks for a rescan when a download ends. The Config tab shows the folder; when it is not in the library, **Add this folder to the NitroLeaps library** asks the launcher to add it (the launcher asks you first).

## Security

- The plugin runs in the launcher's interpreter sandbox and sees only its own memory.
- Server URLs must be HTTP(S) origins without embedded credentials, query strings, fragments, or API paths.
- The launcher follows no redirect, and the plugin reports a 3xx answer as an error, so a token is never forwarded to another origin.
- Orbit Zero's app token and a PS5's pairing token are stored in the plugin's state folder (`<config>/plugins/orbit-store/settings.json`).

## What it does with an Orbit connection

With **Orbit Zero**:

- **Browse**: the catalogue as a list of covers, six to a row, sorted by title, that loads more games as you scroll to its end; search by title or title id; filters for platform, source and format (Orbit Zero does the searching). A game's page shows its description and download options and starts a download to this computer or to a PS5 drive, Direct or through TorBox.
- **Downloads**: active, finished, failed and cancelled downloads with progress and speed, and the transfer to the PS5; pause, resume, retry, **Send to PS5**, and **Install in NitroLeaps** for a finished package kept on this computer.
- Orbit Zero does not offer other apps favourites, saved filters, the other filters and sort orders, cancelling or removing a download, or its sources and accounts: use Orbit Zero for those.

With **a PS5 directly**:

- **Browse**: as above, with filters for collection, source (and "TorBox available"), format, genre, tag, score, playtime, region, platform, size and installed games; ten sort orders; favourites; filters saved on the server; provider verification on the server.
- **Downloads**: pause, resume, retry, cancel (keeping or deleting the partial file, asked first), queue order, replacement and refreshed links, archive passwords, removal from the list, direct HTTPS links, and **Install in NitroLeaps** for a finished package in a shared folder.
- **Sources & accounts**: the enabled sources; TorBox, Archive.org and Vikingfile accounts.
- **Config**: which Orbit drive is which library folder.

The plugin reads the server again every 10 seconds, every 3 on the Downloads page or while something is pending, and asks the launcher to rescan the library when a download finishes. Covers are shown when the catalogue gives an `https://` address for them.

## Tests

```sh
cargo test --target aarch64-apple-darwin
```

runs the plugin's state machine natively (use your host triple) and checks every view against the launcher's widget schema. Standalone mode is tested against a stand-in launcher and a stand-in TorBox account, not the live TorBox API.

## Reference tests

```sh
PYTHONDONTWRITEBYTECODE=1 python3 -m unittest -v test_orbit_plugin.py
```

These exercise the Python reference implementation and its in-memory Orbit contract fixture; they do not validate the WebAssembly plugin against a live server.


### Orbit catalogue-v8 encryption support

Standalone mode adds the Orbit Store `catalogue-v8.enc` feed by default. Additional HTTPS catalogues can be added in Sources & accounts. For an Orbit encrypted feed the plugin validates the `ORBITENC` envelope and decrypts AES-256-GCM purpose `FEED` (key id 1), authenticating the complete 24-byte header as AAD before parsing JSON. Plain JSON catalogues remain supported. The embedded key is explicitly a distributed scraping-resistance key, not a secret or a signing key.

**Launcher requirement:** the HTTP plugin host must support a 40 MiB response limit and `response_encoding:"base64"`, returning raw response bytes in `body_base64`. The current documented host API's 16 MiB cap and UTF-8 `body` field are not sufficient for arbitrary encrypted binary responses. This plugin patch requests the new behavior; it cannot enable it in the launcher itself.
# nitroleaps
# nitroleaps
# nitroleaps

### RAR passwords

The **RAR passwords** tab starts with `www.DLPSGAME.COM`, `[DLPSGAME.COM]`, `DLPSGAME.COM`, `dlpsgame.com`, `downloadgameps3.com`, and `hako`, in that order. Add passwords at the end of the list or remove any entry, including defaults; changes persist across restarts, including an empty list.

For downloads handled directly by the plugin, a RAR password error triggers sequential retries with the saved passwords. A catalogue password is used first when supplied. Each saved password is tried once per attempt; if all fail, Downloads offers manual password entry. Pressing **Retry** starts the current saved list again from the first password. Other extraction errors do not trigger password retries. Orbit-managed downloads use Orbit's extraction settings. RAR decryption support depends on the launcher's installed archive extractor.

**Refresh link** on a failed, paused, or cancelled direct download reopens its saved file page in the download dialog, captures the new URL, and resumes the same download. For older entries without a known source page, paste the original file page in the download card; the plugin remembers it after a successful refresh. Completed downloads and archives already waiting for extraction do not need a new download URL.

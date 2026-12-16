#!/usr/bin/env python3
"""Open the production desktop Slint tree with the prototype's sample catalog."""

import argparse
from html import escape
import json
from pathlib import Path
import shutil
import subprocess
import tempfile


REPO = Path(__file__).resolve().parents[1]
REFERENCE = REPO / "design/references/kazzu-universal"
APP = REPO / "crates/kazzu-app/ui/app.slint"


def time_label(seconds):
    minutes, seconds = divmod(seconds, 60)
    return f"{minutes}:{seconds:02d}"


def preview_data(screen, artwork_directory):
    catalog = json.loads((REFERENCE / "content.json").read_text(encoding="utf-8"))
    tracks = []
    for entry in catalog["tracks"]:
        cover = REFERENCE / "capas" / Path(entry["image"]).name
        if not cover.is_file():
            cover = APP.parent / "assets" / f"cover-{entry['id']}.svg"
        tracks.append({
            "id": entry["id"],
            "title": entry["title"],
            "artist": entry["artist"],
            "album": entry["album"],
            "cover": str(cover),
            "duration-label": time_label(entry["duration"]),
        })

    by_id = {track["id"]: track for track in tracks}
    albums = {}
    by_artist = {}
    for track in tracks:
        key = (track["album"], track["artist"])
        albums.setdefault(key, {
            "id": track["id"], "title": track["album"],
            "artist": track["artist"], "cover": track["cover"],
        })
        by_artist.setdefault(track["artist"], []).append(track)

    artists = [
        {"id": name, "name": name, "cover": songs[0]["cover"], "subtitle": f"{len(songs)} faixas"}
        for name, songs in by_artist.items()
    ]
    mixes = [
        {"id": artist["id"], "kind": "artist", "title": artist["name"],
         "subtitle": f"{len(by_artist[artist['name']])} " + ("música" if len(by_artist[artist["name"]]) == 1 else "músicas"),
         "cover": artist["cover"]}
        for artist in sorted(artists, key=lambda artist: -len(by_artist[artist["name"]]))[:4]
    ]
    playlists = []
    for i, item in enumerate(catalog["library"]["playlists"] + catalog["suggested"]):
        art = artwork_directory / f"playlist-{i}.svg"
        art.write_text(
            '<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200" viewBox="0 0 200 200">'
            f'<rect width="200" height="200" fill="{escape(item["art"])}"/>'
            f'<text x="100" y="118" fill="#fff" font-family="sans-serif" font-size="46" '
            f'font-weight="700" text-anchor="middle">{escape(item["glyph"])}</text></svg>',
            encoding="utf-8",
        )
        playlists.append({
            "id": f"playlist-{i}", "name": item["title"], "count-label": item["sub"],
            "covers": [str(art)],
        })
    moods = [
        {"id": item["track"], "kind": "mood", "title": item["title"],
         "tint": item["color"], "cover": by_id[item["track"]]["cover"]}
        for item in catalog["categories"]
    ]

    now = tracks[0]
    source = catalog["tracks"][0]
    state = {
        "adaptive-desktop": True,
        "tab": screen if screen in {"home", "explore", "library", "search", "settings"} else "home",
        "theme-mode": "dark",
        "home-state": "ready",
        "explore-state": "ready",
        "has-library": True,
        "loading": False,
        "source-label": "Catálogo de demonstração",
        "library-summary": f"{len(playlists)} playlists · {len(albums)} álbuns · {len(tracks)} faixas",
        "listening-summary": "694 min · 170 reproduções (demonstração)",
        "now": now,
        "now-art": now["cover"],
        "now-origin": now["album"],
        "now-source-line": "Qualidade · AAC 256 kbps (demonstração)",
        "has-now": True,
        "can-seek": True,
        "volume": 0.7,
        "progress": 0,
        "position-label": "0:00",
        "remaining-label": "−" + time_label(source["duration"]),
        "player-open": screen in {"player", "queue"},
        "queue-open": screen == "queue",
        "queue": tracks[1:8],
        "queue-summary": "A seguir · 7 músicas",
        "mixes": mixes,
        "quick-picks": tracks[:12],
        "recents": tracks[:8],
        "albums": list(albums.values())[:8],
        "library-albums": list(albums.values()),
        "library-artists": artists,
        "playlists": playlists,
        "trending": tracks[:8],
        "new-releases": list(albums.values())[8:16],
        "moods": moods,
        "highlights": [
            {"id": track["id"], "kind": "artist", "title": track["title"],
             "subtitle": track["artist"], "cover": track["cover"]}
            for track in tracks[12:20]
        ],
        "collections": [
            {"id": "liked", "title": "Curtidas", "count-label": "5 músicas",
             "covers": [track["cover"] for track in tracks[:4]]},
            {"id": "albums", "title": "Álbuns", "count-label": f"{len(albums)} álbuns",
             "covers": [track["cover"] for track in tracks[4:8]]},
            {"id": "playlists", "title": "Playlists", "count-label": f"{len(playlists)} playlists",
             "covers": [track["cover"] for track in tracks[8:12]]},
        ],
        "recent-searches": [track["title"] for track in tracks[:2]],
    }
    if screen == "search":
        state.update({
            "search-state": "results", "search-text": "Radiohead", "search-kind": 1,
            "search-songs": by_artist["Radiohead"],
        })
    return {"preview-desktop": True, "sidebar-expanded": True, "AppState": state}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "screen", nargs="?", default="home",
        choices=("home", "explore", "library", "search", "settings", "player", "queue"),
    )
    args = parser.parse_args()
    viewer = shutil.which("slint-viewer")
    if viewer is None:
        parser.exit(1, "Instale o Slint Viewer 1.19 e deixe slint-viewer no PATH.\n")
    with tempfile.TemporaryDirectory(prefix="kazzu-desktop-preview-") as directory:
        fixture = Path(directory) / "catalog.json"
        fixture.write_text(json.dumps(preview_data(args.screen, Path(directory)), ensure_ascii=False), encoding="utf-8")
        return subprocess.call([
            viewer, str(APP), "--edition", "1.19", "--style", "fluent",
            "--component", "AppWindow", "--load-data", str(fixture), "--auto-reload",
        ], cwd=REPO)


if __name__ == "__main__":
    raise SystemExit(main())

#!/usr/bin/env python3
"""Compare the pins of pins.env with the releases of the upstream projects.

Usage: python3 -I tools/kosit-parity/releases.py [PINS_ENV]

Prints, as a Markdown table, each upstream repository with its pinned release and
the releases published after it. Drafts and pre-releases do not count. Exit status:
0 nothing new, 1 a release nobody has looked at, 2 the check did not work.

A release that is known but cannot be used yet is named in SEEN_RELEASES of
pins.env (repository@tag, separated by spaces): it is listed, but is not new.

Reads the public GitHub API, with the token in GITHUB_TOKEN if there is one (it
only raises the rate limit).
"""

import json
import os
import re
import shlex
import sys
import urllib.request
from pathlib import Path

DOWNLOAD = re.compile(r"https://github\.com/([^/]+/[^/]+)/releases/download/([^/]+)/")


def read_pins(text):
    """The variables of pins.env."""
    pins = {}
    for word in shlex.split(text, comments=True):
        name, sep, value = word.partition("=")
        if not sep:
            raise ValueError(f"pins.env: not an assignment: {word}")
        pins[name] = value
    return pins


def pinned_releases(pins):
    """The (repository, tag) pairs the pins name."""
    out = []
    for name in ("KOSIT_URL", "CONFIG_URL", "TESTSUITE_URL"):
        match = DOWNLOAD.match(pins[name])
        if not match:
            raise ValueError(f"pins.env: {name} is not a GitHub release download")
        out.append(match.groups())
    out.append((pins["XRS_REPO"], pins["XRS_TAG"]))
    out.append((pins["CEN_REPO"], pins["CEN_TAG"]))
    return out


def newer(releases, tag):
    """The tags of the releases published after the one with this tag, oldest first."""
    public = [r for r in releases if not r["draft"] and not r["prerelease"]]
    pinned = [r["published_at"] for r in public if r["tag_name"] == tag]
    if not pinned:
        raise ValueError(f"the pinned release {tag} is not among the releases")
    later = sorted((r["published_at"], r["tag_name"]) for r in public)
    return [name for published, name in later if published > pinned[0]]


def report(pins, releases_of):
    """The Markdown table, and whether there is a release nobody has looked at."""
    seen = set(pins.get("SEEN_RELEASES", "").split())
    lines = ["| repository | pinned | newer releases |", "|---|---|---|"]
    found = False
    for repo, tag in pinned_releases(pins):
        cells = []
        for name in newer(releases_of(repo), tag):
            if f"{repo}@{name}" in seen:
                cells.append(f"{name} (seen)")
            else:
                cells.append(f"**{name}**")
                found = True
        lines.append(f"| {repo} | {tag} | {', '.join(cells) or '-'} |")
    return "\n".join(lines), found


def fetch(repo):
    request = urllib.request.Request(
        f"https://api.github.com/repos/{repo}/releases?per_page=100",
        headers={"Accept": "application/vnd.github+json", "User-Agent": "release-watch"},
    )
    if token := os.environ.get("GITHUB_TOKEN"):
        request.add_unredirected_header("Authorization", f"Bearer {token}")
    with urllib.request.urlopen(request, timeout=30) as response:
        return json.load(response)


def main():
    path = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).with_name("pins.env")
    try:
        table, found = report(read_pins(path.read_text("utf-8")), fetch)
    except (OSError, ValueError, KeyError) as e:
        print(f"release check failed: {type(e).__name__}: {e}", file=sys.stderr)
        return 2
    print(table)
    if found:
        print("\nNew releases in bold: see \"To move to a new KoSIT release\" in")
        print("tools/kosit-parity/README.md, or name them in SEEN_RELEASES of pins.env.")
    return int(found)


if __name__ == "__main__":
    sys.exit(main())

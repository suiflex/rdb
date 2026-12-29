"""Print release notes for a nightly built from the checked-out repository."""

import json
import os
import re
import subprocess
import sys
from pathlib import Path


def git(*args):
    return subprocess.check_output(["git", *args], text=True).strip()


def nightly_notes(tag, sha, url):
    # --always returns the abbreviated SHA if no reachable tag matches.
    for pattern in ("nightly-*", "v[0-9]*"):
        base = git("describe", "--abbrev=0", "--always", "--tags", "--match", pattern, "--exclude", tag, sha)
        if base.startswith(("nightly-", "v")):
            break
    else:
        base = None

    config = json.loads(Path("release-please-config.json").read_text())
    sections = {s["type"]: s["section"] for s in config["changelog-sections"] if not s.get("hidden")}
    groups = {title: [] for title in [*sections.values(), "Other Changes"]}
    revision = f"{base}..{sha}" if base else sha
    for line in git("log", "--no-merges", "--format=%H%x09%s", revision).splitlines():
        commit, _, subject = line.partition("\t")
        match = re.fullmatch(r"([a-z]+)(?:\(([^)]+)\))?!?:\s*(.+)", subject)
        section, title = "Other Changes", subject
        if match:
            kind, scope, description = match.groups()
            section = sections.get(kind, section)
            title = f"**{scope}:** {description}" if scope else description
        groups[section].append(f"- {title} ([{commit[:7]}]({url}/commit/{commit}))")

    print(f"Nightly build of `develop` at [`{sha[:12]}`]({url}/commit/{sha}).")
    if base:
        print(f"\n[Changes since {base}]({url}/compare/{base}...{sha})")
    for title, entries in groups.items():
        if entries:
            print(f"\n### {title}\n")
            print("\n".join(entries))
    if not any(groups.values()):
        print("\nNo new non-merge commits in this build.")


if __name__ == "__main__":
    nightly_notes(sys.argv[1], sys.argv[2], f"{os.environ['GITHUB_SERVER_URL']}/{os.environ['GITHUB_REPOSITORY']}")

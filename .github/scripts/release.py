#!/usr/bin/env python3
"""Prepare an xmrtui release from conventional commits.

Reads commits since the last v* tag, picks the next semantic version, prepends
the release section to CHANGELOG.md, bumps every Cargo manifest and lockfile,
and writes the GitHub release notes to a file.
"""

from __future__ import annotations

import argparse
import datetime
import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

SEMVER = re.compile(r"^v?(\d+)\.(\d+)\.(\d+)$")
CONVENTIONAL = re.compile(
    r"^(?P<type>[A-Za-z]+)(?:\((?P<scope>[^)]+)\))?(?P<bang>!)?:\s*(?P<desc>.+)$"
)
HEADER = """# Changelog

All notable changes to xmrtui are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
"""

MANIFESTS = (
    "crates/xmrtui-core/Cargo.toml",
    "crates/xmrtui-tui/Cargo.toml",
    "crates/xmrtui-mcp/Cargo.toml",
    "relay/Cargo.toml",
)
LOCKS = (
    ("Cargo.lock", ("xmrtui-core", "xmrtui-tui", "xmrtui-mcp")),
    ("relay/Cargo.lock", ("xmrtui-relay",)),
)

GROUP_ORDER = (
    "Breaking Changes",
    "Features",
    "Bug Fixes",
    "Security",
    "Performance",
    "Refactoring",
    "Documentation",
    "Build & CI",
    "Testing",
    "Chores",
    "Styling",
    "Reverts",
    "Other Changes",
)
KIND_GROUPS = {
    "feat": "Features",
    "fix": "Bug Fixes",
    "security": "Security",
    "perf": "Performance",
    "refactor": "Refactoring",
    "docs": "Documentation",
    "doc": "Documentation",
    "ci": "Build & CI",
    "build": "Build & CI",
    "test": "Testing",
    "tests": "Testing",
    "chore": "Chores",
    "style": "Styling",
    "revert": "Reverts",
    "other": "Other Changes",
}
RELEASE_TYPES = {
    "feat",
    "fix",
    "perf",
    "security",
    "refactor",
    "revert",
    "other",
}


def git(*args: str, check: bool = True) -> str:
    proc = subprocess.run(["git", *args], cwd=ROOT, text=True, capture_output=True)
    if check and proc.returncode != 0:
        sys.exit(f"git {' '.join(args)} failed: {proc.stderr.strip()}")
    return proc.stdout


def repo_url() -> str:
    slug = os.environ.get("GITHUB_REPOSITORY")
    if not slug:
        remote = git("config", "--get", "remote.origin.url").strip()
        match = re.search(r"github\.com[:/]([^/]+/[^/]+?)(?:\.git)?$", remote)
        if not match:
            sys.exit(f"cannot derive a GitHub repository from {remote!r}")
        slug = match.group(1)
    return f"https://github.com/{slug}"


def version_tags():
    tags = []
    for tag in git("tag", "--list", "v*").splitlines():
        match = SEMVER.match(tag)
        if match:
            tags.append((tuple(int(part) for part in match.groups()), tag))
    tags.sort(reverse=True)
    return tags


def collect_commits(rev_range: str):
    log = git(
        "log",
        "--no-merges",
        "--reverse",
        rev_range,
        "--format=%H%x1f%h%x1f%s%x1f%b%x1e",
    )
    commits = []
    for record in log.split("\x1e"):
        record = record.strip("\n")
        if not record:
            continue
        sha, short, subject, body = record.split("\x1f", 3)
        match = CONVENTIONAL.match(subject)
        if match:
            kind = match.group("type").lower()
            scope = match.group("scope")
            desc = match.group("desc").strip()
            breaking = bool(match.group("bang"))
        else:
            kind = "other"
            scope = None
            desc = subject.strip()
            breaking = False
        if re.search(r"(?m)^BREAKING[ -]CHANGE:\s*", body):
            breaking = True
        commits.append(
            {
                "sha": sha,
                "short": short,
                "subject": subject,
                "kind": kind,
                "scope": scope,
                "desc": desc,
                "breaking": breaking,
            }
        )
    return [c for c in commits if not c["subject"].startswith("chore(release):")]


def bump_version(version: str, level: str) -> str:
    major, minor, patch = (int(part) for part in version.split("."))
    if level == "major":
        return f"{major + 1}.0.0"
    if level == "minor":
        return f"{major}.{minor + 1}.0"
    return f"{major}.{minor}.{patch + 1}"


def render_section(
    version: str,
    date: str,
    commits,
    previous_tag: str | None,
    repo: str,
) -> tuple[str, str]:
    new_tag = f"v{version}"
    if previous_tag:
        compare = f"{repo}/compare/{previous_tag}...{new_tag}"
    else:
        compare = f"{repo}/commits/{new_tag}"

    groups = {name: [] for name in GROUP_ORDER}
    for commit in commits:
        group = KIND_GROUPS.get(commit["kind"], "Other Changes")
        scope = f"**{commit['scope']}**: " if commit["scope"] else ""
        desc = commit["desc"]
        if desc and desc[0].islower():
            desc = desc[0].upper() + desc[1:]
        line = f"- {scope}{desc} ([{commit['short']}]({repo}/commit/{commit['sha']}))"
        if commit["breaking"]:
            groups["Breaking Changes"].append(line)
        else:
            groups[group].append(line)

    lines = [f"## [{version}]({compare}) - {date}", ""]
    for name in GROUP_ORDER:
        if not groups[name]:
            continue
        lines.append(f"### {name}")
        lines.extend(groups[name])
        lines.append("")
    if len(lines) == 2:
        lines.extend(["No notable changes.", ""])
    section = "\n".join(lines).rstrip() + "\n"
    notes = section + f"\n**Full Changelog**: {compare}\n"
    return section, notes


def update_changelog(section: str, version: str) -> None:
    path = ROOT / "CHANGELOG.md"
    if path.exists():
        text = path.read_text()
        if re.search(rf"(?m)^## \[{re.escape(version)}\]", text):
            sys.exit(f"CHANGELOG.md already has a section for {version}")
        match = re.search(r"(?m)^## ", text)
        if match:
            before = text[: match.start()].rstrip()
            after = text[match.start() :].rstrip()
            updated = f"{before}\n\n{section}\n{after}\n"
        else:
            updated = text.rstrip() + "\n\n" + section
    else:
        updated = HEADER.rstrip() + "\n\n" + section
    path.write_text(updated)


def update_versions(version: str) -> None:
    for rel in MANIFESTS:
        path = ROOT / rel
        text = path.read_text()
        updated, count = re.subn(
            r'(?m)^version\s*=\s*"[^"]+"',
            f'version = "{version}"',
            text,
            count=1,
        )
        if count != 1:
            sys.exit(f"{rel}: could not find the package version")
        path.write_text(updated)

    for rel, packages in LOCKS:
        path = ROOT / rel
        if not path.exists():
            continue
        text = path.read_text()
        for name in packages:
            pattern = (
                rf'(?ms)(\[\[package\]\]\nname = "{re.escape(name)}"\nversion = )'
                rf'"[^"]+"'
            )
            text, count = re.subn(pattern, rf'\g<1>"{version}"', text)
            if count != 1:
                sys.exit(f"{rel}: could not find package {name}")
        path.write_text(text)


def write_github_output(
    path: str | None, released: bool, tag: str, version: str
) -> None:
    if not path:
        return
    with open(path, "a", encoding="utf-8") as handle:
        handle.write(f"released={'true' if released else 'false'}\n")
        if released:
            handle.write(f"tag={tag}\nversion={version}\n")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--bump",
        choices=("auto", "patch", "minor", "major"),
        default="auto",
        help="version bump to apply (auto derives it from conventional commits)",
    )
    parser.add_argument("--version", help="explicit X.Y.Z version to release")
    parser.add_argument("--notes-file", help="write the release notes to this file")
    parser.add_argument("--github-output", help="append step outputs to this file")
    args = parser.parse_args()

    tags = version_tags()
    previous_tag = tags[0][1] if tags else None
    current_version = tags[0][0] if tags else None
    if current_version is None:
        match = re.search(
            r'(?m)^version\s*=\s*"(\d+\.\d+\.\d+)"',
            (ROOT / MANIFESTS[0]).read_text(),
        )
        if not match:
            sys.exit("no release tag or package version found")
        current_version = tuple(int(part) for part in match.group(1).split("."))
        current_str = match.group(1)
    else:
        current_str = ".".join(str(part) for part in current_version)

    rev_range = f"{previous_tag}..HEAD" if previous_tag else "HEAD"
    commits = collect_commits(rev_range)
    if not commits:
        print(f"No commits since {previous_tag or 'the start of history'}; skipping.")
        write_github_output(args.github_output, False, "", "")
        return 0

    if args.version:
        match = re.fullmatch(r"v?(\d+\.\d+\.\d+)", args.version)
        if not match:
            sys.exit(f"invalid version: {args.version}")
        next_version = match.group(1)
        if tuple(int(p) for p in next_version.split(".")) <= current_version:
            sys.exit(f"version {next_version} must be greater than {current_str}")
    else:
        level = args.bump
        if level == "auto":
            worthy = any(c["breaking"] or c["kind"] in RELEASE_TYPES for c in commits)
            if not worthy:
                print("No release-worthy commits since the last tag; skipping.")
                write_github_output(args.github_output, False, "", "")
                return 0
            if any(c["breaking"] for c in commits):
                level = "major"
            elif any(c["kind"] == "feat" for c in commits):
                level = "minor"
            else:
                level = "patch"
        next_version = bump_version(current_str, level)

    tag = f"v{next_version}"
    if any(existing == tag for _, existing in tags):
        sys.exit(f"tag {tag} already exists")

    repo = repo_url()
    date = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d")
    section, notes = render_section(next_version, date, commits, previous_tag, repo)

    update_versions(next_version)
    update_changelog(section, next_version)
    if args.notes_file:
        Path(args.notes_file).write_text(notes)
    write_github_output(args.github_output, True, tag, next_version)
    print(
        f"Prepared {tag} with {len(commits)} commit(s) since {previous_tag or 'start'}."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

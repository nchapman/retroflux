"""Check local Markdown destinations in the Git checkout, without network access.

Handles the repository's inline links, reference definitions and ATX headings.
This is not a general Markdown renderer. Code examples are not navigation.
"""

import os
import posixpath
import re
import subprocess
import sys
from pathlib import Path
from urllib.parse import unquote, urlsplit


FENCE = re.compile(r"^ {0,3}(`{3,}|~{3,})")
HEADING = re.compile(r"^ {0,3}#{1,6}\s+(.+)")
LINK = re.compile(r"(?:\]\(\s*|^ {0,3}\[[^]]+\]:\s*)(?:<([^>]+)>|([^\s)]+))")


def parse(text):
    anchors = set()
    links = []
    fence = None
    for number, line in enumerate(text.splitlines(), 1):
        if fence:
            if re.fullmatch(rf" {{0,3}}{fence[0]}{{{len(fence)},}}\s*", line):
                fence = None
            continue
        if match := FENCE.match(line):
            fence = match[1]
            continue
        if match := HEADING.match(line):
            title = re.sub(r"\s+#+$", "", match[1]).strip().lower()
            title = re.sub(r"\[([^]]+)\]\([^)]+\)", r"\1", title)
            base = re.sub(r"[^\w -]", "", title).replace(" ", "-")
            anchor = base
            suffix = 0
            while anchor in anchors:
                suffix += 1
                anchor = f"{base}-{suffix}"
            anchors.add(anchor)
        for match in LINK.finditer(re.sub(r"`[^`]*`", "", line)):
            links.append((number, match[1] or match[2]))
    return anchors, links


def check(files, documents):
    targets = set(files)
    for path in files:
        targets.update(parent.as_posix() for parent in Path(path).parents)
    pages = {path: parse(text) for path, text in documents.items()}
    for source, (_, links) in pages.items():
        for number, link in links:
            try:
                url = urlsplit(link)
            except ValueError:
                yield f"{source}:{number}: malformed URL: {link}"
                continue
            if url.scheme or url.netloc:
                continue
            path = unquote(url.path)
            if path.startswith("/"):
                target = posixpath.normpath(path.lstrip("/"))
            elif path:
                target = posixpath.normpath(posixpath.join(posixpath.dirname(source), path))
            else:
                target = source
            if target not in targets:
                yield f"{source}:{number}: missing target: {link}"
            elif target in pages and url.fragment and unquote(url.fragment) not in pages[target][0]:
                yield f"{source}:{number}: missing heading: {link}"


def main():
    root = Path(__file__).resolve().parents[1]
    try:
        tracked = subprocess.check_output(["git", "ls-files", "-z"], cwd=root)
    except (OSError, subprocess.CalledProcessError) as error:
        print(f"Cannot list tracked files: {error}", file=sys.stderr)
        return 1

    docs = {}
    files = set()
    errors = []
    for path in os.fsdecode(tracked).split("\0"):
        try:
            if path and (root / path).is_file():
                files.add(path)
                if path.endswith(".md"):
                    docs[path] = (root / path).read_text(encoding="utf-8")
        except (OSError, UnicodeError) as error:
            errors.append(f"{path}: {error}")
    errors.extend(check(files, docs))
    for error in errors:
        print(error, file=sys.stderr)
    print(f"Checked local links in {len(docs)} Markdown files: {len(errors)} errors")
    return int(bool(errors))


if __name__ == "__main__":
    sys.exit(main())

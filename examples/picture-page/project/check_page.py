"""Checks index.html against the pictures in assets/ and prints, one JSON value per line:
pictures (picture files in assets/, known by their first bytes), on_page (how many of them an
<img> shows), missing_count (pictures or stylesheets the page names that are not there),
unused_count (pictures the page does not show) and problems (one line each). Exit 0 also when
something is wrong: that is a result, not an error."""

import json
import os
import sys
from html.parser import HTMLParser
from urllib.parse import unquote, urlparse

sys.dont_write_bytecode = True

SIGNATURES = {b"\x89PNG\r\n\x1a\n": "PNG", b"\xff\xd8\xff": "JPEG", b"GIF8": "GIF"}


def picture_kind(path):
    """The picture format of the file at `path` by its first bytes, else None."""
    try:
        with open(path, "rb") as handle:
            head = handle.read(12)
    except OSError:
        return None
    if head[:4] == b"RIFF" and head[8:12] == b"WEBP":
        return "WebP"
    return next((kind for magic, kind in SIGNATURES.items() if head.startswith(magic)), None)


class Page(HTMLParser):
    def __init__(self):
        super().__init__()
        self.images, self.styles, self.no_alt = [], [], []

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == "img" and attrs.get("src"):
            self.images.append(attrs["src"])
            if not (attrs.get("alt") or "").strip():
                self.no_alt.append(attrs["src"])
        if tag == "link" and "stylesheet" in (attrs.get("rel") or "") and attrs.get("href"):
            self.styles.append(attrs["href"])


def local(ref):
    """The file a page reference names, relative to the page, or None for one from the network."""
    parsed = urlparse(ref)
    if parsed.scheme or parsed.netloc:
        return None
    return os.path.normpath(unquote(parsed.path).lstrip("/"))


pictures = []
if os.path.isdir("assets"):
    for name in sorted(os.listdir("assets")):
        if picture_kind(os.path.join("assets", name)):
            pictures.append(os.path.normpath(os.path.join("assets", name)))

problems = []
page = Page()
try:
    with open("index.html", encoding="utf-8") as handle:
        page.feed(handle.read())
except OSError:
    problems.append("There is no index.html.")

shown, missing = set(), 0
for ref in page.images + page.styles:
    path = local(ref)
    if path is None:
        problems.append(f"{ref} comes from the network.")
    elif not os.path.isfile(path):
        missing += 1
        problems.append(f"{ref} is named on the page but is not there.")
    elif ref in page.images:
        shown.add(path)
for ref in page.no_alt:
    problems.append(f"The picture {ref} has no alt text.")
unused = [p for p in pictures if p not in shown]
for path in unused:
    problems.append(f"{path} is not on the page.")
if not pictures:
    problems.append("There is no picture in assets/.")

for problem in problems:
    print(problem)
print(json.dumps({"pictures": len(pictures)}))
print(json.dumps({"on_page": len(pictures) - len(unused)}))
print(json.dumps({"missing_count": missing}))
print(json.dumps({"unused_count": len(unused)}))
print(json.dumps({"problems": "\n".join(problems)}))

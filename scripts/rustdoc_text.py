#!/usr/bin/env python3
"""Print the rendered documentation of a crate as plain text, without its source.

This is what a caller sees who has only the documentation. A reviewer who reads this,
and not the code, can tell whether the documentation is enough. Run `cargo doc` first:

	cargo doc -p edd-journal-protocol --no-deps
	scripts/rustdoc_text.py target/doc/edd_journal_protocol
"""

import argparse
import re
import sys
from html.parser import HTMLParser
from pathlib import Path

VOID = {"area", "br", "col", "hr", "img", "input", "link", "meta", "source", "wbr"}
BLOCKS = {"p", "div", "section", "details", "summary", "dt", "dd", "dl", "table", "tr"}
# Links to the source, and buttons.
DROPPED_CLASSES = {"src", "anchor", "doc-anchor", "tooltip", "hideme", "sub-heading", "example-wrap-button", "since"}
DROPPED_TAGS = {"script", "style", "button", "rustdoc-toolbar", "rustdoc-topbar", "nav", "wbr"}
# What the compiler or a derive adds says nothing about the crate.
DROPPED_IDS = {
	"synthetic-implementations",
	"synthetic-implementations-list",
	"blanket-implementations",
	"blanket-implementations-list",
}
TRAITS = "trait-implementations-list"


class Text(HTMLParser):
	"""Collects the text of the main content of one page."""

	def __init__(self):
		super().__init__(convert_charrefs=True)
		self.out = []
		self.open = []
		self.dropped = 0
		self.main = 0
		self.pre = 0
		self.lists = []

	def write(self, text):
		if self.main and not self.dropped:
			self.out.append(text)

	def handle_starttag(self, tag, attrs):
		attrs = dict(attrs)
		classes = set((attrs.get("class") or "").split())
		if tag in VOID:
			if tag == "br":
				self.write("\n")
			return
		drop = (
			tag in DROPPED_TAGS
			or bool(classes & DROPPED_CLASSES)
			or attrs.get("id") in DROPPED_IDS
			# Which traits a type has matters, but not the list of their methods.
			or ("impl-items" in classes and any(name == TRAITS for *_, name in self.open))
		)
		main = tag == "section" and attrs.get("id") == "main-content"
		self.open.append((tag, drop, main, attrs.get("id")))
		self.dropped += drop
		self.main += main
		if tag == "pre":
			self.write("\n```\n")
			self.pre += 1
		elif re.fullmatch("h[1-6]", tag):
			self.write("\n\n" + "#" * int(tag[1]) + " ")
		elif tag in ("ol", "ul"):
			self.lists.append(0 if tag == "ol" else None)
			self.write("\n")
		elif tag == "li":
			number = self.lists[-1] if self.lists else None
			if number is None:
				self.write("\n- ")
			else:
				self.lists[-1] = number + 1
				self.write(f"\n{number + 1}. ")
		elif tag in BLOCKS or "structfield" in classes or "variant" in classes:
			self.write("\n")
		elif tag in ("td", "th"):
			self.write(" | ")

	def handle_endtag(self, tag):
		if tag in VOID or not any(tag == name for name, *_ in self.open):
			return
		while self.open:
			name, drop, main, _ = self.open.pop()
			if name == "pre":
				self.pre -= 1
				self.write("\n```\n")
			elif name in ("ol", "ul"):
				self.lists.pop()
				self.write("\n")
			elif name in BLOCKS or re.fullmatch("h[1-6]", name):
				self.write("\n")
			self.dropped -= drop
			self.main -= main
			if name == tag:
				return

	def handle_data(self, data):
		self.write(data if self.pre else re.sub(r"\s+", " ", data))


def read(page):
	parser = Text()
	parser.feed(page.read_text(encoding="utf-8"))
	text = "".join(parser.out).replace("\u200b", "")
	lines = [line.rstrip() for line in text.splitlines()]
	text = re.sub(r"\n{3,}", "\n\n", "\n".join(lines)).strip()
	text = re.sub(r"(?m)^#+ (impl[ <].*)$", r"\1", text)
	text = re.sub(r"(?m)^impl .*StructuralPartialEq for .*\n?", "", text)
	return re.sub(r"(?m)^(impl[ <].*)\n\n(?=impl[ <])", r"\1\n", text).strip()


def order(root, page):
	"""Modules before their items, and the crate first."""
	parts = page.relative_to(root).parts
	return (parts[:-1], parts[-1] != "index.html", parts[-1])


def main():
	parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
	parser.add_argument("crates", nargs="+", type=Path, help="target/doc/<crate>, from cargo doc")
	for root in parser.parse_args().crates:
		pages = [page for page in root.rglob("*.html") if page.name != "all.html"]
		if not pages:
			sys.exit(f"{root}: no pages; run cargo doc first")
		for page in sorted(pages, key=lambda page: order(root, page)):
			text = read(page)
			if text:
				print(f"\n{'=' * 78}\n{root.name}/{page.relative_to(root)}\n{'=' * 78}\n{text}")


if __name__ == "__main__":
	main()

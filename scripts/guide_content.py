"""Publish the same terms Ask Studio uses, with stable, searchable links."""
from html import escape
import json
from pathlib import Path
import re
import unicodedata

GUIDE = Path(__file__).resolve().parents[1] / "crates/ovp-help/guide"


def glossary(chapters):
    entries = json.loads((GUIDE / "glossary.json").read_text(encoding="utf-8"))
    used = set(re.findall(r'\bid="([^"]+)"', chapters))
    headings = {}
    for term in sorted(entries, key=lambda entry: entry["term"].casefold()):
        word = term["term"]
        base = unicodedata.normalize("NFKD", word).encode("ascii", "ignore").decode().lower()
        anchor = "term-" + re.sub(r"[^a-z0-9]+", "-", base).strip("-")
        if anchor in used or anchor == "term-":
            raise ValueError(f"Check glossary heading {word}")
        used.add(anchor)
        topic = term["topic"]
        if f'id="{topic}"' not in chapters:
            raise ValueError(f"Missing related topic {topic} for {word}")
        headings[anchor] = term
    letters = {}
    for anchor, entry in headings.items():
        letters.setdefault(entry["term"][0].upper(), anchor)
    jumps = " · ".join(f'<a href="#{anchor}">{escape(letter)}</a>' for letter, anchor in letters.items())
    parts = ['<section id="glossary">', '<h2>Editing glossary</h2>',
             '<p>Look up a word you see in Studio. Each example links to a task you can try.</p>',
             f'<nav aria-label="Glossary by letter">{jumps}</nav>']
    for anchor, term in headings.items():
        aliases = escape(" ".join(term.get("aliases", [])), quote=True)
        parts.extend([
            f'<h3 id="{anchor}" data-search="{aliases}">{escape(term["term"])}</h3>',
            f'<p>{escape(term["meaning"])}</p>',
            f'<p>{escape(term["example"])}</p>',
            f'<p><a href="#{escape(term["topic"])}">Related instructions</a> · '
            '<a href="#glossary">Back to glossary</a></p>',
        ])
    return "\n".join(parts + ["</section>"])

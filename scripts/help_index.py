"""Extract passages and stable citations from the exact offline Studio manual."""
from html.parser import HTMLParser
import json
import re


class Guide(HTMLParser):
    def __init__(self):
        super().__init__()
        self.topics = []
        self.seen = set()
        self.section = self.block = None
        self.words = []
        self.order = 0
        self.chapter = ""

    def handle_starttag(self, tag, attrs):
        if tag == "section":
            self.section = dict(attrs)["id"]
        # Glossary terms have their own exact matcher in ovp-help. Adding
        # them as competing procedures would dilute ordinary task search.
        elif self.section == "glossary":
            return
        elif self.section and tag == "ol":
            self.order = 1
        elif self.section and tag in ("h2", "h3", "p", "li"):
            if self.block:
                raise ValueError(f"Check nested {tag} in {self.section}")
            self.editor = dict(attrs).get("data-editor")
            if self.editor is not None and (tag != "p" or self.editor not in ("mac", "portable")):
                raise ValueError(f"Invalid editor-specific paragraph in {self.section}")
            self.block = tag
            self.words.clear()
            if tag in ("h2", "h3"):
                anchor = self.section if tag == "h2" else dict(attrs)["id"]
                if anchor in self.seen or not re.fullmatch("[a-z0-9-]+", anchor):
                    raise ValueError(f"Invalid or duplicate help anchor: {anchor}")
                self.seen.add(anchor)
                self.topics.append({"id": anchor, "passages": []})

    def handle_data(self, data):
        if self.block:
            self.words.append(data)

    def handle_endtag(self, tag):
        if tag == "section":
            self.section = None
        elif tag == "ol":
            self.order = 0
        elif self.block == tag:
            text = " ".join("".join(self.words).split())
            topic = self.topics[-1]
            if tag in ("h2", "h3"):
                if tag == "h2":
                    self.chapter = text
                topic.update(title=text, chapter=self.chapter)
            elif text:
                if tag == "li" and self.order:
                    text = f"{self.order}. {text}"
                    self.order += 1
                # Keep source numbers stable across editions for follow-ups
                # and citations. Numbered steps are shared by both editors.
                if self.editor or "editors" in topic:
                    topic.setdefault("editors", [None] * len(topic["passages"])).append(self.editor)
                topic["passages"].append(text)
            self.block = None


def index(manual):
    guide = Guide()
    guide.feed(manual)
    guide.close()
    if guide.block or guide.section or not guide.seen:
        raise ValueError("Incomplete Studio help chapters")
    for topic in guide.topics:
        if "editors" in topic and not {"mac", "portable"} <= set(topic["editors"]):
            raise ValueError(f"Supply both editor instructions for {topic['id']}")
    # An empty chapter heading contributes its breadcrumb to each child.
    entries = [json.dumps(t, ensure_ascii=False) for t in guide.topics if t["passages"]]
    return "[\n" + ",\n".join(entries) + "\n]\n"

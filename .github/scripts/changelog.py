"""Print a version's section of CHANGELOG.md; fail if it's missing or empty.

Usage: changelog.py <version or tag>
"""
import re
import sys

version = sys.argv[1].removeprefix("v")
with open("CHANGELOG.md", encoding="utf-8") as f:
    sections = re.split(r"^## ", f.read(), flags=re.M)[1:]
for section in sections:
    heading, _, body = section.partition("\n")
    if heading.split()[:1] == [version]:
        if not body.strip():
            sys.exit(f"CHANGELOG.md: the section for {version} is empty")
        # Release pages show line breaks as they are, so join wrapped lines.
        print(re.sub(r"(?<!\n)\n(?!\n|#|\s*- )\s*", " ", body.strip()))
        break
else:
    sys.exit(f"CHANGELOG.md has no section for {version}: add '## {version} (date)'")

#!/usr/bin/env python3
"""Reports which Keiyoushi extensions Noctra can't read yet, and why.

Groups every extension in a keiyoushi/extensions-source checkout by its site
theme, counts how many each Noctra template reads, and for the rest names what
stops them: a theme with no template yet, or the override that makes
`keiyoushi_sites.py` leave a site out. Use it to pick the next template or the
next override a template should learn.

Usage: python3 tools/keiyoushi_report.py <extensions-source checkout> [top N]
"""

import re
import sys
from collections import Counter
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import keiyoushi_sites as ks  # noqa: E402

# Standalone extensions: what the source class extends.
STANDALONE_BASE = re.compile(r"(?:class|object)\s+\w+[^{]*?:\s*(\w+)\s*\(")


def main() -> int:
    if len(sys.argv) not in (2, 3):
        print(__doc__.strip().splitlines()[-1], file=sys.stderr)
        return 2
    source = Path(sys.argv[1])
    top = int(sys.argv[2]) if len(sys.argv) == 3 else 25

    per_theme: Counter[str] = Counter()
    langs: dict[str, Counter[str]] = {}
    readable: Counter[str] = Counter()
    reasons: dict[str, Counter[str]] = {}
    standalone: Counter[str] = Counter()
    total = 0
    for build_file in sorted(source.glob("src/*/*/build.gradle.kts")):
        total += 1
        theme = ks.THEME.search(build_file.read_text(encoding="utf-8"))
        if not theme:
            kotlin = "\n".join(p.read_text(encoding="utf-8") for p in sorted(build_file.parent.glob("src/**/*.kt")))
            base = STANDALONE_BASE.search(kotlin)
            standalone[base.group(1) if base else "?"] += 1
            continue
        theme = theme.group(1)
        per_theme[theme] += 1
        langs.setdefault(theme, Counter())[build_file.parent.parent.name] += 1
        if theme not in ks.STRING_OPTIONS:
            continue
        if ks.read_extension(build_file):
            readable[theme] += 1
        else:
            reasons.setdefault(theme, Counter())[ks.skip_reason] += 1

    themed = sum(per_theme.values())
    print(f"{total} extensions: {themed} on a shared theme, {total - themed} standalone")
    print(f"Noctra reads {sum(readable.values())} of them\n")

    print("Themes by size (sites read / sites):")
    for theme, n in per_theme.most_common():
        mark = "" if theme in ks.STRING_OPTIONS else "  no template"
        lang = " ".join(f"{k}:{v}" for k, v in langs[theme].most_common(4))
        print(f"  {theme:24} {readable[theme]:4} / {n:4}{mark}  ({lang})")

    for theme, counter in sorted(reasons.items(), key=lambda kv: -sum(kv[1].values())):
        print(f"\n{theme}: {sum(counter.values())} left out, by first blocker:")
        for reason, n in counter.most_common(top):
            print(f"  {n:4}  {reason}")

    print("\nStandalone extensions by base class:")
    for base, n in standalone.most_common(10):
        print(f"  {n:4}  {base}")
    return 0


if __name__ == "__main__":
    sys.exit(main())

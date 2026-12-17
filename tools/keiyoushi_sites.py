#!/usr/bin/env python3
"""Lists the Keiyoushi extensions that Noctra's template plugins can read.

Keiyoushi (github.com/keiyoushi/extensions-source) builds many of its extensions on
shared site themes. For the themes Noctra has a template plugin for (Madara and
MangaThemesia), this reads each extension's build file and Kotlin source and writes
`sites/keiyoushi.json`: package name -> template id and the site's own settings
(selectors, URL paths, how it loads chapters). The app matches that file against
the Keiyoushi list the user adds, so those sites become sources.

An extension is left out when it replaces the theme's parsing with code of its own,
since the template's defaults would then read the site wrongly.

Usage: python3 tools/keiyoushi_sites.py <extensions-source checkout> <output.json>
"""

import json
import re
import sys
from pathlib import Path

PACKAGE_PREFIX = "eu.kanade.tachiyomi.extension"

# Overridden functions that don't change how pages are read.
HARMLESS_FUNCTIONS = {
    "configureClient",  # rate limits; checked below for interceptors
    "configureHeaders",
    "setupPreferenceScreen",
    "getFilterList",
    "fetchFilterData",
    "parseGenres",
    "addTo",
    "processThumbnail",
    "imageFromElement",
    "imgAttr",
    "parseChapterDate",
    "getRelatedMangaList",
    "getMangaByUrl",
    "getHomeUrl",
    "toString",
}

# Kotlin member -> option name, per theme. Only plain string literals are taken.
STRING_OPTIONS = {
    "madara": {
        "mangaSubString": "manga_path",
        "ajaxTemplate": "ajax_template",
        "genreDirectory": "genre_path",
        "archiveSelector": "archive_selector",
        "archiveUrlSelector": "archive_link_selector",
        "searchCardSelector": "search_selector",
        "nextPageSelector": "next_page_selector",
        "mangaDetailsSelectorTitle": "title_selector",
        "mangaDetailsSelectorAuthor": "author_selector",
        "mangaDetailsSelectorArtist": "artist_selector",
        "mangaDetailsSelectorStatus": "status_selector",
        "mangaDetailsSelectorDescription": "description_selector",
        "mangaDetailsSelectorThumbnail": "thumbnail_selector",
        "mangaDetailsSelectorGenre": "genre_selector",
        "chapterListSelector": "chapter_selector",
        "chapterNameSelector": "chapter_name_selector",
        "chapterUrlSelector": "chapter_link_selector",
        "chapterDateSelector": "chapter_date_selector",
        "pageListParseSelector": "page_selector",
    },
    "mangathemesia": {
        "mangaUrlDirectory": "manga_path",
        "searchMangaSelector": "list_selector",
        "searchMangaNextPageSelector": "next_page_selector",
        "seriesDetailsSelector": "details_selector",
        "seriesTitleSelector": "title_selector",
        "seriesDescriptionSelector": "description_selector",
        "seriesThumbnailSelector": "thumbnail_selector",
        "seriesGenreSelector": "genre_selector",
        "seriesStatusSelector": "status_selector",
        "seriesAuthorSelector": "author_selector",
        "seriesArtistSelector": "artist_selector",
        "chapterListSelector": "chapter_selector",
        "pageSelector": "page_selector",
    },
}

# Base classes Noctra's templates stand in for, per theme.
BASES = {
    "madara": {"Madara": {"list": "ajax"}, "MadaraNoAjax": {"list": "html"}},
    "mangathemesia": {"MangaThemesia": {}},
}

THEME = re.compile(r'\btheme\s*=\s*"(\w+)"')
STRING_MEMBER = r'override\s+(?:val|fun)\s+{name}\s*(?:\(\s*\))?\s*(?::\s*String\??\s*)?(?:get\(\)\s*)?=\s*"((?:[^"\\$]|\\.)*)"\s*(?:\n|$|;)'
CHAPTER_MODE = re.compile(r"override\s+val\s+chapterMode\s*(?:get\(\)\s*)?=\s*ChapterMode\.(\w+)")
BOOL_MEMBER = r"override\s+val\s+{name}\s*(?::\s*Boolean\s*)?(?:get\(\)\s*)?=\s*(true|false)"
FUNCTIONS = re.compile(r"override\s+(?:suspend\s+)?fun\s+(?:[\w.<>?]+\.)?(\w+)\s*\(")
BASE_CLASS = re.compile(r"(?:class|object)\s+\w+[^{]*?:\s*(\w+)\s*\(")
CLIENT_BLOCK = re.compile(r"override\s+fun\s+configureClient\s*\([^)]*\)[^{=]*[{=]([\s\S]*?)(?:\n    }|\n\n)")


def kotlin_unescape(s: str) -> str:
    return s.encode().decode("unicode_escape") if "\\" in s else s


def read_extension(build_file: Path):
    """Returns (package, site) for a readable extension, else None."""
    build = build_file.read_text(encoding="utf-8")
    theme = THEME.search(build)
    if not theme or theme.group(1) not in STRING_OPTIONS:
        return None
    theme = theme.group(1)
    ext_dir = build_file.parent
    lang, name = ext_dir.parent.name, ext_dir.name
    package = f"{PACKAGE_PREFIX}.{lang}.{name}"
    kotlin = "\n".join(p.read_text(encoding="utf-8") for p in sorted(ext_dir.glob("src/**/*.kt")))

    base = BASE_CLASS.search(kotlin)
    base_name = base.group(1) if base else None
    if base_name not in BASES[theme]:
        return None
    options = dict(BASES[theme][base_name])

    for function in FUNCTIONS.findall(kotlin):
        if function in HARMLESS_FUNCTIONS:
            continue
        if function in STRING_OPTIONS[theme] and re.search(STRING_MEMBER.format(name=function), kotlin):
            continue
        return None
    client = CLIENT_BLOCK.search(kotlin)
    if client and "Interceptor" in client.group(1):
        return None  # rewrites requests or images in ways a template can't

    for member, option in STRING_OPTIONS[theme].items():
        found = re.search(STRING_MEMBER.format(name=member), kotlin)
        if found:
            options[option] = kotlin_unescape(found.group(1))
    if theme == "madara":
        mode = CHAPTER_MODE.search(kotlin)
        if mode:
            options["chapter_mode"] = mode.group(1)
        for member, option in (("filterNonMangaItems", "manga_only"), ("archivePathFromHome", "archive_path_from_home")):
            found = re.search(BOOL_MEMBER.format(name=member), kotlin)
            if found:
                options[option] = found.group(1)
    if "manga_path" in options:
        options["manga_path"] = options["manga_path"].strip("/")
    return package, {"template": theme, "options": options} if options else {"template": theme}


def main() -> int:
    if len(sys.argv) != 3:
        print(__doc__.strip().splitlines()[-1], file=sys.stderr)
        return 2
    source, out = Path(sys.argv[1]), Path(sys.argv[2])
    sites, skipped = {}, 0
    for build_file in sorted(source.glob("src/*/*/build.gradle.kts")):
        if not THEME.search(build_file.read_text(encoding="utf-8")):
            continue
        found = read_extension(build_file)
        if found:
            package, site = found
            sites[package] = site
        elif re.search(r'theme\s*=\s*"(madara|mangathemesia)"', build_file.read_text(encoding="utf-8")):
            skipped += 1
    if not sites:
        print(f"no sites found under {source}: is it a keiyoushi/extensions-source checkout?", file=sys.stderr)
        return 1
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps({"sites": sites}, indent=1, sort_keys=True) + "\n", encoding="utf-8")
    per_theme = {}
    for site in sites.values():
        per_theme[site["template"]] = per_theme.get(site["template"], 0) + 1
    print(f"wrote {len(sites)} sites to {out} ({per_theme}); {skipped} left out for custom parsing")
    return 0


if __name__ == "__main__":
    sys.exit(main())

#!/usr/bin/env python3
"""Lists the Keiyoushi extensions that Noctra's template plugins can read.

Keiyoushi (github.com/keiyoushi/extensions-source) builds many of its extensions on
shared site themes. For the themes Noctra has a template plugin for (Madara,
MangaThemesia, ZeistManga, Keyoapp, MangaHub, WPComics, MangaBox and Manga Catalog),
this reads each extension's build file and Kotlin source and writes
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
    "zeistmanga": {
        "chapterCategory": "chapter_category",
        "popularMangaSelector": "popular_selector",
        "popularMangaSelectorTitle": "popular_title_selector",
        "popularMangaSelectorUrl": "popular_url_selector",
        "mangaDetailsSelector": "details_selector",
        "mangaDetailsSelectorThumbnail": "thumbnail_selector",
        "mangaDetailsSelectorDescription": "description_selector",
        "mangaDetailsSelectorGenres": "genre_selector",
        "mangaDetailsSelectorAuthor": "author_selector",
        "mangaDetailsSelectorArtist": "artist_selector",
        "mangaDetailsSelectorStatus": "status_selector",
        "mangaDetailsSelectorInfo": "info_selector",
        "mangaDetailsSelectorInfoTitle": "info_title_selector",
        "mangaDetailsSelectorInfoDescription": "info_value_selector",
        "mangaDetailsSelectorAltName": "alt_name_selector",
        "pageListSelector": "page_selector",
    },
    "keyoapp": {
        "popularMangaSelector": "popular_selector",
    },
    "mangahub": {
        "mangaSource": "source",
    },
    "wpcomics": {
        "popularPath": "popular_path",
        "searchPath": "search_path",
        "mangaUrlDirectory": "manga_path",
        "gmtOffset": "gmt_offset",
    },
    # These two take their options from code: see THEME_OPTIONS.
    "mangabox": {},
    "mangacatalog": {},
}

# Kotlin Boolean member -> option name, per theme.
BOOL_OPTIONS = {
    "madara": {"filterNonMangaItems": "manga_only", "archivePathFromHome": "archive_path_from_home"},
    "zeistmanga": {
        "supportsLatest": "supports_latest",
        "hasFilters": "filters",
        "preferChapterUpdatedDate": "chapter_updated_date",
        "useNewChapterFeed": "new_chapter_feed",
        "useOldChapterFeed": "old_chapter_feed",
    },
    "wpcomics": {"useChapterListApi": "chapter_api"},
}

# Themes whose `override val`s are checked too: a member the template doesn't read
# changes how the site works, so such sites are left out. (Madara and MangaThemesia
# predate this check and keep their own rules.)
STRICT_THEMES = {"zeistmanga", "keyoapp", "mangahub", "wpcomics", "mangabox", "mangacatalog"}

# Members of the strict themes that don't change how pages are read.
HARMLESS_VALS = {
    "hasStatusFilter",
    "hasTypeFilter",
    "hasLanguageFilter",
    "hasGenreFilter",
    "supportsFilterFetching",
    "supportRelatedMangasBySearch",
    "supportsRelatedMangas",
}

# Per theme: members the template copes with (read by THEME_OPTIONS, or done the
# template's way already), so overriding them doesn't leave a site out.
THEME_HARMLESS = {
    # Mangabat and Manganato only add a "migrate" message for old addresses; the
    # template derives Mangakakalot's slugs from titles the same way it does.
    "mangabox": {"mirrorLegacyMap", "getMangaUrl", "computeMangaSlug"},
    # The template reads both Manga Catalog layouts (see mangacatalog_options).
    "mangacatalog": {"sourceList", "mangaDetailsParse", "chapterListSelector", "chapterFromElement", "pageListParse"},
}

# Interceptors of a theme's own base class, which a template doesn't need.
BASE_INTERCEPTORS = {"mangabox": {"mergeImagesInterceptor", "useAltCdnInterceptor"}}

# Overridden functions that set a known option: name -> (literal body, option, value).
FUNCTION_OPTIONS = {
    "wpcomics": {"getSortList": ("netTruyenSortList()", "sort", "nettruyen")},
}

# Members a strict theme's sites must set.
REQUIRED = {"mangahub": ["source"]}

# Base classes Noctra's templates stand in for, per theme.
BASES = {
    "madara": {"Madara": {"list": "ajax"}, "MadaraNoAjax": {"list": "html"}},
    "mangathemesia": {"MangaThemesia": {}},
    "zeistmanga": {"ZeistManga": {}},
    "keyoapp": {"Keyoapp": {"variant": "classic"}, "KeyoappV2": {"variant": "v2"}},
    "mangahub": {"MangaHub": {}},
    "wpcomics": {"WPComics": {}},
    "mangabox": {"MangaBox": {}},
    "mangacatalog": {"MangaCatalog": {}},
}

THEME = re.compile(r'\btheme\s*=\s*"(\w+)"')
STRING_MEMBER = r'override\s+(?:val|fun)\s+{name}\s*(?:\(\s*\))?\s*(?::\s*String\??\s*)?(?:get\(\)\s*)?=\s*"((?:[^"\\$]|\\.)*)"\s*(?:\n|$|;)'
CHAPTER_MODE = re.compile(r"override\s+val\s+chapterMode\s*(?:get\(\)\s*)?=\s*ChapterMode\.(\w+)")
VALS = re.compile(r"override\s+val\s+(\w+)")
FUNCTION_BODY = r"override\s+fun\s+{name}\s*\(\s*\)\s*(?::\s*[\w<>?,. ]+)?=\s*([^\n]+)"
BOOL_MEMBER = r"override\s+val\s+{name}\s*(?::\s*Boolean\s*)?(?:get\(\)\s*)?=\s*(true|false)"
FUNCTIONS = re.compile(r"override\s+(?:suspend\s+)?fun\s+(?:[\w.<>?]+\.)?(\w+)\s*\(")
BASE_CLASS = re.compile(r"(?:class|object)\s+\w+[^{]*?:\s*(\w+)\s*\(")
CLIENT_BLOCK = re.compile(r"override\s+fun\s+configureClient\s*\([^)]*\)[^{=]*[{=]([\s\S]*?)(?:\n    }|\n\n)")


FIRST_URL = re.compile(r'"(https?://[^"]+)"')
LEGACY_ENTRY = r'"{url}"\s+to\s+(true|false)'
CATALOG_ENTRY = re.compile(
    r'(?:Pair\(\s*"((?:[^"\\]|\\.)*)"\s*,\s*|"((?:[^"\\]|\\.)*)"\s+to\s+)"\$baseUrl(/[^"]*)"'
)
CATALOG_BARE = re.compile(r'(?:Pair\(\s*"[^"]*"\s*,\s*|"[^"]*"\s+to\s+)baseUrl\b')
CATALOG_CHAPTERS = re.compile(r'override\s+fun\s+chapterListSelector\s*\(\s*\)\s*(?::\s*String\s*)?=\s*"([^"]*)"')
CATALOG_PAGES = re.compile(r"override\s+fun\s+pageListParse[\s\S]*?(?:\n    }|\n\n)")
# chapterListSelector values whose rows the template reads.
CATALOG_CHAPTER_LISTS = {"div.w-full > div.bg-bg-secondary > div.grid", "div.w-full div.grid div.col-span-4", "tbody > tr"}


def mangabox_options(build: str, kotlin: str):
    """`legacy` when the site's default address is still on MangaBox's older design."""
    first = FIRST_URL.search(build[build.find("source") :])
    if not first:
        return "no address"
    legacy = re.search(LEGACY_ENTRY.format(url=re.escape(first.group(1))), kotlin)
    return {"legacy": "true"} if legacy and legacy.group(1) == "true" else {}


def mangacatalog_options(build: str, kotlin: str):
    """`series`: the site's series, as JSON `[name, path]` pairs."""
    kotlin = re.sub(r"^\s*//.*$", "", kotlin, flags=re.M)  # series left commented out
    chapters = CATALOG_CHAPTERS.search(kotlin)
    if "chapterListSelector" in kotlin and (not chapters or chapters.group(1) not in CATALOG_CHAPTER_LISTS):
        return "fun chapterListSelector"  # chapters the template can't find
    pages = CATALOG_PAGES.search(kotlin)
    if pages and "pages__img" not in pages.group(0) and "js-page" not in pages.group(0):
        return "fun pageListParse"  # images somewhere else on the page
    if CATALOG_BARE.search(kotlin):
        return "series at the site's own address"
    series = [[kotlin_unescape(a or b), path] for a, b, path in CATALOG_ENTRY.findall(kotlin)]
    if not series:
        return "no series"
    return {"series": json.dumps(series, ensure_ascii=False, separators=(",", ":"))}


# Themes whose options come from code rather than from string members: each returns
# the options, or why the site is left out.
THEME_OPTIONS = {"mangabox": mangabox_options, "mangacatalog": mangacatalog_options}


def kotlin_unescape(s: str) -> str:
    return s.encode().decode("unicode_escape") if "\\" in s else s


# Why the last extension read_extension() looked at was left out (for reports).
skip_reason = ""


def skip(reason: str) -> None:
    global skip_reason
    skip_reason = reason
    return None


def read_extension(build_file: Path):
    """Returns (package, site) for a readable extension, else None."""
    build = build_file.read_text(encoding="utf-8")
    theme = THEME.search(build)
    if not theme or theme.group(1) not in STRING_OPTIONS:
        return skip("no template for this theme")
    theme = theme.group(1)
    ext_dir = build_file.parent
    lang, name = ext_dir.parent.name, ext_dir.name
    package = f"{PACKAGE_PREFIX}.{lang}.{name}"
    kotlin = "\n".join(p.read_text(encoding="utf-8") for p in sorted(ext_dir.glob("src/**/*.kt")))

    base = BASE_CLASS.search(kotlin)
    base_name = base.group(1) if base else None
    if base_name not in BASES[theme]:
        return skip(f"base class {base_name}")
    options = dict(BASES[theme][base_name])

    harmless = THEME_HARMLESS.get(theme, set())
    for function in FUNCTIONS.findall(kotlin):
        if function in HARMLESS_FUNCTIONS or function in harmless:
            continue
        if function in STRING_OPTIONS[theme] and re.search(STRING_MEMBER.format(name=function), kotlin):
            continue
        known = FUNCTION_OPTIONS.get(theme, {}).get(function)
        body = re.search(FUNCTION_BODY.format(name=function), kotlin) if known else None
        if known and body and body.group(1).strip() == known[0]:
            options[known[1]] = known[2]
            continue
        return skip(f"fun {function}")
    if theme in STRICT_THEMES:
        for member in VALS.findall(kotlin):
            if member in HARMLESS_VALS or member in harmless:
                continue
            if member in STRING_OPTIONS[theme] and re.search(STRING_MEMBER.format(name=member), kotlin):
                continue
            if member in BOOL_OPTIONS.get(theme, {}) and re.search(BOOL_MEMBER.format(name=member), kotlin):
                continue
            return skip(f"val {member}")
    client = CLIENT_BLOCK.search(kotlin)
    if client:
        block = client.group(1)
        for own in BASE_INTERCEPTORS.get(theme, ()):
            block = block.replace(f"::{own}", "")
        if "Interceptor" in block:
            return skip("client interceptor")  # rewrites requests or images in ways a template can't
    if theme in THEME_OPTIONS:
        extra = THEME_OPTIONS[theme](build, kotlin)
        if isinstance(extra, str):
            return skip(extra)
        options.update(extra)

    for member, option in STRING_OPTIONS[theme].items():
        found = re.search(STRING_MEMBER.format(name=member), kotlin)
        if found:
            options[option] = kotlin_unescape(found.group(1))
    if theme == "madara":
        mode = CHAPTER_MODE.search(kotlin)
        if mode:
            options["chapter_mode"] = mode.group(1)
    for member, option in BOOL_OPTIONS.get(theme, {}).items():
        found = re.search(BOOL_MEMBER.format(name=member), kotlin)
        if found:
            options[option] = found.group(1)
    # ZeistManga's two chapter list scripts, as one option.
    for flag, value in (("new_chapter_feed", "new"), ("old_chapter_feed", "old")):
        if options.pop(flag, None) == "true":
            options["chapter_feed"] = value
    if any(option not in options for option in REQUIRED.get(theme, [])):
        return skip("missing required option")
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
        else:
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

# Make a source in 10 minutes (no code)

**Easiest of all: make it in the app.** In Noctra, open Browse > Plugins, tap
**Make a plugin** and type the site's address. If the site uses a design Noctra knows,
that's it. Otherwise type the name of one manga on the site and the app writes the
recipe for you, tries it, and adds it. Share it from the plugin list with the share
button. A recipe made in the app runs on the `recipe` template that this repository
publishes, so it needs no pull request.

The rest of this page is for writing a recipe by hand, to add it here for everyone.

**Shortcut for common designs.** For a site on the Madara or MangaThemesia WordPress
themes, a recipe can name the theme and leave out everything else:

```json
{ "id": "mysite", "name": "My Site", "base_url": "https://mysite.com", "theme": "madara" }
```

Any field you do write replaces the theme's. `version` defaults to `1.0.0`.

A **recipe** is one JSON file that tells Noctra where a site keeps its series
list, series info, chapters and page images. You don't need Rust or anything
else installed: add the file to `sources/`, open a pull request, and the
repository's build turns it into a plugin that people can install in the app.

Recipes work for sites whose pages are plain HTML, which covers most manga
sites. If a site only loads its chapters or images with JavaScript, it needs a
Rust plugin instead (see [PLUGINS.md](PLUGINS.md)).

## The whole thing

This is [`sources/mangapill.json`](sources/mangapill.json), a working source:

```json
{
  "id": "mangapill",
  "name": "Mangapill",
  "version": "1.0.0",
  "description": "Mangapill: a large manga library with fast updates.",
  "lang": "en",
  "base_url": "https://mangapill.com",

  "popular": "/search?type=manga&page={page}",
  "latest": "/mangas/new?page={page}",
  "search": "/search?q={query}&page={page}",

  "list": {
    "item": "div.grid > div",
    "link": "a[href^='/manga/']",
    "title": "div.font-black",
    "cover": "img"
  },
  "details": {
    "title": "h1",
    "description": "p.text-sm",
    "genres": "a[href*='genre=']",
    "status": "label + div"
  },
  "chapters": {
    "item": "#chapters a"
  },
  "pages": {
    "image": "img.js-page"
  }
}
```

## Step by step

### 1. The basics

| Field | What to put |
|---|---|
| `id` | Short lowercase name, like `mangapill`. The file must be called `<id>.json`. |
| `name` | Shown in the app. |
| `version` | Start at `1.0.0`. Raise it (`1.0.1`) whenever you change the file, so people get the update. |
| `description` | One line, shown in the plugin list. |
| `lang` | Language code, e.g. `en`. |
| `nsfw` | `true` for adult sites. Leave it out otherwise. |
| `base_url` | The site's address. |

### 2. The addresses

Browse the site and copy its addresses, replacing the page number with
`{page}` and the search text with `{query}`:

| Field | Example |
|---|---|
| `popular` | `/series?order=popular&page={page}` |
| `latest` (optional) | `/series?order=update&page={page}` |
| `search` | `/series?s={query}&page={page}` |

### 3. The selectors

The rest of the recipe says *where things are* on each page, using CSS
selectors. To find one, open the page in Chrome on a computer, right-click the
thing you want and pick **Inspect**: the highlighted line shows its tag and
classes. `h3` means "an `<h3>`", `.title` means "something with
`class="title"`", and `div.card a` means "a link inside a `div` with class
`card`".

Each value reads the **text** of what it finds. Add `@` and an attribute name
to read that instead: `img@data-src`, `a@title`.

**`list`**: a page of series (popular, latest, search results)

| Field | What it points at |
|---|---|
| `item` | One series card. Everything below is looked for inside it. |
| `link` | The link to the series. Leave it out if the card itself is the link. |
| `title` | The title. Optional: the link's text or the cover's `alt` is used otherwise. |
| `cover` | The cover image. Optional: the first `<img>` in the card is used. |
| `next_page` | Optional: something that only exists when there is a next page, like `a.next`. Without it, Noctra keeps loading pages until one is empty. |

**`details`**: the series page. Everything is optional.

| Field | What it points at |
|---|---|
| `title`, `cover`, `description` | Without these, the page's own preview tags are used, which usually works. |
| `authors`, `artists`, `genres` | Every match counts. Text like `A, B` is split into two. |
| `status` | The status, such as "Ongoing". If the selector matches several things, the first one that reads as a status wins. |

**`chapters`**: the chapter list on the series page

| Field | What it points at |
|---|---|
| `item` | One chapter row. |
| `link` | The link in the row. Leave it out if the row is the link. |
| `title` | Optional: the link's text is used otherwise. The chapter number is read from the title. |
| `date` | Optional. Understands `3 days ago`, `2026-12-05`, `Dec 5, 2026`, `5 December 2026` and `12/05/2026`. |
| `oldest_first` | Set to `true` if the site lists chapter 1 at the top. |
| `url` | Only if the list isn't on the series page. `{url}` is the series page's address (ending in `/`), `{1}`, `{2}`… the parts of its path. E.g. `"{url}ajax/chapters/"`. |
| `post` | `true` if that address must be fetched with POST (WordPress "Madara" sites). |

**`pages`**: the chapter page

| Field | What it points at |
|---|---|
| `image` | Every page image, in order. Lazy-loaded images (`data-src` and similar) are handled for you. |
| `script` | For sites that list the images in a script instead: the text just before the list, e.g. `"var images = "` or `"\"images\":"`. Every quoted address in the `[...]` after it is a page. If both are set, `script` is tried first. |

### Common site templates

Many sites run the same WordPress themes, so a recipe for one works for the
others with only `id`, `name` and `base_url` changed. Copy one of these:

| Theme | How to spot it | Copy |
|---|---|---|
| MangaThemesia | series cards are `div.bs`, chapters in `#chapterlist` | [`kingofshojo.json`](sources/kingofshojo.json) |
| Madara | addresses like `/manga/<name>/`, cards are `div.page-item-detail` | [`mangaread.json`](sources/mangaread.json) |

Optional extras: `"headers": { "Cookie": "..." }` sends extra headers. Sites
behind Cloudflare are handled by the app, just like for other plugins. Add a
square `sources/<id>.png` to give the source an icon.

## 4. Share it

Add your file to `sources/` and open a pull request. The build checks it and
explains any mistake, for example `search "/s?q=x" needs {query} where the
search text goes`. Once the pull request is merged, the source shows up in
the app under **Plugins**.

### Trying it yourself (optional)

If you have Rust installed (`rustup target add wasm32-unknown-unknown`), you
can run your recipe against the real site before sharing it:

```
cargo xtask smoke sources/mysite.json "a title to search for"
```

It prints what it found at each step: series, details, chapters and pages.

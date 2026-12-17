//! The recipe file: where a site keeps its lists, series, chapters and pages.
//! RECIPES.md documents it for people writing one.

use noctra_plugin_sdk::scraper::Selector;
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub id: String,
    pub name: String,
    #[serde(default = "first_version")]
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "english")]
    pub lang: String,
    #[serde(default)]
    pub nsfw: bool,
    pub base_url: String,
    /// Extra request headers. `Referer` defaults to `base_url`.
    #[serde(default)]
    pub headers: BTreeMap<String, String>,

    /// Address templates with `{page}` (and `{query}` for search).
    pub popular: String,
    #[serde(default)]
    pub latest: Option<String>,
    pub search: String,

    pub list: ListRules,
    #[serde(default)]
    pub details: DetailRules,
    pub chapters: ChapterRules,
    pub pages: PageRules,
}

fn english() -> String {
    "en".into()
}

fn first_version() -> String {
    "1.0.0".into()
}

/// Site themes a recipe can name with `"theme"`: the theme's addresses and selectors,
/// which the recipe's own fields override.
pub const THEMES: &[(&str, &str)] = &[
    ("madara", include_str!("../themes/madara.json")),
    ("mangathemesia", include_str!("../themes/mangathemesia.json")),
];

/// Lays `over` on top of `base`: objects merge key by key, anything else replaces.
fn merge(base: &mut serde_json::Value, over: serde_json::Value) {
    match (base, over) {
        (serde_json::Value::Object(base), serde_json::Value::Object(over)) => {
            for (key, value) in over {
                match base.get_mut(&key) {
                    Some(slot) => merge(slot, value),
                    None => {
                        base.insert(key, value);
                    }
                }
            }
        }
        (base, over) => *base = over,
    }
}

/// A series grid (popular, latest, search results).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListRules {
    /// One series card.
    pub item: String,
    /// The link to the series inside the card; leave out when the card is the link.
    #[serde(default)]
    pub link: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub cover: Option<String>,
    /// Something that only exists when there is another page.
    #[serde(default)]
    pub next_page: Option<String>,
}

/// The series page. Every field is optional; title, cover and description
/// fall back to the page's `og:` tags.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetailRules {
    pub title: Option<String>,
    pub cover: Option<String>,
    pub description: Option<String>,
    pub authors: Option<String>,
    pub artists: Option<String>,
    pub genres: Option<String>,
    pub status: Option<String>,
}

/// The chapter list on the series page.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChapterRules {
    /// One chapter row.
    pub item: String,
    /// The link inside the row; leave out when the row is the link.
    #[serde(default)]
    pub link: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub date: Option<String>,
    /// Set when the site lists chapter 1 first.
    #[serde(default)]
    pub oldest_first: bool,
    /// Where the list is, when it is not on the series page: `{url}` is the
    /// series page's address (ending in "/"), `{1}`, `{2}`… the parts of its path.
    #[serde(default)]
    pub url: Option<String>,
    /// Fetch `url` with POST, as WordPress "Madara" sites need.
    #[serde(default)]
    pub post: bool,
}

/// The chapter page.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageRules {
    /// Every page image, in reading order.
    #[serde(default)]
    pub image: Option<String>,
    /// For sites that list the images in a script: text just before the
    /// list, e.g. `var images = [`. Every quoted address after it, up to the
    /// closing `]`, is a page.
    #[serde(default)]
    pub script: Option<String>,
}

/// A rule value: a CSS selector, optionally followed by `@attribute`.
/// `"h3"` reads the text, `"img@data-src"` an attribute, `"@title"` an
/// attribute of the element itself.
#[derive(Debug, Clone, PartialEq)]
pub struct Pick {
    pub css: Option<String>,
    pub attr: Option<String>,
}

impl Pick {
    pub fn new(rule: &str) -> Self {
        let rule = rule.trim();
        let (css, attr) = match rule.rsplit_once('@') {
            // `a[href*="@"]` has an @ inside brackets or quotes: not an attribute pick.
            Some((css, attr)) if !attr.contains([']', '"', '\'', ' ']) => (css.trim(), Some(attr.trim().to_owned())),
            _ => (rule, None),
        };
        Self { css: (!css.is_empty()).then(|| css.to_owned()), attr }
    }
}

impl Recipe {
    /// Parses and checks a recipe, explaining the first mistake found.
    pub fn parse(json: &str) -> Result<Self, String> {
        let mut value: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
        if let Some(theme) = value.as_object_mut().and_then(|o| o.remove("theme")) {
            let name = theme.as_str().unwrap_or_default();
            let Some((_, preset)) = THEMES.iter().find(|(n, _)| *n == name) else {
                let known: Vec<_> = THEMES.iter().map(|(n, _)| *n).collect();
                return Err(format!("theme \"{name}\" is not one of {}", known.join(", ")));
            };
            let mut base: serde_json::Value = serde_json::from_str(preset).map_err(|e| e.to_string())?;
            merge(&mut base, value);
            value = base;
        }
        let recipe: Recipe = serde_json::from_value(value).map_err(|e| e.to_string())?;
        recipe.check()?;
        Ok(recipe)
    }

    /// The recipe a plugin runs. A copy installed by the app for one site gets its recipe
    /// from the site's `recipe` option, made in the app; the site's id, name, address
    /// and language win over the recipe's. Otherwise the recipe built into the plugin.
    pub fn for_site(built_in: &str, site: Option<&noctra_plugin_sdk::SiteConfig>) -> Result<Self, String> {
        let json = site.and_then(|s| s.options.get("recipe")).map_or(built_in, String::as_str);
        let mut recipe = Self::parse(json)?;
        if let Some(site) = site {
            // A copy's version is the engine's, so it updates when the template does.
            recipe.version = Self::parse(built_in)?.version;
            recipe.id.clone_from(&site.id);
            if !site.name.is_empty() {
                recipe.name.clone_from(&site.name);
            }
            if !site.base_url.is_empty() {
                recipe.base_url = site.base_url.trim_end_matches('/').to_owned();
            }
            if !site.lang.is_empty() {
                recipe.lang.clone_from(&site.lang);
            }
            recipe.nsfw |= site.nsfw;
        }
        Ok(recipe)
    }

    fn check(&self) -> Result<(), String> {
        let id_ok = !self.id.is_empty()
            && self.id.len() <= 40
            && self.id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !id_ok {
            return Err(format!("id \"{}\" must be 1-40 lowercase letters, digits or dashes", self.id));
        }
        if self.name.trim().is_empty() {
            return Err("name is empty".into());
        }
        let parts: Vec<_> = self.version.split('.').collect();
        if parts.len() != 3 || parts.iter().any(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_digit())) {
            return Err(format!("version \"{}\" must look like 1.0.0", self.version));
        }
        if !self.base_url.starts_with("https://") && !self.base_url.starts_with("http://") {
            return Err(format!("base_url \"{}\" must start with https://", self.base_url));
        }
        for (name, url) in
            [("popular", Some(&self.popular)), ("latest", self.latest.as_ref()), ("search", Some(&self.search))]
        {
            if let Some(url) = url
                && !url.contains("{page}")
            {
                return Err(format!("{name} \"{url}\" needs {{page}} where the page number goes"));
            }
        }
        if !self.search.contains("{query}") {
            return Err(format!("search \"{}\" needs {{query}} where the search text goes", self.search));
        }

        let rules = [
            ("list.item", Some(&self.list.item)),
            ("list.link", self.list.link.as_ref()),
            ("list.title", self.list.title.as_ref()),
            ("list.cover", self.list.cover.as_ref()),
            ("list.next_page", self.list.next_page.as_ref()),
            ("details.title", self.details.title.as_ref()),
            ("details.cover", self.details.cover.as_ref()),
            ("details.description", self.details.description.as_ref()),
            ("details.authors", self.details.authors.as_ref()),
            ("details.artists", self.details.artists.as_ref()),
            ("details.genres", self.details.genres.as_ref()),
            ("details.status", self.details.status.as_ref()),
            ("chapters.item", Some(&self.chapters.item)),
            ("chapters.link", self.chapters.link.as_ref()),
            ("chapters.title", self.chapters.title.as_ref()),
            ("chapters.date", self.chapters.date.as_ref()),
            ("pages.image", self.pages.image.as_ref()),
        ];
        for (name, rule) in rules {
            let Some(rule) = rule else { continue };
            let pick = Pick::new(rule);
            if pick.css.is_none() && pick.attr.is_none() {
                return Err(format!("{name} is empty"));
            }
            if let Some(css) = &pick.css {
                Selector::parse(css).map_err(|e| format!("{name}: \"{css}\" is not a valid CSS selector ({e})"))?;
            }
        }
        if self.pages.image.is_none() && self.pages.script.as_deref().is_none_or(|s| s.trim().is_empty()) {
            return Err("pages needs \"image\" (or \"script\")".into());
        }
        if self.chapters.post && self.chapters.url.is_none() {
            return Err("chapters.post needs chapters.url".into());
        }
        for (name, rule) in [("list.item", &self.list.item), ("chapters.item", &self.chapters.item)] {
            if Pick::new(rule).css.is_none() {
                return Err(format!("{name} needs a CSS selector"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = include_str!("../example.json");

    #[test]
    fn example_parses() {
        let r = Recipe::parse(EXAMPLE).unwrap();
        assert_eq!(r.id, "example");
        assert_eq!(r.lang, "en");
    }

    #[test]
    fn themes_fill_in_everything() {
        let r = Recipe::parse(r#"{"id":"x","name":"X","base_url":"https://x.com","theme":"madara"}"#).unwrap();
        assert_eq!(r.version, "1.0.0");
        assert_eq!(r.chapters.item, "li.wp-manga-chapter");
        assert!(r.chapters.post);
        let r = Recipe::parse(
            r##"{"id":"x","name":"X","base_url":"https://x.com","theme":"mangathemesia","chapters":{"date":"i"}}"##,
        )
        .unwrap();
        assert_eq!(r.chapters.item, "#chapterlist li", "the theme's other chapter fields stay");
        assert_eq!(r.chapters.date.as_deref(), Some("i"));
        for (name, _) in THEMES {
            let json = format!(r#"{{"id":"x","name":"X","base_url":"https://x.com","theme":"{name}"}}"#);
            Recipe::parse(&json).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
        let err = Recipe::parse(r#"{"id":"x","name":"X","base_url":"https://x.com","theme":"nope"}"#).unwrap_err();
        assert!(err.contains("madara"), "{err}");
    }

    #[test]
    fn the_app_supplies_the_recipe() {
        let mut site = noctra_plugin_sdk::SiteConfig {
            id: "made-abc".into(),
            name: "My Site".into(),
            base_url: "https://my.site/".into(),
            lang: "es".into(),
            ..Default::default()
        };
        let r = Recipe::for_site(EXAMPLE, Some(&site)).unwrap();
        assert_eq!((r.id.as_str(), r.base_url.as_str(), r.lang.as_str()), ("made-abc", "https://my.site", "es"));
        assert_eq!(r.list.item, "div.card", "no recipe option: the built-in one");
        site.options
            .insert("recipe".into(), r#"{"id":"y","name":"Y","base_url":"https://y.com","theme":"madara"}"#.into());
        let r = Recipe::for_site(EXAMPLE, Some(&site)).unwrap();
        assert_eq!((r.id.as_str(), r.name.as_str()), ("made-abc", "My Site"));
        assert_eq!(r.chapters.item, "li.wp-manga-chapter");
        assert_eq!(Recipe::for_site(EXAMPLE, None).unwrap().id, "example");
    }

    #[test]
    fn picks() {
        assert_eq!(Pick::new("h3"), Pick { css: Some("h3".into()), attr: None });
        assert_eq!(Pick::new("img@data-src"), Pick { css: Some("img".into()), attr: Some("data-src".into()) });
        assert_eq!(Pick::new("@title"), Pick { css: None, attr: Some("title".into()) });
        assert_eq!(Pick::new(r#"a[href*="@x"]"#).attr, None);
    }

    #[test]
    fn mistakes_are_explained() {
        let cases = [
            (EXAMPLE.replace("\"example\"", "\"Example Site\""), "id"),
            (EXAMPLE.replace("1.0.0", "1.0"), "version"),
            (EXAMPLE.replace("&s={query}", "&s=x"), "{query}"),
            (EXAMPLE.replace("?page={page}&order=popular", "?order=popular"), "popular"),
            (EXAMPLE.replace("\"div.card\"", "\"div..card\""), "list.item"),
            (EXAMPLE.replace("\"next_page\"", "\"next\""), "unknown field `next`"),
        ];
        for (json, expected) in cases {
            let err = Recipe::parse(&json).unwrap_err();
            assert!(err.contains(expected), "{err} should mention {expected}");
        }
    }
}

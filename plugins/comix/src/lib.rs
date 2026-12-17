use noctra_plugin_sdk::prelude::*;

const BASE: &str = "https://comix.li/";

pub struct Comix;

impl Source for Comix {
    fn info() -> SourceInfo {
        SourceInfo {
            id: "comix".into(),             // stable forever: library entries reference it
            name: "comix".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            base_url: BASE.into(),
            lang: "en".into(),
            nsfw: true,
            supports_latest: true,
        }
    }

    fn new() -> Self { Self }

    fn popular(&self, page: u32) -> Result<MangaPage> {
        let doc = http::get(format!("{BASE}/popular?page={page}")).html()?;
        todo!("build MangaEntry values from `doc`")
    }

    fn details(&self, key: &str) -> Result<MangaDetails> { todo!() }
    fn chapters(&self, key: &str) -> Result<Vec<ChapterEntry>> { todo!() }
    fn pages(&self, chapter_key: &str) -> Result<Vec<PageEntry>> { todo!() }
}

fn filters(&self) -> Result<Vec<Filter>> {
    Ok(vec![
        Filter::Select {
            id: "status".into(),
            name: "Status".into(),
            options: vec![FilterOption::new("", "All"), FilterOption::new("ongoing", "Ongoing")],
            default: Some(String::new()),
        },
        Filter::Multi { id: "genre".into(), name: "Genres".into(), options: genres, can_exclude: false },
        Filter::Text { id: "author".into(), name: "Author".into() },
    ])
}

fn filtered_search(&self, query: &str, page: u32, filters: &Filters) -> Result<MangaPage> {
    let status = filters.get("status");        // chosen option of a select, or text
    let genres = filters.included("genre");    // chosen options of a multi
    todo!()
}

export_source!(Comix);
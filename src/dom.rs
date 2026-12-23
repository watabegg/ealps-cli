use anyhow::{Context, Result, ensure};
use scraper::{ElementRef, Selector};
use url::Url;

pub type El<'a> = ElementRef<'a>;
pub type Fields = Vec<(String, String)>;

pub fn all<'a>(root: El<'a>, css: &str) -> Vec<El<'a>> {
    root.select(&Selector::parse(css).expect("static selector"))
        .collect()
}
pub fn one<'a>(root: El<'a>, css: &str) -> Option<El<'a>> {
    root.select(&Selector::parse(css).expect("static selector"))
        .next()
}
pub fn need<'a>(root: El<'a>, css: &str) -> Result<El<'a>> {
    one(root, css).context("unexpected_page_layout")
}
pub fn text(el: El) -> String {
    el.text()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}
pub fn label(root: El, css: &str) -> String {
    one(root, css).map(text).unwrap_or_default()
}
pub fn attr<'a>(e: El<'a>, key: &str) -> &'a str {
    e.attr(key).unwrap_or("")
}
pub fn pair(e: El) -> (String, String) {
    (attr(e, "name").into(), attr(e, "value").into())
}
pub fn hidden(form: El) -> Fields {
    all(form, "input[type=hidden][name]:not([disabled])")
        .into_iter()
        .map(pair)
        .collect()
}
pub fn field<'a>(data: &'a [(String, String)], key: &str) -> Result<&'a str> {
    let mut it = data.iter().filter(|(k, _)| k == key);
    let value = &it.next().context("missing_form_field")?.1;
    ensure!(it.next().is_none(), "ambiguous_field");
    Ok(value)
}
pub fn param(url: &Url, key: &str) -> Option<u64> {
    let mut it = url.query_pairs().filter(|(k, _)| k == key);
    let result = it.next()?.1.parse().ok()?;
    it.next().is_none().then_some(result)
}
pub fn row<'a>(root: El<'a>, key: &str) -> Option<El<'a>> {
    all(root, "tr").into_iter().find_map(|r| {
        let cells: Vec<_> = r.child_elements().collect();
        (cells.len() == 2 && text(cells[0]) == key).then(|| cells[1])
    })
}

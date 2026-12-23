use crate::{Session, dom::*};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use scraper::Html;
use serde_json::{Value, json};
use std::{collections::HashSet, fs, io::Write, path::PathBuf};
use url::Url;

pub fn courses(s: &Session) -> Result<Value> {
    let html = s.home.html();
    let re = Regex::new(r#""sesskey"\s*:\s*"(\w+)""#)?;
    let key = re.captures(&html).context("missing_session")?;
    let args = json!([{"index":0,"methodname":"core_course_get_enrolled_courses_by_timeline_classification",
        "args":{"classification":"all","limit":0,"offset":0,"sort":"fullname"}}]);
    let result: Value = s
        .send(
            s.post(&format!("{}/lib/ajax/service.php", s.base))
                .query(&[("sesskey", &key[1])])
                .json(&args),
        )?
        .json()?;
    Ok(Value::Array(
        result[0]["data"]["courses"]
            .as_array()
            .context("courses_unavailable")?
            .iter()
            .map(|c| json!({"id":c["id"],"name":c["fullname"]}))
            .collect(),
    ))
}

pub fn activities(s: &Session, course: u64, quiz_only: bool) -> Result<Value> {
    let page = s.page(&format!("/course/view.php?id={course}"))?;
    let re = Regex::new(r"/mod/(quiz|assign|resource)/view\.php$")?;
    let mut seen = HashSet::new();
    let mut out = vec![];
    for a in all(page.root_element(), ".activity a[href*='/mod/']") {
        let u = Url::parse(attr(a, "href"))?;
        if let Some(m) = re.captures(u.path())
            && (!quiz_only || &m[1] == "quiz")
        {
            let id = param(&u, "id").context("missing_activity_id")?;
            if seen.insert(id) {
                out.push(json!({"id":id,"type":&m[1],"name":text(a)}));
            }
        }
    }
    Ok(Value::Array(out))
}

pub fn state(value: &str) -> &'static str {
    if value.contains("評定のために提出済み") {
        "submitted"
    } else if value.contains("下書き") {
        "draft"
    } else if ["まだ提出されていません", "提出なし", "未提出"]
        .iter()
        .any(|x| value.contains(x))
    {
        "not_submitted"
    } else {
        "unknown"
    }
}

pub fn assignments(s: &Session, course: u64, filter: bool) -> Result<Value> {
    let page = s.page(&format!("/mod/assign/index.php?id={course}"))?;
    parse_assignments(&page, filter)
}

fn parse_assignments(page: &Html, filter: bool) -> Result<Value> {
    let root = page.root_element();
    if one(root, "table.generaltable").is_none()
        && all(root, "#region-main .alert").into_iter().any(|n| {
            text(n)
                .replace(' ', "")
                .starts_with("このコースには課題がありません。")
        })
    {
        return Ok(json!([]));
    }
    let table = need(root, "table.generaltable")?;
    ensure!(
        label(table, "thead").contains("提出課題"),
        "assignment_table_unknown"
    );
    let mut out = vec![];
    for tr in all(table, "tbody tr") {
        let Some(a) = one(tr, "a[href*='/mod/assign/view.php']") else {
            ensure!(one(tr, "td.c1").is_none(), "assignment_link_unknown");
            continue;
        };
        let status = label(tr, "td.c3");
        if filter && state(&status) == "submitted" {
            continue;
        }
        let id = param(&Url::parse(attr(a, "href"))?, "id").context("missing_activity_id")?;
        out.push(json!({"id":id,"name":text(a),"due":label(tr,"td.c2"),"state":state(&status),"status":status}));
    }
    Ok(Value::Array(out))
}

pub fn links(root: El, part: &str) -> Vec<String> {
    let mut urls = vec![];
    for a in all(root, "a[href*='/pluginfile.php/']") {
        let url = attr(a, "href").to_owned();
        if url.contains(part) && !urls.contains(&url) {
            urls.push(url)
        }
    }
    urls
}
pub fn filename(url: &str) -> Result<String> {
    let u = Url::parse(url)?;
    let name = percent_encoding::percent_decode_str(u.path().rsplit('/').next().unwrap_or(""))
        .decode_utf8()?;
    ensure!(
        !matches!(&*name, "" | "." | "..") && !name.contains(['/', '\\', '\0']),
        "invalid_filename"
    );
    Ok(name.into_owned())
}
pub fn file(s: &Session, url: &str) -> Result<Vec<u8>> {
    let prefix = format!("{}/pluginfile.php/", s.base);
    ensure!(
        Url::parse(url)?.as_str().starts_with(&prefix),
        "unexpected_file"
    );
    let response = s.get(url)?;
    ensure!(
        response.url().as_str().starts_with(&prefix)
            && !response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .contains("html"),
        "download_failed"
    );
    Ok(response.bytes()?.to_vec())
}

pub fn download(s: &Session, id: u64, resource: bool, dir: Option<PathBuf>) -> Result<Value> {
    let urls = if resource {
        let r = s.get(&format!("{}/mod/resource/view.php?id={id}", s.base))?;
        if r.url()
            .as_str()
            .starts_with(&format!("{}/pluginfile.php/", s.base))
        {
            vec![r.url().to_string()]
        } else {
            links(
                Html::parse_document(&r.text()?).root_element(),
                "/mod_resource/content/",
            )
        }
    } else {
        links(
            s.page(&format!("/mod/assign/view.php?id={id}"))?
                .root_element(),
            "/mod_assign/introattachment/",
        )
    };
    ensure!(!urls.is_empty(), "no_attachments");
    let dir = match dir {
        Some(p) => {
            fs::create_dir_all(&p)?;
            p.canonicalize()?
        }
        None => tempfile::Builder::new()
            .prefix("ealps-files-")
            .tempdir()?
            .keep(),
    };
    let mut out = vec![];
    for u in urls {
        let p = dir.join(filename(&u)?);
        let content = file(s, &u)?;
        let mut f = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&p)
            .context("cannot_create_file")?;
        f.write_all(&content)?;
        out.push(p);
    }
    Ok(json!(out))
}

pub fn evidence(id: u64, result: &mut Value, mut data: Value) -> Result<()> {
    let dir = tempfile::Builder::new()
        .prefix("ealps-evidence-")
        .tempdir()?
        .keep();
    let path = dir.join(format!("{id}.json"));
    data.as_object_mut()
        .unwrap()
        .extend(result.as_object().unwrap().clone());
    fs::write(&path, serde_json::to_vec(&data)?)?;
    fs::write(
        dir.join("summary.json"),
        serde_json::to_vec(&json!([{"id":id,"output":path,"ok":result["ok"]}]))?,
    )?;
    result["evidence"] = json!(path);
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn explicit_empty_assignment_notice() {
        let page = scraper::Html::parse_document(
            "<main id='region-main'><div class='alert'>このコースには 課題 がありません。 ×</div></main>",
        );
        assert_eq!(
            super::parse_assignments(&page, true).unwrap(),
            serde_json::json!([])
        );
        assert!(super::parse_assignments(&scraper::Html::parse_document(""), true).is_err());
    }

    use super::*;
    #[test]
    fn file_names() {
        assert_eq!(
            filename("https://example.org/a%20b.pdf?download=1").unwrap(),
            "a b.pdf"
        );
        assert!(filename("https://example.org/%2Ftmp%2Fexample").is_err());
    }
    #[test]
    fn statuses() {
        assert_eq!(state("下書き"), "draft");
        assert_eq!(state("提出なし"), "not_submitted");
        assert_eq!(state("評定のために提出済み"), "submitted");
        assert_eq!(state(""), "unknown");
    }
}

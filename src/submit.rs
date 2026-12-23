use crate::{Session, dom::*, moodle::*};
use anyhow::{Context, Result, bail, ensure};
use reqwest::blocking::multipart::{Form, Part};
use serde_json::{Value, json};
use std::{fs, path::PathBuf};
use url::Url;

enum Answer {
    File(String, Vec<u8>),
    Text(String),
}
fn normalize(v: &str) -> String {
    v.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn online_html(v: &str) -> String {
    format!(
        "<p>{}</p>",
        v.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('\n', "<br>")
    )
}
fn inspect(s: &Session, id: u64, answer: Option<&Answer>) -> Result<Value> {
    let page = s.page(&format!("/mod/assign/view.php?id={id}"))?;
    let root = page.root_element();
    let table = need(root, ".submissionstatustable")?;
    let val = |k| row(table, k).map(text);
    let status = val("提出ステータス").unwrap_or_default();
    let urls = links(table, "/assignsubmission_file/");
    let names = urls
        .iter()
        .map(|u| filename(u))
        .collect::<Result<Vec<_>>>()?;
    let mut result = json!({"id":id,"name":text(need(root,"h1")?),"status":status,"state":state(&status),
        "dates":label(root,".activity-dates"),"updated":val("最終更新日時"),"timing":val("残り時間"),"files":names});
    let mut visible = None;
    if let Some(td) = row(table, "オンラインテキスト") {
        let full = one(
            td,
            "[class*='full_assignsubmission_onlinetext_'] .no-overflow",
        )
        .or_else(|| {
            one(td, ".expandsummaryicon")
                .is_none()
                .then(|| one(td, ".no-overflow").unwrap_or(td))
        });
        visible = full.map(|v| normalize(&text(v)));
        result["online_text"] = json!({"length":visible.as_ref().map(|v|v.chars().count())});
    }
    let mut ok = state(&status) == "submitted";
    if let Some(answer) = answer {
        let matched = match answer {
            Answer::Text(raw) => visible.is_some_and(|v| !v.is_empty() && v == normalize(raw)),
            Answer::File(name, bytes) => {
                let mut matches = urls.iter().zip(&names).filter(|(_, n)| *n == name);
                if let Some((url, _)) = matches.next() {
                    matches.next().is_none() && file(s, url)? == *bytes
                } else {
                    false
                }
            }
        };
        result["match"] = json!(matched);
        ok &= matched;
    }
    result["ok"] = json!(ok);
    Ok(result)
}

fn prepare<'a>(
    root: El<'a>,
    id: u64,
    base: &str,
    answer: &Answer,
) -> Result<(String, Fields, Option<Value>)> {
    let selector = match answer {
        Answer::Text(_) => "textarea[name='onlinetext_editor[text]']",
        Answer::File(..) => "input[name=files_filemanager]",
    };
    let input = need(root, selector)?;
    let form = input
        .ancestors()
        .filter_map(El::wrap)
        .find(|e| e.value().name() == "form")
        .context("missing_form")?;
    ensure!(
        one(
            form,
            "input[type=checkbox],select,input[type=text],input[type=radio]"
        )
        .is_none(),
        "unsupported_submission_form"
    );
    let action = format!("{base}/mod/assign/view.php");
    let dest = Url::parse(&action)?.join(attr(form, "action"))?;
    ensure!(
        dest.as_str().split('?').next() == Some(&action)
            && attr(form, "method").eq_ignore_ascii_case("post"),
        "unexpected_form"
    );
    let mut data = hidden(form);
    let save = need(
        form,
        "input[type=submit][name=submitbutton]:not([disabled])",
    )?;
    ensure!(
        field(&data, "id")? == id.to_string()
            && field(&data, "action")? == "savesubmission"
            && !field(&data, "sesskey")?.is_empty()
            && attr(save, "value") == "この状態で提出する",
        "unexpected_form"
    );
    data.push(pair(save));
    let opts = match answer {
        Answer::Text(v) => {
            ensure!(
                all(form, "textarea").len() == 1
                    && one(form, "[name=files_filemanager]").is_none()
                    && input.attr("disabled").is_none()
                    && input.attr("readonly").is_none()
                    && matches!(
                        input.text().collect::<String>().trim(),
                        "" | "<p><br></p>" | "<p></p>"
                    ),
                "unsupported_or_nonempty_editor"
            );
            let body = match field(&data, "onlinetext_editor[format]")? {
                "1" => online_html(v),
                "2" => v.clone(),
                _ => bail!("unknown_text_format"),
            };
            data.push((attr(input, "name").into(), body));
            None
        }
        Answer::File(..) => {
            ensure!(
                one(form, "textarea").is_none(),
                "unsupported_submission_form"
            );
            let raw = all(root, "script")
                .into_iter()
                .flat_map(|e| e.text())
                .find_map(|v| v.split_once("M.form_filemanager.init(Y,").map(|(_, r)| r))
                .context("missing_file_manager")?;
            let opts = serde_json::Deserializer::from_str(raw)
                .into_iter::<Value>()
                .next()
                .context("invalid_options")??;
            ensure!(
                opts["filecount"] == 0
                    && scalar(&opts["itemid"])? == field(&data, "files_filemanager")?
                    && !scalar(&opts["client_id"])?.is_empty(),
                "draft_not_empty_or_changed"
            );
            Some(opts)
        }
    };
    Ok((dest.into(), data, opts))
}
fn scalar(v: &Value) -> Result<String> {
    match v {
        Value::String(s) => Ok(s.clone()),
        Value::Number(n) => Ok(n.to_string()),
        _ => bail!("invalid_options"),
    }
}
fn upload(s: &Session, opts: Value, name: &str, bytes: &[u8], key: &str) -> Result<()> {
    let picker = &opts["filepicker"];
    let repo = picker["repositories"]
        .as_object()
        .context("missing_repository")?
        .values()
        .find(|v| v["type"] == "upload")
        .context("upload_unavailable")?;
    let mut form = Form::new()
        .text("repo_id", scalar(&repo["id"])?)
        .text("itemid", scalar(&opts["itemid"])?)
        .text("sesskey", key.to_owned())
        .text("client_id", scalar(&opts["client_id"])?)
        .text("savepath", "/")
        .text("title", name.to_owned())
        .text("author", scalar(&opts["author"])?)
        .text("ctx_id", scalar(&opts["context"]["id"])?)
        .text("overwrite", "0")
        .part(
            "repo_upload_file",
            Part::bytes(bytes.to_vec())
                .file_name(name.to_owned())
                .mime_str("application/pdf")?,
        );
    if let Some(types) = picker["accepted_types"].as_array() {
        for t in types {
            form = form.text("accepted_types[]", scalar(t)?);
        }
    }
    let r: Value = s
        .send(
            s.post(&format!(
                "{}/repository/repository_ajax.php?action=upload",
                s.base
            ))
            .multipart(form),
        )?
        .json()?;
    ensure!(
        (r["error"].is_null() || r["error"] == false)
            && r["event"] != "fileexists"
            && r["file"] == name,
        "upload_not_confirmed"
    );
    Ok(())
}

pub fn process(
    s: &Session,
    id: u64,
    file: Option<PathBuf>,
    txt: Option<PathBuf>,
    write: bool,
) -> Result<Value> {
    let answer = if let Some(p) = file {
        let bytes = fs::read(&p).context("file_read_failed")?;
        let name = p
            .file_name()
            .and_then(|v| v.to_str())
            .context("invalid_filename")?;
        ensure!(
            !write
                || (name.to_ascii_lowercase().ends_with(".pdf")
                    && bytes.starts_with(b"%PDF-")
                    && bytes[bytes.len().saturating_sub(1024)..]
                        .windows(5)
                        .any(|w| w == b"%%EOF")),
            "invalid_pdf"
        );
        Some(Answer::File(name.to_owned(), bytes))
    } else if let Some(p) = txt {
        let v = fs::read_to_string(p)?
            .trim_start_matches('\u{feff}')
            .replace("\r\n", "\n")
            .replace('\r', "\n");
        ensure!(!v.trim().is_empty() && !v.contains('\0'), "invalid_text");
        Some(Answer::Text(v))
    } else {
        None
    };
    if !write {
        return inspect(s, id, answer.as_ref());
    }
    let answer = answer.context("missing_answer")?;
    let old = inspect(s, id, None)?;
    ensure!(
        old["state"] == "not_submitted"
            && old["files"] == json!([])
            && old["online_text"]["length"].as_u64().unwrap_or(0) == 0,
        "not_a_new_submission"
    );
    let path = format!("/mod/assign/view.php?id={id}");
    let page = s.page(&format!("{path}&action=editsubmission"))?;
    let (dest, data, options) = prepare(page.root_element(), id, &s.base, &answer)?;
    if let (Some(opts), Answer::File(name, bytes)) = (options, &answer) {
        upload(s, opts, name, bytes, field(&data, "sesskey")?)?;
    }
    s.send(s.post(&dest).form(&data))
        .context("save_unconfirmed_check_verify")?;
    let mut result = inspect(s, id, Some(&answer)).context("save_unconfirmed_check_verify")?;
    let detail = match answer {
        Answer::Text(_) => "オンラインテキスト".to_string(),
        Answer::File(name, _) => format!("ファイル提出 {name}"),
    };
    let record = json!({"finalUrl":format!("{}{path}",s.base),"saveButton":field(&data,"submitbutton")?,
        "text":format!("提出ステータス {} 最終更新日時 {} {detail}",result["status"].as_str().unwrap_or(""),result["updated"].as_str().unwrap_or(""))});
    evidence(id, &mut result, record)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use scraper::Html;
    const BASE: &str = "https://example.org/2026/t";
    fn form(extra: &str) -> Html {
        Html::parse_document(&format!(
            r#"<form method=post action="view.php">
        <input type=hidden name=id value=42><input type=hidden name=action value=savesubmission>
        <input type=hidden name=sesskey value=demo>{extra}
        <input type=submit name=submitbutton value="この状態で提出する"></form>"#
        ))
    }
    #[test]
    fn text_preserves_line_breaks() {
        let doc = form(
            "<textarea name='onlinetext_editor[text]'></textarea><input type=hidden name='onlinetext_editor[format]' value=1>",
        );
        let answer = Answer::Text("A < B\nC & D".into());
        let (_, data, _) = prepare(doc.root_element(), 42, BASE, &answer).unwrap();
        assert_eq!(
            field(&data, "onlinetext_editor[text]").unwrap(),
            "<p>A &lt; B<br>C &amp; D</p>"
        );
        assert!(prepare(doc.root_element(), 41, BASE, &answer).is_err());
    }
    #[test]
    fn reject_existing_text() {
        let doc = form(
            "<textarea name='onlinetext_editor[text]'>old</textarea><input type=hidden name='onlinetext_editor[format]' value=1>",
        );
        assert!(prepare(doc.root_element(), 42, BASE, &Answer::Text("new".into())).is_err());
    }
    #[test]
    fn only_empty_matching_drafts() {
        let answer = Answer::File("example.pdf".into(), vec![]);
        for (count, itemid, ok) in [(0, 5, true), (1, 5, false), (0, 7, false)] {
            let opts = json!({"filecount":count,"itemid":itemid,"client_id":"test"});
            let doc = form(&format!(
                "<input name=files_filemanager type=hidden value=5><script>M.form_filemanager.init(Y, {opts});</script>"
            ));
            assert_eq!(prepare(doc.root_element(), 42, BASE, &answer).is_ok(), ok);
        }
    }
}

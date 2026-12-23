use crate::{Session, dom::*, moodle};
use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Subcommand};
use regex::Regex;
use scraper::Html;
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashSet},
    fs,
    path::PathBuf,
};
use url::Url;

#[derive(Args)]
pub struct Attempt {
    id: u64,
    #[arg(long)]
    attempt: u64,
}
#[derive(Subcommand)]
pub enum Action {
    List {
        #[arg(long)]
        course: u64,
    },
    Status {
        id: u64,
    },
    Review {
        #[command(flatten)]
        target: Attempt,
        #[arg(long, default_value_t = 0)]
        page: u32,
    },
    Start {
        id: u64,
        #[arg(long, required = true)]
        confirm: bool,
    },
    Questions {
        #[command(flatten)]
        target: Attempt,
        #[arg(long, default_value_t = 0)]
        page: u32,
    },
    /// Save one page and advance. Does not finalize.
    Save {
        #[command(flatten)]
        target: Attempt,
        #[arg(long, default_value_t = 0)]
        page: u32,
        #[arg(long)]
        answers: PathBuf,
        #[arg(long, required = true)]
        confirm: bool,
    },
    Summary {
        #[command(flatten)]
        target: Attempt,
    },
    Finish {
        #[command(flatten)]
        target: Attempt,
        #[arg(long, required = true)]
        confirm: bool,
    },
}

fn overview(root: El, id: u64) -> Result<Value> {
    need(
        root,
        ".quizinfo,.quizattempt,.quizreviewsummary,.quizattemptsummary,form[action*=startattempt]",
    )?;
    let mut attempts = vec![];
    for table in all(root, ".quizreviewsummary") {
        let card = table
            .ancestors()
            .filter_map(El::wrap)
            .find(|e| attr(*e, "class").split_whitespace().any(|c| c == "card"))
            .unwrap_or(table);
        let ids: BTreeSet<_> = all(card, "a[href*='attempt=']")
            .iter()
            .filter_map(|a| param(&Url::parse(attr(*a, "href")).ok()?, "attempt"))
            .collect();
        let attempt = if ids.len() == 1 {
            ids.first().copied()
        } else {
            None
        };
        attempts.push(json!({"attempt":attempt,"status":row(table,"ステータス").map(text)}));
    }
    Ok(
        json!({"id":id,"name":text(need(root,"h1")?),"dates":label(root,".activity-dates"),
        "conditions":label(root,".quizinfo"),"actions":label(root,".quizattempt"),"attempts":attempts}),
    )
}

fn form<'a>(
    s: &Session,
    root: El<'a>,
    selector: &str,
    endpoint: &str,
) -> Result<(String, El<'a>, Fields)> {
    let base = Url::parse(&format!("{}/mod/quiz/", s.base))?;
    let dest = base.join(endpoint)?;
    let mut forms = all(root, selector).into_iter().filter(|f| {
        attr(*f, "method").eq_ignore_ascii_case("post")
            && base.join(attr(*f, "action")).ok().as_ref() == Some(&dest)
    });
    let f = forms.next().context("missing_quiz_form")?;
    let data = hidden(f);
    ensure!(
        forms.next().is_none() && !field(&data, "sesskey")?.is_empty(),
        "ambiguous_quiz_form"
    );
    Ok((dest.into(), f, data))
}

fn location(
    s: &Session,
    url: &Url,
    allowed: &[&str],
    id: u64,
    attempt: Option<u64>,
) -> Result<u64> {
    let mut clean = url.clone();
    clean.set_query(None);
    clean.set_fragment(None);
    let actual = param(url, "attempt").context("unconfirmed_quiz_attempt")?;
    ensure!(
        allowed
            .iter()
            .any(|p| clean.as_str() == format!("{}/mod/quiz/{p}", s.base))
            && attempt.is_none_or(|n| n == actual)
            && (!url.query_pairs().any(|(k, _)| k == "cmid") || param(url, "cmid") == Some(id)),
        "unexpected_quiz_page"
    );
    Ok(actual)
}

fn start(s: &Session, root: El, id: u64) -> Result<Value> {
    let (dest, f, mut data) = form(s, root, "form", "startattempt.php")?;
    ensure!(
        field(&data, "cmid")? == id.to_string()
            && one(
                f,
                "input:not([type=hidden]):not([type=submit]),textarea,select"
            )
            .is_none()
            && one(root, "#id_quizpassword,.quizsecurewindow,[name=honorcode]").is_none()
            && !data.iter().any(|(k, v)| k == "forcenew" && v == "1"),
        "quiz_preflight_required"
    );
    let submit = need(
        f,
        "button[type=submit]:not([disabled]),input[type=submit]:not([disabled])",
    )?;
    ensure!(
        !text(submit).contains("続け") && !attr(submit, "value").contains("続け"),
        "existing_attempt"
    );
    if submit.attr("name").is_some() {
        data.push(pair(submit))
    }
    let response = s.send(s.post(&dest).form(&data))?;
    let attempt = location(s, response.url(), &["attempt.php"], id, None)?;
    let doc = Html::parse_document(&response.text()?);
    ensure!(
        field(
            &hidden(need(doc.root_element(), "form#responseform")?),
            "attempt"
        )? == attempt.to_string(),
        "attempt_not_confirmed"
    );
    Ok(json!({"id":id,"attempt":attempt,"state":"in_progress"}))
}

fn questions(root: El) -> Result<Vec<Value>> {
    let name_pattern = Regex::new(r"^q[0-9]+:[0-9]+_[A-Za-z0-9_]+$")?;
    let mut out = vec![];
    for q in all(root, ".que") {
        let Some(body) = one(q, ".formulation") else {
            continue;
        };
        let mut controls: Vec<Value> = vec![];
        for el in all(body, "input[name],select[name],textarea[name]") {
            let name = attr(el, "name");
            let kind = match el.value().name() {
                "input" => el.attr("type").unwrap_or("text"),
                other => other,
            };
            if matches!(kind, "hidden" | "submit" | "button") || !name_pattern.is_match(name) {
                continue;
            }
            ensure!(el.attr("multiple").is_none(), "unsupported_question");
            let index = controls
                .iter()
                .position(|c| c["name"] == name)
                .unwrap_or_else(|| {
                    controls.push(json!({"name":name,"type":kind,"options":[]}));
                    controls.len() - 1
                });
            let item = &mut controls[index];
            match kind {
                "checkbox" | "radio" => {
                    let caption = all(body, "label[for]")
                        .into_iter()
                        .find(|l| l.attr("for") == el.attr("id"))
                        .or_else(|| {
                            el.parent()
                                .and_then(El::wrap)
                                .filter(|e| e.value().name() == "label")
                        })
                        .or_else(|| el.next_siblings().find_map(El::wrap))
                        .map(text)
                        .unwrap_or_default();
                    let value = el.attr("value").unwrap_or("on");
                    item["options"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"value":value,"label":caption}));
                    if el.attr("checked").is_some() {
                        item["current"] = json!(value)
                    }
                }
                "select" => {
                    for opt in all(el, "option:not([disabled])") {
                        let label = text(opt);
                        let value = opt.attr("value").unwrap_or(&label);
                        item["options"]
                            .as_array_mut()
                            .unwrap()
                            .push(json!({"value":value,"label":label}));
                        if opt.attr("selected").is_some() || item["current"].is_null() {
                            item["current"] = json!(value)
                        }
                    }
                }
                "text" | "number" => item["current"] = json!(attr(el, "value")),
                "textarea" => item["current"] = json!(el.text().collect::<String>()),
                _ => bail!("unsupported_question"),
            }
        }
        out.push(json!({"number":label(q,".qno"),"prompt":text(one(body,".qtext").unwrap_or(body)),"fields":controls}));
    }
    Ok(out)
}

fn answer_data(f: El, mut data: Fields, answers: &Value, page: u32) -> Result<Fields> {
    let map = answers.as_object().context("invalid_answers")?;
    ensure!(
        !map.is_empty()
            && field(&data, "thispage")? == page.to_string()
            && !field(&data, "nextpage")?.is_empty()
            && !data
                .iter()
                .any(|(k, v)| matches!(k.as_str(), "finishattempt" | "timeup") && v != "0"),
        "invalid_quiz_page"
    );
    ensure!(one(f,".que input[type=file],.que textarea,.que .filemanager,.que [contenteditable=true],.que .formulation [disabled]").is_none(),"unsupported_question");
    let mut used = HashSet::new();
    for q in questions(f)? {
        for input in q["fields"].as_array().unwrap() {
            let name = input["name"].as_str().unwrap();
            let value = map
                .get(name)
                .context("answers_must_cover_exact_page_fields")?;
            ensure!(used.insert(name.to_owned()), "duplicate_answer");
            let (prefix, _) = name.split_once('_').context("invalid_field")?;
            let slot = prefix.split_once(':').context("invalid_slot")?.1;
            ensure!(
                field(&data, "slots")?.split(',').any(|s| s == slot)
                    && !field(&data, &format!("{prefix}_:sequencecheck"))?.is_empty(),
                "stale_question"
            );
            let options = input["options"].as_array().unwrap();
            let v = if input["type"] == "checkbox" && value.is_boolean() {
                ensure!(options.len() == 1, "ambiguous_checkbox");
                if value == false {
                    continue;
                }
                options[0]["value"].as_str().unwrap()
            } else {
                let raw = value.as_str().context("invalid_answer_type")?;
                if matches!(
                    input["type"].as_str(),
                    Some("select" | "radio" | "checkbox")
                ) && !options.iter().any(|o| o["value"] == raw)
                {
                    let mut matching = options.iter().filter(|o| o["label"] == raw);
                    let v = matching.next().context("invalid_choice")?["value"]
                        .as_str()
                        .unwrap();
                    ensure!(matching.next().is_none(), "ambiguous_choice");
                    v
                } else {
                    raw
                }
            };
            data.push((name.into(), v.into()));
        }
    }
    ensure!(
        used.len() == map.len(),
        "answers_must_cover_exact_page_fields"
    );
    let button = need(f, "[name=next][type=submit]:not([disabled])")?;
    data.push((
        "next".into(),
        button
            .attr("value")
            .map(String::from)
            .unwrap_or_else(|| text(button)),
    ));
    Ok(data)
}
fn path(t: &Attempt, endpoint: &str, page: Option<u32>) -> String {
    let mut path = format!("/mod/quiz/{endpoint}?attempt={}&cmid={}", t.attempt, t.id);
    if let Some(n) = page {
        path.push_str(&format!("&page={n}"));
    }
    path
}

fn review(s: &Session, t: &Attempt, page: u32, finished: bool) -> Result<Value> {
    let path = path(t, "review.php", (page != 0).then_some(page));
    let doc = s.page(&path)?;
    let status = one(doc.root_element(), ".quizreviewsummary")
        .and_then(|table| row(table, "ステータス"))
        .map(text);
    let ok = status.as_deref() == Some("終了");
    let mut out = json!({"id":t.id,"attempt":t.attempt,"status":status,"ok":ok});
    if !finished {
        out["questions"] = json!(questions(doc.root_element())?)
    } else if ok {
        moodle::evidence(
            t.id,
            &mut out,
            json!({"finalUrl":format!("{}{path}",s.base),"text":"ステータス 終了"}),
        )?;
    }
    Ok(out)
}

fn finish_data(f: El, data: &[(String, String)], attempt: u64) -> Result<()> {
    ensure!(
        field(data, "attempt")? == attempt.to_string()
            && field(data, "finishattempt")? == "1"
            && !data.iter().any(|(k, v)| k == "timeup" && v != "0")
            && one(f, "[type=checkbox],[type=password]").is_none()
            && one(
                f,
                "button[type=submit]:not([disabled]),input[type=submit]:not([disabled])"
            )
            .is_some(),
        "missing_finish_confirmation"
    );
    Ok(())
}

pub fn run(s: &Session, action: Action) -> Result<Value> {
    use Action::*;
    let id = match &action {
        List { course } => return moodle::activities(s, *course, true),
        Status { id } | Start { id, .. } => *id,
        Review { target, .. }
        | Questions { target, .. }
        | Save { target, .. }
        | Finish { target, .. }
        | Summary { target } => target.id,
    };
    let view = s.page(&format!("/mod/quiz/view.php?id={id}"))?;
    let info = overview(view.root_element(), id)?;
    let attempts = info["attempts"].as_array().unwrap();
    let (t, page) = match &action {
        Status { .. } => return Ok(info),
        Start { confirm, .. } => {
            ensure!(
                *confirm && attempts.iter().all(|a| a["status"] == "終了"),
                "check_existing_attempt"
            );
            return start(s, view.root_element(), id);
        }
        Review { target, page } => {
            ensure!(
                attempts.iter().any(|a| a["attempt"] == target.attempt),
                "review_not_listed"
            );
            return review(s, target, *page, false);
        }
        Questions { target, page } | Save { target, page, .. } => (target, Some(*page)),
        Summary { target } | Finish { target, .. } => (target, None),
        List { .. } => unreachable!(),
    };
    let mut active = attempts.iter().filter(|a| a["status"] == "進行中");
    let current = active.next().context("no_matching_active_attempt")?;
    ensure!(
        active.next().is_none()
            && (current["attempt"].is_null() || current["attempt"] == t.attempt),
        "no_matching_active_attempt"
    );
    let doc = s.page(&path(
        t,
        if page.is_some() {
            "attempt.php"
        } else {
            "summary.php"
        },
        page,
    ))?;
    let root = doc.root_element();
    if current["attempt"].is_null() {
        ensure!(
            all(root, "a[href*='/mod/quiz/view.php?']")
                .into_iter()
                .filter_map(|a| Url::parse(attr(a, "href")).ok())
                .any(|u| param(&u, "id") == Some(id)),
            "unconfirmed_activity"
        );
    }
    if matches!(action, Summary { .. }) {
        return Ok(
            json!({"id":id,"attempt":t.attempt,"summary":text(one(root,".quizsummaryofattempt,#quizsummaryofattempt").or_else(||one(root,"#region-main")).context("missing_summary")?)}),
        );
    }
    let (dest, f, data) = form(
        s,
        root,
        if page.is_some() {
            "form#responseform"
        } else {
            "form"
        },
        "processattempt.php",
    )?;
    if let Finish { confirm, .. } = &action {
        ensure!(*confirm, "confirmation_required");
        finish_data(f, &data, t.attempt)?;
        let res = s.send(s.post(&dest).form(&data))?;
        location(s, res.url(), &["review.php"], id, Some(t.attempt))?;
        return review(s, t, 0, true);
    }
    let n = page.context("missing_page")?;
    ensure!(
        field(&data, "attempt")? == t.attempt.to_string()
            && field(&data, "thispage")? == n.to_string(),
        "attempt_mismatch"
    );
    let Save {
        answers, confirm, ..
    } = &action
    else {
        return Ok(json!({"id":id,"attempt":t.attempt,"page":n,"questions":questions(f)?}));
    };
    ensure!(*confirm, "confirmation_required");
    let raw = fs::read_to_string(answers).context("answers_unreadable")?;
    let values =
        serde_json::from_str(raw.trim_start_matches('\u{feff}')).context("invalid_answers_json")?;
    let payload = answer_data(f, data, &values, n)?;
    let res = s.send(s.post(&dest).form(&payload))?;
    location(
        s,
        res.url(),
        &["summary.php", "attempt.php"],
        id,
        Some(t.attempt),
    )?;
    let url = res.url().clone();
    let next = url.path().rsplit('/').next().unwrap();
    let after = Html::parse_document(&res.text()?);
    let selector = if next == "summary.php" {
        "#quizsummaryofattempt,.quizsummaryofattempt,form [name=finishattempt]"
    } else {
        "form#responseform"
    };
    ensure!(
        one(after.root_element(), selector).is_some()
            && one(
                after.root_element(),
                ".error,.errormessage,.validationerror,.alert-danger"
            )
            .is_none(),
        "save_unconfirmed"
    );
    Ok(
        json!({"id":id,"attempt":t.attempt,"next":next,"page":param(&url,"page").map(|n|n.to_string()),"submitted":false}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    const FORM: &str = r#"<form>
      <input type=hidden name=thispage value=0><input type=hidden name=nextpage value=-1>
      <input type=hidden name=slots value=1><div class=que><div class=formulation>
      <input type=hidden name="q8:1_:sequencecheck" value=5>
      <input type=text name="q8:1_sub1_answer">
      <select name="q8:1_sub2_answer"><option value=0>青</option><option value=2>赤</option></select>
      <input type=hidden name="q8:1_choice0" value=0><input type=checkbox name="q8:1_choice0" value=1>
      <label><input type=radio name="q8:1_answer" value=3>はい</label></div></div>
      <input type=submit name=next value=次へ></form>"#;
    fn answers() -> Value {
        json!({"q8:1_sub1_answer":"1/3","q8:1_sub2_answer":"赤","q8:1_choice0":true,"q8:1_answer":"3"})
    }
    #[test]
    fn save_only() {
        let doc = Html::parse_document(FORM);
        let f = doc.root_element();
        let data = answer_data(f, hidden(f), &answers(), 0).unwrap();
        assert_eq!(field(&data, "q8:1_sub2_answer").unwrap(), "2");
        assert_eq!(field(&data, "q8:1_:sequencecheck").unwrap(), "5");
        assert_eq!(data.iter().filter(|(k, _)| k == "q8:1_choice0").count(), 2);
        assert!(!data.iter().any(|(k, _)| k == "finishattempt"));
    }
    #[test]
    fn reject_unexpected_answers() {
        let doc = Html::parse_document(FORM);
        let f = doc.root_element();
        let mut a = answers();
        a["sesskey"] = json!("test");
        let mut b = answers();
        b["q8:1_sub2_answer"] = json!("other");
        for x in [json!({}), a, b] {
            assert!(answer_data(f, hidden(f), &x, 0).is_err());
        }
        assert!(answer_data(f, hidden(f), &answers(), 1).is_err());
    }
    #[test]
    fn finish_requires_correct_attempt() {
        let doc = Html::parse_document(
            "<form><input type=hidden name=finishattempt value=1><input type=hidden name=attempt value=42><button type=submit>Finish</button></form>",
        );
        let f = doc.root_element();
        assert!(finish_data(f, &hidden(f), 42).is_ok());
        assert!(finish_data(f, &hidden(f), 41).is_err());
        assert!(finish_data(f, &[], 42).is_err());
    }
}

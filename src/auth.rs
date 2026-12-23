use crate::dom::*;
use anyhow::{Context, Result, bail, ensure};
use regex::Regex;
use reqwest::{
    blocking::{Client, RequestBuilder, Response},
    cookie::{CookieStore, Jar},
};
use scraper::Html;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use url::Url;

const LMS: &str = "https://lms.ealps.shinshu-u.ac.jp";
const IDP: &str = "https://gakunin.ealps.shinshu-u.ac.jp";
const TTL: u64 = 1800;

fn base(site: &str) -> Result<String> {
    ensure!(
        Regex::new(r"^20[0-9]{2}/[a-z0-9_-]+$")?.is_match(site),
        "invalid_site"
    );
    Ok(format!("{LMS}/{site}"))
}

fn config_contents(explicit: Option<&Path>) -> Result<String> {
    if let Some(path) = explicit {
        return fs::read_to_string(path).context("env_file_unreadable");
    }
    let root = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| env::home_dir().map(|h| h.join(".config")));
    let Some(root) = root else {
        return Ok(String::new());
    };
    match fs::read_to_string(root.join("ealps/env")) {
        Ok(file) => Ok(file),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(_) => bail!("env_file_unreadable"),
    }
}

fn credentials(env_file: Option<&Path>) -> Result<Option<[String; 3]>> {
    let file = config_contents(env_file)?;
    if file.is_empty() && env_file.is_none() && env::var_os("ACSU_LOGIN_ID").is_none() {
        return Ok(None);
    }
    let get = |key: &str| -> Result<String> {
        env::var(key)
            .ok()
            .or_else(|| {
                file.lines()
                    .filter_map(|l| l.split_once('='))
                    .filter(|(k, _)| k.trim() == key)
                    .map(|(_, v)| {
                        let v = v.trim();
                        match v.as_bytes() {
                            [b'"', .., b'"'] | [39, .., 39] => &v[1..v.len() - 1],
                            _ => v,
                        }
                        .to_owned()
                    })
                    .next_back()
            })
            .filter(|v| !v.is_empty())
            .context("missing_config")
    };
    Ok(Some([
        get("ACSU_LOGIN_ID")?,
        get("ACSU_LOGIN_PASSWORD")?,
        get("ACSU_LOGIN_MULTIFACTOR")?,
    ]))
}

// A separate slot for a user who has no saved ACSU settings.
fn cache(base: &str, identity: Option<&[String; 3]>) -> Option<PathBuf> {
    let home = env::home_dir()?;
    #[cfg(unix)]
    let root = {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt};
        let uid = home.metadata().ok()?.uid();
        let private = |path: &Path| {
            path.is_absolute()
                && path
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_dir() && m.uid() == uid && m.mode() & 0o077 == 0)
        };
        if let Some(path) = env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| private(p))
        {
            path
        } else {
            let path = home.join(".cache/ealps");
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&path)
                .ok()?;
            if !private(&path) {
                return None;
            }
            path
        }
    };
    #[cfg(not(unix))]
    let root = {
        let path = home.join("AppData/Local/ealps");
        fs::create_dir_all(&path).ok()?;
        path
    };
    let key = identity.map_or_else(
        || format!("interactive:{base}"),
        |v| format!("{base}:{}", v[0]),
    );
    let hash = format!("{:x}", Sha256::digest(key));
    Some(root.join(format!("ealps-{}", &hash[..24])))
}

fn cached(path: &PathBuf) -> Option<(String, u64)> {
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let age = meta.modified().ok()?.elapsed().ok()?.as_secs();
    let value = fs::read_to_string(path).ok()?;
    if age >= TTL
        || !Regex::new(r"^MoodleSession\w*=[\w,-]+$")
            .ok()?
            .is_match(&value)
    {
        return None;
    }
    Some((value, TTL - age))
}

pub fn local_auth(site: &str, env_file: Option<&Path>, logout: bool) -> Result<Value> {
    let path = cache(&base(site)?, credentials(env_file)?.as_ref());
    if logout
        && let Some(p) = path.as_ref()
        && p.try_exists()?
    {
        fs::remove_file(p)?;
    }
    let remaining = path.as_ref().and_then(cached).map_or(0, |(_, t)| t);
    Ok(
        json!({"site":site,"cache_enabled":path.is_some(),"cached":remaining>0,"remaining_seconds":remaining}),
    )
}

pub(crate) struct Session {
    pub base: String,
    pub home: Html,
    pub reused: bool,
    client: Client,
}
fn origin(url: &Url) -> String {
    url.origin().ascii_serialization()
}
fn allowed(url: &Url) -> bool {
    url.username().is_empty()
        && url.password().is_none()
        && matches!(origin(url).as_str(), IDP | LMS)
}

impl Session {
    pub fn get(&self, url: &str) -> Result<Response> {
        self.send(self.client.get(url))
    }
    pub fn post(&self, url: &str) -> RequestBuilder {
        self.client.post(url)
    }
    pub fn send(&self, builder: RequestBuilder) -> Result<Response> {
        let mut request = builder.build().context("invalid_request")?;
        for _ in 0..16 {
            ensure!(allowed(request.url()), "unexpected_origin");
            let get = request.method() == reqwest::Method::GET;
            let response = self
                .client
                .execute(request)
                .context("http_request_failed")?;
            let code = response.status().as_u16();
            if (200..300).contains(&code) {
                return Ok(response);
            }
            ensure!(
                matches!(code, 301..=303) || get && matches!(code, 307 | 308),
                "unexpected_http_status"
            );
            let location = response
                .headers()
                .get("location")
                .context("missing_redirect")?
                .to_str()?;
            let url = response.url().join(location)?;
            request = self.client.get(url).build()?;
        }
        bail!("redirect_limit")
    }
    pub fn page(&self, path: &str) -> Result<Html> {
        let url = format!("{}{path}", self.base);
        let r = self.get(&url)?;
        ensure!(r.url().as_str() == url, "unexpected_page");
        let doc = Html::parse_document(&r.text()?);
        ensure!(
            one(doc.root_element(), "a[href*='/login/logout.php']").is_some(),
            "login_required"
        );
        Ok(doc)
    }

    pub fn login(site: &str, env_file: Option<&Path>, fresh: bool) -> Result<Self> {
        let base = base(site)?;
        let identity = credentials(env_file)?;
        let path = cache(&base, identity.as_ref());
        Self::connect(site, base, identity, path, fresh)
    }

    pub fn interactive(site: &str, env_file: Option<&Path>, gui: bool) -> Result<Self> {
        let base = base(site)?;
        let existing = credentials(env_file)?;
        let path = cache(&base, existing.as_ref()).context("private_cache_unavailable")?;
        let input = crate::interactive::prompt(gui)?;
        ensure!(
            existing.is_none_or(|c| c[0] == input[0]),
            "configured_account_mismatch"
        );
        Self::connect(site, base, Some(input), Some(path), true)
    }

    fn connect(
        site: &str,
        base: String,
        identity: Option<[String; 3]>,
        path: Option<PathBuf>,
        fresh: bool,
    ) -> Result<Self> {
        let saved = if fresh {
            None
        } else {
            path.as_ref().and_then(cached)
        };
        ensure!(identity.is_some() || saved.is_some(), "login_required");
        let jar = Arc::new(Jar::default());
        let start = Url::parse(&format!("{base}/my/courses.php"))?;
        if let Some((cookie, _)) = saved {
            jar.add_cookie_str(
                &format!("{cookie}; Path=/{site}/; Secure; HttpOnly"),
                &start,
            );
        }
        let client = Client::builder()
            .user_agent(concat!("ealps-cli/", env!("CARGO_PKG_VERSION")))
            .cookie_provider(jar.clone())
            .timeout(Duration::from_secs(25))
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .build()?;
        let mut session = Self {
            base,
            home: Html::new_document(),
            client,
            reused: false,
        };
        let mut response = session.get(start.as_str())?;
        let mut seen = std::collections::HashSet::new();
        for _ in 0..10 {
            let url = response.url().clone();
            let doc = Html::parse_document(&response.text()?);
            let root = doc.root_element();
            if url == start && one(root, "a[href*='/login/logout.php']").is_some() {
                session.reused = seen.is_empty();
                if !session.reused
                    && let Some(p) = path
                {
                    let cookies = jar.cookies(&start).context("session_cookie_missing")?;
                    let value = cookies
                        .to_str()?
                        .split("; ")
                        .find(|v| v.starts_with("MoodleSession"))
                        .context("session_cookie_missing")?;
                    let mut f = tempfile::NamedTempFile::new_in(p.parent().context("cache_path")?)?;
                    f.write_all(value.as_bytes())?;
                    f.persist(p).context("cache_write_failed")?;
                }
                session.home = doc;
                return Ok(session);
            }
            let [user, password, pattern] = identity.as_ref().context("login_required")?;
            ensure!(origin(&url) == IDP, "unexpected_login_page");
            if one(root, "#imatrix_div").is_some() {
                ensure!(
                    seen.contains("password") && seen.insert("wise"),
                    "mfa_required"
                );
                let next = url.join(&session.wise(root, &pattern)?)?;
                ensure!(origin(&next) == IDP, "unexpected_mfa_destination");
                response = session.get(next.as_str())?;
                continue;
            }
            let form = need(root, "form[method=post i]")?;
            let action = url.join(attr(form, "action"))?;
            let mut data = hidden(form);
            let stage = if one(form, "[name=SAMLResponse]").is_some() {
                ensure!(
                    origin(&action) == LMS && action.path() == "/Shibboleth.sso/SAML2/POST",
                    "unexpected_saml_destination"
                );
                "saml"
            } else {
                ensure!(origin(&action) == IDP, "unexpected_login_destination");
                if one(form, "[name=shib_idp_ls_supported]").is_some() {
                    "storage"
                } else if one(form, "[name=twuser]").is_some()
                    && one(form, "[name=twpassword]").is_some()
                {
                    data.push(("twuser".into(), user.clone()));
                    data.push(("twpassword".into(), password.clone()));
                    data.push(pair(need(form, "[name=login]")?));
                    "password"
                } else if let Some(consent) = one(form, "#_shib_idp_doNotRememberConsent") {
                    data.push(pair(consent));
                    data.push(pair(need(form, "[name=_eventId_proceed]")?));
                    "consent"
                } else {
                    bail!("auth_layout_changed")
                }
            };
            ensure!(seen.insert(stage), "auth_step_repeated");
            response = session.send(session.post(action.as_str()).form(&data))?;
        }
        bail!("auth_incomplete")
    }
    // Evaluate only the IdP's UI code, without host callbacks, files or network.
    fn wise(&self, root: El, pattern: &str) -> Result<String> {
        let script = |name: &str| -> Result<String> {
            let url = format!("{IDP}/idp/js/{name}.js");
            let r = self.get(&url)?;
            ensure!(r.url().as_str() == url, "script_redirect");
            Ok(r.text()?)
        };
        let otp = script("WisePointOTP")?;
        let ui = script("response_im")?;
        let settings = all(root, "script:not([src])")
            .into_iter()
            .map(|s| s.text().collect::<String>())
            .find(|s| s.contains("var challenge_array"))
            .context("missing_settings")?;
        let rt = rquickjs::Runtime::new().map_err(|_| anyhow::anyhow!("js_runtime"))?;
        rt.set_memory_limit(24 * 1024 * 1024);
        let now = Instant::now();
        rt.set_interrupt_handler(Some(Box::new(move || {
            now.elapsed() > Duration::from_secs(2)
        })));
        let ctx = rquickjs::Context::full(&rt).map_err(|_| anyhow::anyhow!("js_context"))?;
        ctx.with(|js| -> Result<String> {
            let eval = |source: &str| {
                let mut options = rquickjs::context::EvalOptions::default();
                options.strict = false;
                js.eval_with_options::<(), _>(source, options)
                    .map_err(|_| anyhow::anyhow!("js_error"))
            };
            eval(
                r#"
                var window=globalThis, navigator={userAgent:""}, elements=Object.create(null);
                var document={location:{}, getElementById(id) {
                    return elements[id] ||= {style:{},value:'',focus(){}};
                }};
                function setTimeout(task) { if(task==="login_proc();") login_proc(); }
            "#,
            )?;
            for (idx, source) in [&otp, &ui, &settings].iter().enumerate() {
                eval(source).with_context(|| format!("script_{idx}"))?;
            }
            let html = js
                .eval::<String, _>("__onload(); elements.imatrix_div.innerHTML")
                .ok()
                .context("panel")?;
            let panel = Html::parse_fragment(&html);
            let re = Regex::new(r"/imatrix/i([0-9]+)\.gif")?;
            let mut cells = std::collections::HashMap::new();
            for el in all(panel.root_element(), ".input_imgdiv_class[onclick]") {
                if let Some(c) = re.captures(attr(el, "style")) {
                    cells.insert(c[1].parse::<usize>()?, attr(el, "onclick"));
                }
            }
            let alphabet = "ABCDEFGHIJKLMNOPRSTUVWXYZ";
            ensure!(cells.len() == alphabet.len(), "unexpected_panel");
            for ch in pattern
                .to_ascii_uppercase()
                .chars()
                .filter(|c| !c.is_whitespace())
            {
                let index = alphabet.find(ch).context("invalid_pattern")? + 1;
                eval(cells.get(&index).context("missing_button")?)?;
            }
            eval(attr(
                need(panel.root_element(), "#btnLogin[onclick]")?,
                "onclick",
            ))?;
            js.eval::<String, _>("document.location.href")
                .ok()
                .context("missing_continuation")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restrict_destinations() {
        for u in [LMS, IDP] {
            assert!(allowed(&Url::parse(u).unwrap()));
        }
        for u in [
            "http://lms.ealps.shinshu-u.ac.jp",
            "https://lms.ealps.shinshu-u.ac.jp.example.org",
            "https://example.org/",
            "https://user@lms.ealps.shinshu-u.ac.jp",
        ] {
            assert!(!allowed(&Url::parse(u).unwrap()));
        }
        assert!(base("2026/../").is_err());
    }
    #[test]
    fn only_moodle_session_is_reusable() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("cache");
        for v in [
            "other=demo",
            "MoodleSession=demo; other=demo",
            "MoodleSession=demo\r\n",
        ] {
            fs::write(&file, v).unwrap();
            assert!(cached(&file).is_none());
        }
        fs::write(&file, "MoodleSession=demo").unwrap();
        assert!(cached(&file).is_some());
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(TTL + 1))
            .unwrap();
        assert!(cached(&file).is_none());
    }
}

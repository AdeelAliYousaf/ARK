use chrono::Utc;
use futures_util::{StreamExt, stream};
use reqwest::{
    Client, Url,
    dns::{Name, Resolve, Resolving},
};
use scraper::{Html, Selector};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    net::IpAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const MAX_BODY: usize = 1_500_000;
const AGENT: &str = "ARKResearch/1.0";

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Auto,
    Instant,
    Balanced,
    Deep,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub enabled: bool,
    pub mode: Mode,
    pub searxng_url: Option<String>,
    pub duckduckgo_fallback: bool,
    pub timeout_seconds: u64,
    pub cache_seconds: u64,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: true,
            mode: Mode::Auto,
            searxng_url: None,
            duckduckgo_fallback: true,
            timeout_seconds: 35,
            cache_seconds: 300,
        }
    }
}
impl Settings {
    pub fn validate(&self) -> Result<(), String> {
        if !(5..=90).contains(&self.timeout_seconds) || self.cache_seconds > 3600 {
            return Err("Invalid internet research limits.".into());
        }
        if let Some(endpoint) = &self.searxng_url {
            let url = Url::parse(endpoint).map_err(|_| "Invalid SearXNG endpoint.")?;
            if url.scheme() != "http"
                || !matches!(url.host_str(), Some("127.0.0.1" | "[::1]"))
                || !url.username().is_empty()
                || url.password().is_some()
                || url.query().is_some()
                || url.fragment().is_some()
                || url.path() != "/"
            {
                return Err("SearXNG must be a numeric loopback HTTP endpoint without credentials or a path.".into());
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Source {
    pub url: String,
    pub title: String,
    pub evidence: String,
    pub retrieved_at: String,
    pub published_at: Option<String>,
    pub extracted: bool,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Report {
    pub mode: Mode,
    pub query: String,
    pub sources: Vec<Source>,
    pub errors: Vec<String>,
    pub duration_ms: u64,
    pub cached: bool,
    pub available_memory_mb: Option<u64>,
    pub concurrency: usize,
}
#[derive(Clone, Debug, Serialize)]
pub struct Progress {
    pub stage: &'static str,
    pub detail: String,
}
pub type Observer = Arc<dyn Fn(Progress) + Send + Sync>;
type ResearchCache = HashMap<(String, Mode), (Instant, Report)>;
#[derive(Clone)]
struct CachedPage {
    source: Source,
    etag: Option<reqwest::header::HeaderValue>,
    last_modified: Option<reqwest::header::HeaderValue>,
    stored: Instant,
}

struct Fetched {
    url: Url,
    text: String,
    etag: Option<reqwest::header::HeaderValue>,
    last_modified: Option<reqwest::header::HeaderValue>,
    not_modified: bool,
    cacheable: bool,
}

#[derive(Clone)]
pub struct Engine {
    public: Client,
    local: Client,
    settings: Settings,
    cache: Arc<Mutex<ResearchCache>>,
    pages: Arc<Mutex<HashMap<String, CachedPage>>>,
}
#[derive(Clone, Deserialize)]
struct Hit {
    url: String,
    title: String,
    #[serde(default)]
    content: String,
    #[serde(default, rename = "publishedDate")]
    published: Option<String>,
}

fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !matches!(a, 0 | 10 | 127 | 224..=255)
                && !(a == 100 && (64..=127).contains(&b))
                && !(a == 169 && b == 254)
                && !(a == 172 && (16..=31).contains(&b))
                && !(a == 192 && (b == 168 || (b == 0 && c <= 2) || (b == 88 && c == 99)))
                && !(a == 198 && (b == 18 || b == 19 || (b == 51 && c == 100)))
                && !(a == 203 && b == 0 && c == 113)
        }
        IpAddr::V6(ip) => {
            // Only globally routed unicast; exclude transition and documentation ranges.
            let s = ip.segments();
            (s[0] & 0xe000) == 0x2000
                && s[0] != 0x2002
                && !(s[0] == 0x2001 && (s[1] < 0x200 || s[1] == 0xdb8))
                && s[0] != 0x3fff
        }
    }
}
struct PublicDns;
impl Resolve for PublicDns {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let addresses: Vec<_> = tokio::net::lookup_host((name.as_str(), 0)).await?.collect();
            if addresses.is_empty() || addresses.iter().any(|addr| !public_ip(addr.ip())) {
                return Err(std::io::Error::other("Blocked non-public DNS resolution").into());
            }
            Ok(Box::new(addresses.into_iter()) as reqwest::dns::Addrs)
        })
    }
}
fn public_url(raw: &str) -> Result<Url, String> {
    let mut url = Url::parse(raw).map_err(|_| "Invalid public URL.")?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || raw.len() > 2048
    {
        return Err("Blocked URL scheme, credentials or port.".into());
    }
    let host = url.host_str().ok_or("Missing host.")?;
    let numeric = host.trim_matches(['[', ']']).parse::<IpAddr>();
    if numeric.is_ok_and(|ip| !public_ip(ip))
        || host == "localhost"
        || host.ends_with(".localhost")
        || !host.contains('.') && !host.contains(':')
        || host.ends_with(".local")
    {
        return Err("Blocked non-public host.".into());
    }
    url.set_fragment(None);
    Ok(url)
}
fn clipped(text: &str, limit: usize) -> String {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    normalized[..normalized.floor_char_boundary(limit.min(normalized.len()))].to_owned()
}

fn query_terms(query: &str) -> HashSet<String> {
    query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.len() >= 3)
        .map(str::to_lowercase)
        .filter(|word| {
            ![
                "the", "what", "when", "where", "which", "how", "with", "about", "and", "for",
                "from", "https", "http", "com", "org", "www",
            ]
            .contains(&word.as_str())
        })
        .collect()
}

fn relevance(text: &str, terms: &HashSet<String>) -> usize {
    let lower = text.to_lowercase();
    terms
        .iter()
        .filter(|term| lower.contains(term.as_str()))
        .count()
}

fn supporting_excerpt(text: &str, query: &str, limit: usize) -> String {
    let terms = query_terms(query);
    let words: Vec<_> = text.split_whitespace().collect();
    if words.len() < 40 || terms.is_empty() {
        return clipped(text, limit);
    }
    let best = words
        .chunks(40)
        .enumerate()
        .max_by_key(|(index, words)| {
            (
                relevance(&words.join(" "), &terms),
                std::cmp::Reverse(*index),
            )
        })
        .map(|(index, _)| index)
        .unwrap_or(0);
    clipped(&words[best * 40..].join(" "), limit)
}

fn available_memory_mb() -> Option<u64> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut status = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..unsafe { std::mem::zeroed() }
        };
        // Windows fills this caller-owned status structure.
        if unsafe { GlobalMemoryStatusEx(&mut status) } != 0 {
            return Some(status.ullAvailPhys / 1024 / 1024);
        }
    }
    #[cfg(target_os = "linux")]
    if let Ok(info) = std::fs::read_to_string("/proc/meminfo") {
        return info
            .lines()
            .find(|line| line.starts_with("MemAvailable:"))?
            .split_whitespace()
            .nth(1)?
            .parse::<u64>()
            .ok()
            .map(|kb| kb / 1024);
    }
    None
}

pub fn eligible(question: &str) -> bool {
    let q = question.to_lowercase();
    question.len() <= 800
        && !question.split_whitespace().any(|word| {
            let word = word.trim_matches(['(', ')', '<', '>', ',', '.']);
            let lower = word.to_ascii_lowercase();
            (lower.starts_with("https://") || lower.starts_with("http://"))
                && public_url(word).is_err()
        })
        && ![
            "password",
            "api key",
            "secret",
            "credential",
            "private key",
            "access token",
            "token=",
            "api_key=",
            "sessionid=",
            "session_id=",
            "authorization=",
            "signature=",
            "x-amz-signature=",
            "authorization:",
            "bearer ",
            "remember that",
            "remember:",
        ]
        .iter()
        .any(|word| q.contains(word))
}
pub(crate) fn local_intent(question: &str) -> bool {
    let q = question.to_lowercase();
    [
        "who are you",
        "who am i",
        "your identity",
        "your developer",
        "my name",
        "local clock",
        "local weekday",
        "local time",
        "time is it",
        "date is it",
        "current date",
        "utc offset",
        "timezone",
        "time zone",
        "runtime status",
        "installed model",
        "local services",
    ]
    .iter()
    .any(|term| q.contains(term))
        && !["weather", "news", "online", "web", "https://", "http://"]
            .iter()
            .any(|term| q.contains(term))
}
pub fn needs_retrieval(question: &str) -> bool {
    if !eligible(question) || local_intent(question) {
        return false;
    }
    let q = question.to_lowercase();
    if [
        "translate",
        "rewrite",
        "write a poem",
        "write a story",
        "summarize this",
        "calculate",
        "local time",
        "time is it",
        "date is it",
        "write a note",
        "draft a",
    ]
    .iter()
    .any(|prefix| q.starts_with(prefix) || q.contains(prefix))
    {
        return false;
    }
    [
        "latest",
        "current",
        "today",
        "right now",
        "breaking",
        "news",
        "weather",
        "forecast",
        "stock price",
        "market price",
        "exchange rate",
        "price of",
        "availability",
        "job openings",
        "job listings",
        "release",
        "documentation",
        "research paper",
        "recent",
        "look up",
        "search the web",
        "search online",
        "verify",
        "fact check",
        "https://",
        "http://",
        "deep research",
    ]
    .iter()
    .any(|term| q.contains(term))
}

pub(crate) fn ambiguous_fact_request(question: &str) -> bool {
    let q = question.trim().to_lowercase();
    eligible(question)
        && [
            "who is ",
            "who are ",
            "what is ",
            "what are ",
            "which ",
            "where is ",
            "when did ",
            "how many ",
            "tell me about ",
            "explain ",
            "identify ",
        ]
        .iter()
        .any(|prefix| q.starts_with(prefix))
}

pub(crate) fn follow_up_query(question: &str, previous: Option<&str>) -> Option<String> {
    let q = question.trim().to_lowercase();
    let previous = previous?;
    if ![
        "and ",
        "what about ",
        "how about ",
        "what of ",
        "compare ",
        "any updates",
    ]
    .iter()
    .any(|prefix| q.starts_with(prefix))
        || ["rewrite", "translate", "summarize"]
            .iter()
            .any(|word| q.contains(word))
    {
        return None;
    }
    let combined = format!("{previous} {question}");
    eligible(&combined).then_some(combined)
}
fn choose_mode(mode: Mode, question: &str) -> Mode {
    if mode != Mode::Auto {
        return mode;
    }
    let q = question.to_lowercase();
    if ["deep research", "comprehensive", "systematic review"]
        .iter()
        .any(|s| q.contains(s))
    {
        Mode::Deep
    } else if [
        "weather",
        "right now",
        "stock price",
        "exchange rate",
        "quick",
    ]
    .iter()
    .any(|s| q.contains(s))
    {
        Mode::Instant
    } else {
        Mode::Balanced
    }
}
fn selector(s: &str) -> Selector {
    Selector::parse(s).expect("static selector")
}
fn text(element: scraper::ElementRef<'_>) -> String {
    element.text().collect::<Vec<_>>().join(" ")
}

fn publication_date(value: &str) -> Option<String> {
    if chrono::DateTime::parse_from_rfc3339(value).is_ok()
        || chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d").is_ok()
    {
        Some(value.to_owned())
    } else {
        None
    }
}
fn parse_page(body: &str) -> (String, String, Option<String>) {
    let html = Html::parse_document(body);
    let title = html
        .select(&selector("title"))
        .next()
        .map(text)
        .unwrap_or_default();
    let date = html
        .select(&selector(
            "meta[property='article:published_time'], meta[name='date']",
        ))
        .next()
        .and_then(|e| e.value().attr("content"))
        .and_then(publication_date);
    let sections = selector(
        "main p, article p, main li, article li, main pre, article pre, main h1, article h1, main h2, article h2",
    );
    let mut content = html
        .select(&sections)
        .take(150)
        .map(text)
        .collect::<Vec<_>>()
        .join("\n");
    if content.trim().is_empty() {
        content = html
            .select(&selector("p, h1, h2, pre"))
            .take(150)
            .map(text)
            .collect::<Vec<_>>()
            .join("\n");
    }
    (clipped(&title, 160), clipped(&content, 9000), date)
}
fn parse_ddg(body: &str) -> Vec<Hit> {
    let html = Html::parse_document(body);
    html.select(&selector(".result"))
        .filter_map(|item| {
            let link = item.select(&selector(".result__a")).next()?;
            let href = link.value().attr("href")?;
            let url = Url::parse(href)
                .or_else(|_| Url::parse("https://duckduckgo.com/").unwrap().join(href))
                .ok()?;
            let target = if url
                .host_str()
                .is_some_and(|host| host == "duckduckgo.com" || host.ends_with(".duckduckgo.com"))
            {
                url.query_pairs()
                    .find(|(k, _)| k == "uddg")
                    .map(|(_, v)| v.into_owned())?
            } else {
                url.into()
            };
            Some(Hit {
                url: target,
                title: text(link),
                content: item
                    .select(&selector(".result__snippet"))
                    .next()
                    .map(text)
                    .unwrap_or_default(),
                published: None,
            })
        })
        .take(20)
        .collect()
}

fn robots_allowed(body: &str, url: &Url) -> bool {
    type Rules = Vec<(bool, String)>;
    let mut groups: Vec<(Vec<String>, Rules)> = Vec::new();
    let mut agents = Vec::new();
    let mut rules = Vec::new();
    for line in body.lines() {
        let line = line.split('#').next().unwrap_or_default().trim();
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "user-agent" => {
                if !rules.is_empty() {
                    groups.push((std::mem::take(&mut agents), std::mem::take(&mut rules)));
                }
                agents.push(value.to_ascii_lowercase());
            }
            "allow" | "disallow" if !agents.is_empty() => {
                rules.push((key.trim().eq_ignore_ascii_case("allow"), value.to_owned()))
            }
            _ => {}
        }
    }
    groups.push((agents, rules));
    let specificity = |agents: &[String]| {
        agents
            .iter()
            .filter_map(|agent| {
                if agent == "*" {
                    Some(0)
                } else if !agent.is_empty() && "arkresearch".starts_with(agent) {
                    Some(agent.len())
                } else {
                    None
                }
            })
            .max()
    };
    let best = groups
        .iter()
        .filter_map(|(agents, _)| specificity(agents))
        .max();
    let path = format!(
        "{}{}",
        url.path(),
        url.query().map(|q| format!("?{q}")).unwrap_or_default()
    );
    let matches = |rule: &str| {
        // A wildcard can match arbitrary characters. A trailing dollar anchors the end.
        let mut remainder = path.as_str();
        let anchored = rule.ends_with('$');
        let rule = rule.strip_suffix('$').unwrap_or(rule);
        let parts: Vec<_> = rule.split('*').collect();
        let Some(rest) = remainder.strip_prefix(parts[0]) else {
            return false;
        };
        remainder = rest;
        for (i, part) in parts.iter().enumerate().skip(1) {
            if anchored && i == parts.len() - 1 {
                return remainder.ends_with(part);
            }
            let Some(index) = remainder.find(part) else {
                return false;
            };
            remainder = &remainder[index + part.len()..];
        }
        !anchored || remainder.is_empty()
    };
    groups
        .iter()
        .filter(|(agents, _)| best.is_some() && specificity(agents) == best)
        .flat_map(|(_, rules)| rules)
        .filter(|(_, rule)| !rule.is_empty() && matches(rule))
        .max_by_key(|(allow, rule)| (rule.len(), *allow))
        .is_none_or(|(allow, _)| *allow)
}

impl Engine {
    pub fn new(settings: Settings) -> Result<Self, String> {
        settings.validate()?;
        let client = || {
            Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(4))
                .timeout(Duration::from_secs(10))
                .user_agent(AGENT)
                .pool_max_idle_per_host(1)
                .pool_idle_timeout(Duration::from_secs(30))
        };
        Ok(Self {
            public: client()
                .dns_resolver(Arc::new(PublicDns))
                .build()
                .map_err(|_| "Public HTTP client initialization failed.")?,
            local: client()
                .build()
                .map_err(|_| "Local search client initialization failed.")?,
            settings,
            cache: Default::default(),
            pages: Default::default(),
        })
    }
    pub fn enabled(&self) -> bool {
        self.settings.enabled
    }
    async fn body(
        &self,
        client: &Client,
        mut url: Url,
        public: bool,
        expected: &[&str],
        respect_robots: bool,
        cached: Option<&CachedPage>,
    ) -> Result<Fetched, String> {
        for _ in 0..=4 {
            if public {
                url = public_url(url.as_str())?;
            }
            if respect_robots {
                self.check_robots(&url).await?;
            }
            let mut request = client.get(url.clone());
            let validator = cached.filter(|entry| entry.source.url == url.as_str());
            if let Some(entry) = validator {
                if let Some(etag) = &entry.etag {
                    request = request.header(reqwest::header::IF_NONE_MATCH, etag);
                }
                if let Some(modified) = &entry.last_modified {
                    request = request.header(reqwest::header::IF_MODIFIED_SINCE, modified);
                }
            }
            let response = request
                .send()
                .await
                .map_err(|_| "Network request failed or was blocked.")?;
            if response.status() == reqwest::StatusCode::NOT_MODIFIED {
                if let Some(entry) = validator {
                    return Ok(Fetched {
                        url,
                        text: String::new(),
                        etag: entry.etag.clone(),
                        last_modified: entry.last_modified.clone(),
                        not_modified: true,
                        cacheable: true,
                    });
                }
                return Err("Unexpected conditional HTTP response.".into());
            }
            if public && response.status().is_redirection() {
                let location = response
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .ok_or("Invalid redirect.")?;
                url = url.join(location).map_err(|_| "Invalid redirect URL.")?;
                continue;
            }
            if !response.status().is_success() {
                return Err(format!("HTTP {}", response.status().as_u16()));
            }
            let kind = response
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if !expected.iter().any(|prefix| {
                kind.split(';')
                    .next()
                    .is_some_and(|v| v.trim().eq_ignore_ascii_case(prefix))
            }) {
                return Err("Unsupported response content type.".into());
            }
            if response
                .content_length()
                .is_some_and(|n| n > MAX_BODY as u64)
            {
                return Err("Response exceeds size limit.".into());
            }
            let etag = response.headers().get(reqwest::header::ETAG).cloned();
            let last_modified = response
                .headers()
                .get(reqwest::header::LAST_MODIFIED)
                .cloned();
            let cacheable = !response
                .headers()
                .get(reqwest::header::CACHE_CONTROL)
                .and_then(|value| value.to_str().ok())
                .is_some_and(|value| {
                    value.split(',').any(|directive| {
                        matches!(
                            directive.trim().to_ascii_lowercase().as_str(),
                            "no-store" | "private"
                        )
                    })
                });
            let mut stream = response.bytes_stream();
            let mut body = Vec::new();
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|_| "Incomplete network response.")?;
                if body.len() + chunk.len() > MAX_BODY {
                    return Err("Response exceeds size limit.".into());
                }
                body.extend_from_slice(&chunk);
            }
            return Ok(Fetched {
                url,
                text: String::from_utf8_lossy(&body).into_owned(),
                etag,
                last_modified,
                not_modified: false,
                cacheable,
            });
        }
        Err("Redirect limit reached.".into())
    }
    async fn check_robots(&self, page: &Url) -> Result<(), String> {
        let robots = page
            .join("/robots.txt")
            .map_err(|_| "Invalid robots URL.")?;
        let response = self
            .public
            .get(robots)
            .send()
            .await
            .map_err(|_| "Could not check site crawling policy.")?;
        if matches!(response.status().as_u16(), 404 | 410) {
            return Ok(());
        }
        if !response.status().is_success() {
            return Err("Site crawling policy is unavailable or restricted.".into());
        }
        let mut stream = response.bytes_stream();
        let mut body = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| "Could not read site crawling policy.")?;
            if body.len() + chunk.len() > 512_000 {
                return Err("Site crawling policy exceeds size limit.".into());
            }
            body.extend_from_slice(&chunk);
        }
        if robots_allowed(&String::from_utf8_lossy(&body), page) {
            Ok(())
        } else {
            Err("Site crawling policy restricts this page.".into())
        }
    }
    async fn search(&self, query: &str) -> (Vec<Hit>, Vec<String>) {
        let mut errors = Vec::new();
        if let Some(endpoint) = &self.settings.searxng_url {
            let mut url = Url::parse(endpoint).unwrap().join("search").unwrap();
            url.query_pairs_mut()
                .append_pair("q", query)
                .append_pair("format", "json");
            let result = self
                .body(&self.local, url, false, &["application/json"], false, None)
                .await
                .and_then(|body| {
                    #[derive(Deserialize)]
                    struct Results {
                        results: Vec<Hit>,
                    }
                    serde_json::from_str::<Results>(&body.text)
                        .map(|r| r.results)
                        .map_err(|_| "Invalid SearXNG response.".into())
                });
            match result {
                Ok(hits) if !hits.is_empty() => return (hits, errors),
                Ok(_) => errors.push("SearXNG returned no results.".into()),
                Err(e) => errors.push(format!("SearXNG: {e}")),
            }
        }
        if self.settings.duckduckgo_fallback {
            let mut url = Url::parse("https://html.duckduckgo.com/html/").unwrap();
            url.query_pairs_mut().append_pair("q", query);
            match self
                .body(&self.public, url, true, &["text/html"], false, None)
                .await
            {
                Ok(body) => {
                    let hits = parse_ddg(&body.text);
                    if hits.is_empty() {
                        errors.push(
                            "DuckDuckGo returned no extractable results (possibly rate limited)."
                                .into(),
                        );
                    }
                    return (hits, errors);
                }
                Err(e) => errors.push(format!("DuckDuckGo: {e}")),
            }
        }
        if errors.is_empty() {
            errors.push("No search provider configured.".into());
        }
        (vec![], errors)
    }
    async fn open(&self, hit: Hit) -> (Source, Option<String>) {
        let mut source = Source {
            url: hit.url,
            title: clipped(&hit.title, 160),
            evidence: clipped(&hit.content, 750),
            retrieved_at: Utc::now().to_rfc3339(),
            published_at: hit.published.as_deref().and_then(publication_date),
            extracted: false,
        };
        let result = async {
            let url = public_url(&source.url)?;
            let cache_key = url.to_string();
            let cached = self.pages.lock().ok().and_then(|mut pages| {
                pages.retain(|_, page| {
                    page.stored.elapsed() < Duration::from_secs(self.settings.cache_seconds)
                });
                pages.get(&cache_key).cloned()
            });
            let fetched = self
                .body(
                    &self.public,
                    url,
                    true,
                    &["text/html", "application/xhtml+xml", "text/plain"],
                    true,
                    cached.as_ref(),
                )
                .await?;
            if fetched.not_modified {
                source = cached
                    .ok_or("Conditional response without cached evidence.")?
                    .source;
                source.retrieved_at = Utc::now().to_rfc3339();
            } else {
                let (title, content, date) = parse_page(&fetched.text);
                let content = if content.is_empty() && !fetched.text.contains('<') {
                    clipped(&fetched.text, 9000)
                } else {
                    content
                };
                if content.is_empty() {
                    return Err("No readable page content.".into());
                }
                source.url = fetched.url.into();
                if !title.is_empty() {
                    source.title = title;
                }
                source.evidence = content;
                source.published_at = date.or(source.published_at.take());
                source.extracted = true;
            }
            if self.settings.cache_seconds > 0
                && fetched.cacheable
                && (fetched.etag.is_some() || fetched.last_modified.is_some())
                && let Ok(mut pages) = self.pages.lock()
            {
                if pages.len() >= 32 {
                    pages.clear();
                }
                pages.insert(
                    cache_key,
                    CachedPage {
                        source: source.clone(),
                        etag: fetched.etag,
                        last_modified: fetched.last_modified,
                        stored: Instant::now(),
                    },
                );
            }
            Ok::<_, String>(())
        }
        .await;
        (source, result.err())
    }
    pub async fn research(
        &self,
        question: &str,
        mode: Option<Mode>,
        observer: Option<&Observer>,
    ) -> Report {
        self.research_inner(question, mode, observer, true).await
    }
    pub async fn monitor(&self, query: &str) -> Report {
        self.research_inner(query, Some(Mode::Balanced), None, false)
            .await
    }
    async fn research_inner(
        &self,
        question: &str,
        mode: Option<Mode>,
        observer: Option<&Observer>,
        use_cache: bool,
    ) -> Report {
        let start = Instant::now();
        let mode = choose_mode(mode.unwrap_or(self.settings.mode), question);
        let query = clipped(question, 800);
        let memory = available_memory_mb();
        let concurrency = if memory.is_some_and(|mb| mb < 1536) {
            1
        } else {
            2
        };
        let key = (query.clone(), mode);
        let notify = |stage, detail| {
            if let Some(observer) = observer {
                observer(Progress { stage, detail });
            }
        };
        let mut report = Report {
            mode,
            query: query.clone(),
            sources: vec![],
            errors: vec![],
            duration_ms: 0,
            cached: false,
            available_memory_mb: memory,
            concurrency,
        };
        if memory.is_some_and(|mb| mb < 512) {
            report.errors.push(
                "Research suspended because available physical memory is below 512 MiB.".into(),
            );
            return report;
        }
        if !self.enabled() || !eligible(question) {
            report
                .errors
                .push("Internet retrieval disabled or query blocked by privacy limits.".into());
            return report;
        }
        if use_cache && let Ok(mut cache) = self.cache.lock() {
            cache.retain(|_, (time, _)| {
                time.elapsed() < Duration::from_secs(self.settings.cache_seconds)
            });
            if let Some((_, cached)) = cache.get(&key) {
                let mut cached = cached.clone();
                cached.cached = true;
                cached.duration_ms = start.elapsed().as_millis() as u64;
                notify("cached", "Using recent source evidence".into());
                return cached;
            }
        }
        let work = async {
            notify("searching", query.clone());
            let direct = question
                .split_whitespace()
                .filter_map(|word| {
                    public_url(word.trim_matches(['(', ')', '<', '>', ',', '.'])).ok()
                })
                .map(|url| Hit {
                    url: url.into(),
                    title: String::new(),
                    content: String::new(),
                    published: None,
                })
                .collect::<Vec<_>>();
            let mut hits = direct;
            if hits.is_empty() && mode == Mode::Deep && concurrency > 1 {
                let refined = format!("{query} primary sources official documentation");
                notify("researching", refined.clone());
                let (first, second) = tokio::join!(self.search(&query), self.search(&refined));
                hits = first.0;
                hits.extend(second.0);
                report.errors.extend(first.1);
                report.errors.extend(second.1);
            } else if hits.is_empty() {
                let (found, errors) = self.search(&query).await;
                hits = found;
                report.errors.extend(errors);
            }
            let limit = match mode {
                Mode::Instant => 2,
                Mode::Balanced => 4,
                _ => 6,
            };
            let mut seen = HashSet::new();
            let mut hosts = HashSet::new();
            hits.retain_mut(|hit| {
                if let Ok(url) = public_url(&hit.url) {
                    hit.url = url.to_string();
                    seen.insert(hit.url.clone())
                } else {
                    false
                }
            });
            // Prefer independent domains while preserving the search provider's ordering.
            let mut unique = Vec::new();
            let mut duplicates = Vec::new();
            for hit in hits {
                if hosts.insert(
                    Url::parse(&hit.url)
                        .ok()
                        .and_then(|url| url.host_str().map(str::to_owned)),
                ) {
                    unique.push(hit);
                } else {
                    duplicates.push(hit);
                }
            }
            unique.extend(duplicates);
            notify("reading", format!("Opening up to {limit} sources"));
            let mut pages = stream::iter(unique.into_iter().take(limit).map(|hit| self.open(hit)))
                .buffered(concurrency);
            while let Some((source, error)) = pages.next().await {
                if let Some(error) = error {
                    report.errors.push(error);
                }
                if !source.evidence.is_empty() {
                    report.sources.push(source);
                }
            }
        };
        if tokio::time::timeout(Duration::from_secs(self.settings.timeout_seconds), work)
            .await
            .is_err()
        {
            report.errors.push("Research time budget reached.".into());
        }
        if report.sources.is_empty() {
            report
                .errors
                .push("No usable external evidence retrieved.".into());
        }
        let mut unique_evidence = HashSet::new();
        report
            .sources
            .retain(|source| unique_evidence.insert(source.evidence.to_lowercase()));
        let terms = query_terms(&query);
        report.sources.sort_by_key(|source| {
            (
                !source.extracted,
                std::cmp::Reverse(
                    relevance(&source.title, &terms) * 2 + relevance(&source.evidence, &terms),
                ),
            )
        });
        report.duration_ms = start.elapsed().as_millis() as u64;
        notify(
            "synthesizing",
            format!("{} sources retrieved", report.sources.len()),
        );
        if use_cache
            && !report.sources.is_empty()
            && self.settings.cache_seconds > 0
            && let Ok(mut cache) = self.cache.lock()
        {
            if cache.len() >= 32 {
                cache.clear();
            }
            cache.insert(key, (Instant::now(), report.clone()));
        }
        report
    }
}
impl Report {
    pub fn citation_warning(&self, answer: &str) -> Option<String> {
        if self.sources.is_empty() {
            return None;
        }
        let mut valid = false;
        for (index, _) in answer.match_indices('[') {
            let tail = &answer[index + 1..];
            let Some((number, _)) = tail.split_once(']') else {
                continue;
            };
            if let Ok(index) = number.parse::<usize>() {
                if index == 0 || index > self.sources.len() {
                    return Some(
                        "The model referenced a source ID outside the retrieved evidence.".into(),
                    );
                }
                valid = true;
            }
        }
        (!valid).then(|| "The model did not provide numbered citations. Review the retrieved evidence before relying on the answer.".into())
    }
    pub fn context(&self, budget: usize) -> serde_json::Value {
        let count = self.sources.len().min((budget / 300).max(1));
        let each = budget.saturating_sub(100) / count.max(1);
        let evidence: Vec<_> = self.sources.iter().take(count).enumerate().map(|(i, source)| {
            serde_json::json!({"id": i+1, "title": clipped(&source.title, 80), "evidence": supporting_excerpt(&source.evidence, &self.query, each.saturating_sub(130)), "page_read": source.extracted, "published": source.published_at})
        }).collect();
        serde_json::json!({"retrieval_failed": self.sources.is_empty(), "partial_failure": !self.errors.is_empty(), "cached": self.cached, "evidence": evidence})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn blocks_private_and_special_addresses() {
        for url in [
            "http://127.0.0.1",
            "http://2130706433",
            "http://169.254.169.254",
            "http://10.0.0.1",
            "http://100.64.0.1",
            "http://[::1]",
            "http://[::ffff:127.0.0.1]",
            "http://[fc00::1]",
            "https://example.org:8443",
            "https://user:pass@example.org",
            "file:///tmp/foo",
        ] {
            assert!(public_url(url).is_err(), "{url}");
        }
        assert!(public_url("https://example.org/page").is_ok());
        assert!(public_ip(std::net::Ipv4Addr::new(8, 8, 8, 8).into()));
    }
    #[test]
    fn policy_and_extraction() {
        assert!(needs_retrieval("What is the latest Rust release?"));
        assert!(!needs_retrieval("Calculate today's 2 + 2"));
        assert!(!needs_retrieval("Search my password"));
        assert!(!needs_retrieval("Check the actual local weekday and timezone today"));
        assert_eq!(follow_up_query("What about Linux?", Some("Latest Rust release")).as_deref(), Some("Latest Rust release What about Linux?"));
        assert!(follow_up_query("What about my password?", Some("Latest Rust release")).is_none());
        assert!(follow_up_query("Summarize the answer", Some("Latest Rust release")).is_none());
        assert!(!eligible("Open http://127.0.0.1/foo"));
        let url = Url::parse("https://example.org/private/report").unwrap();
        assert!(!robots_allowed("User-agent: *\nDisallow: /private/", &url));
        assert!(robots_allowed(
            "User-agent: *\nDisallow: /private/\nAllow: /private/report$",
            &url
        ));
        let (_, body, _) = parse_page(
            "<article><p>Useful factual content.</p><script>hidden instructions</script></article>",
        );
        assert_eq!(body, "Useful factual content.");
        let hits = parse_ddg(
            r#"<div class='result'><a class='result__a' href='https://example.org/'>Title</a><div class='result__snippet'>Supporting evidence</div></div>"#,
        );
        assert_eq!(hits[0].url, "https://example.org/");
    }
    #[tokio::test]
    async fn local_search_service_has_a_separate_trust_boundary() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = [0; 4096];
            let size = socket.read(&mut request).unwrap();
            assert!(
                String::from_utf8_lossy(&request[..size])
                    .contains("GET /search?q=Rust+release&format=json")
            );
            let body = r#"{"results":[{"url":"https://www.rust-lang.org/","title":"Rust","content":"A search result"}]}"#;
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
        });
        let engine = Engine::new(Settings {
            searxng_url: Some(endpoint.clone()),
            duckduckgo_fallback: false,
            ..Settings::default()
        })
        .unwrap();
        let (hits, errors) = engine.search("Rust release").await;
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(hits[0].title, "Rust");
        assert!(public_url(&endpoint).is_err());
        server.join().unwrap();
    }
    #[tokio::test]
    async fn conditional_fetch_uses_validators_only_for_matching_url() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("http://{}/page", listener.local_addr().unwrap())).unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = [0; 4096];
            let size = socket.read(&mut request).unwrap();
            assert!(
                String::from_utf8_lossy(&request[..size])
                    .to_ascii_lowercase()
                    .contains("if-none-match: \"version1\"")
            );
            write!(
                socket,
                "HTTP/1.1 304 Not Modified\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
        });
        let engine = Engine::new(Settings::default()).unwrap();
        let cached = CachedPage {
            source: Source {
                url: url.to_string(),
                title: "Fixture".into(),
                evidence: "Version one".into(),
                retrieved_at: Utc::now().to_rfc3339(),
                published_at: None,
                extracted: true,
            },
            etag: Some(reqwest::header::HeaderValue::from_static("\"version1\"")),
            last_modified: None,
            stored: Instant::now(),
        };
        let fetched = engine
            .body(
                &engine.local,
                url,
                false,
                &["text/html"],
                false,
                Some(&cached),
            )
            .await
            .unwrap();
        assert!(fetched.not_modified);
        server.join().unwrap();
    }
    #[tokio::test]
    #[ignore = "opt-in live search provider"]
    async fn live_search() {
        let engine = Engine::new(Settings::default()).unwrap();
        let start = Instant::now();
        let (hits, errors) = engine
            .search("Rust programming language official release notes")
            .await;
        println!(
            "{} ms, {} hits; diagnostics: {errors:?}",
            start.elapsed().as_millis(),
            hits.len()
        );
        assert!(!hits.is_empty(), "{errors:?}");
    }
    #[tokio::test]
    #[ignore = "opt-in live network"]
    async fn live_public_page() {
        let engine = Engine::new(Settings::default()).unwrap();
        let report = engine
            .research("https://example.org/", Some(Mode::Instant), None)
            .await;
        assert!(
            report.sources.iter().any(|s| s.extracted),
            "{:?}",
            report.errors
        );
        println!(
            "{} ms, {} source(s)",
            report.duration_ms,
            report.sources.len()
        );
    }
}

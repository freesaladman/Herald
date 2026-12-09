//! Connection settings: parsing and validation shared by `validate` and `connect`.

use herald_core::config::ConnectionConfig;
use regex::Regex;
use reqwest::header::HeaderName;
use url::{Host, Url};

pub const DEFAULT_HEADER: &str = "Authorization";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Gt,
    Ge,
    Lt,
    Le,
    Eq,
    Ne,
}

impl Op {
    pub fn parse(s: &str) -> Option<Op> {
        Some(match s {
            ">" => Op::Gt,
            ">=" => Op::Ge,
            "<" => Op::Lt,
            "<=" => Op::Le,
            "==" => Op::Eq,
            "!=" => Op::Ne,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Op::Gt => ">",
            Op::Ge => ">=",
            Op::Lt => "<",
            Op::Le => "<=",
            Op::Eq => "==",
            Op::Ne => "!=",
        }
    }

    pub fn holds(self, left: f64, right: f64) -> bool {
        match self {
            Op::Gt => left > right,
            Op::Ge => left >= right,
            Op::Lt => left < right,
            Op::Le => left <= right,
            Op::Eq => left == right,
            Op::Ne => left != right,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Rule {
    Change,
    Threshold { op: Op, operand: f64, raw: String },
    Regex(Regex),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthKind {
    None,
    Header,
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub url: String,
    pub host: String,
    pub path: String,
    pub label: String,
    pub rule: Rule,
    pub auth: AuthKind,
    pub header_name: String,
}

/// A setting as text; numbers are accepted for `value`.
fn text(cfg: &ConnectionConfig, key: &str) -> Result<String, String> {
    let Some(v) = cfg.settings.get(key) else {
        return Ok(String::new());
    };
    if let Some(s) = v.as_str() {
        return Ok(s.trim().to_string());
    }
    match (key, v.as_integer(), v.as_float()) {
        ("value", Some(i), _) => Ok(i.to_string()),
        ("value", _, Some(f)) => Ok(f.to_string()),
        _ => Err(format!("{key} must be a string")),
    }
}

fn parse_url(raw: &str) -> Result<String, String> {
    if raw.is_empty() {
        return Err("url is required".into());
    }
    let url = Url::parse(raw).map_err(|_| "url must be a valid URL".to_string())?;
    if url.fragment().is_some() {
        return Err("url must not include a fragment".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("url must not include credentials".into());
    }
    let loopback = match url.host() {
        Some(Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => return Err("url must include a host".into()),
    };
    match url.scheme() {
        "https" => {}
        "http" if loopback => {}
        "http" => return Err("url must use https (http is only allowed for localhost)".into()),
        _ => return Err("url must be an https URL".into()),
    }
    Ok(url.host_str().unwrap_or_default().to_string())
}

fn parse_rule(
    errs: &mut Vec<(&'static str, String)>,
    mode: &str,
    op: &str,
    value: &str,
) -> Option<Rule> {
    match mode {
        "" | "change" => Some(Rule::Change),
        "threshold" => {
            let op = Op::parse(op);
            let operand = value.parse::<f64>().ok().filter(|n| n.is_finite());
            if op.is_none() {
                errs.push(("op", "op must be one of >, >=, <, <=, ==, !=".into()));
            }
            if operand.is_none() {
                errs.push(("value", "value must be a number in threshold mode".into()));
            }
            Some(Rule::Threshold {
                op: op?,
                operand: operand?,
                raw: value.to_string(),
            })
        }
        "regex" if value.is_empty() => {
            errs.push(("value", "value must be a non-empty regex".into()));
            None
        }
        "regex" => match Regex::new(value) {
            Ok(re) => Some(Rule::Regex(re)),
            Err(_) => {
                errs.push(("value", "value is not a valid regex".into()));
                None
            }
        },
        _ => {
            errs.push((
                "mode",
                "mode must be one of change, threshold, regex".into(),
            ));
            None
        }
    }
}

impl Settings {
    /// Every problem found, as `(setting, message)`.
    pub fn parse(cfg: &ConnectionConfig) -> Result<Settings, Vec<(&'static str, String)>> {
        let mut errs: Vec<(&'static str, String)> = Vec::new();
        let mut get = |key: &'static str| match text(cfg, key) {
            Ok(s) => Some(s),
            Err(m) => {
                errs.push((key, m));
                None
            }
        };
        let raw_url = get("url");
        let path = get("path").unwrap_or_default();
        let label = get("label").unwrap_or_default();
        let mode = get("mode").unwrap_or_default();
        let op = get("op").unwrap_or_default();
        let value = get("value").unwrap_or_default();
        let header_name = get("header_name").unwrap_or_default();
        let host = raw_url.and_then(|u| match parse_url(&u) {
            Ok(h) => Some((u, h)),
            Err(m) => {
                errs.push(("url", m));
                None
            }
        });
        if path.is_empty() {
            errs.push(("path", "path is required".into()));
        } else if !path.starts_with('/') {
            errs.push((
                "path",
                "path must be a JSON pointer starting with '/', e.g. /status/indicator".into(),
            ));
        }
        let rule = parse_rule(&mut errs, &mode, &op, &value);
        if !header_name.is_empty() && HeaderName::from_bytes(header_name.as_bytes()).is_err() {
            errs.push((
                "header_name",
                "header_name is not a valid header name".into(),
            ));
        }
        let auth = match cfg.auth.method.trim() {
            "" | "none" => Some(AuthKind::None),
            "header" => Some(AuthKind::Header),
            other => {
                errs.push((
                    "auth.method",
                    format!("unknown auth method '{other}', expected none or header"),
                ));
                None
            }
        };
        match (host, rule, auth) {
            (Some((url, host)), Some(rule), Some(auth)) if errs.is_empty() => Ok(Settings {
                label: if label.is_empty() {
                    host.clone()
                } else {
                    label
                },
                url,
                host,
                path,
                rule,
                auth,
                header_name: if header_name.is_empty() {
                    DEFAULT_HEADER.into()
                } else {
                    header_name
                },
            }),
            _ => Err(errs),
        }
    }
}

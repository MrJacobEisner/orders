//! Spring Data REST / Spring HATEOAS compatible link building, paging and sorting.

use axum::http::HeaderMap;
use bson::{doc, Document};
use serde_json::{json, Value};

/// Base URI (`scheme://host[:port]`) used for every generated link, derived the same way as
/// Spring HATEOAS: `X-Forwarded-*` headers first, then the `Host` header.
pub fn base_uri(headers: &HeaderMap) -> String {
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(|v| v.split(',').next().unwrap_or_default().trim().to_string())
            .filter(|v| !v.is_empty())
    };
    let scheme = header("x-forwarded-proto").unwrap_or_else(|| "http".into());
    let mut host = header("x-forwarded-host")
        .or_else(|| header("host"))
        .unwrap_or_else(|| "localhost".into());
    if let Some(port) = header("x-forwarded-port") {
        host = format!("{}:{port}", strip_port(&host));
    }
    let default_port = if scheme == "https" { ":443" } else { ":80" };
    if let Some(stripped) = host.strip_suffix(default_port) {
        host = stripped.to_string();
    }
    format!("{scheme}://{host}")
}

fn strip_port(host: &str) -> &str {
    if host.starts_with('[') {
        return host.find(']').map(|i| &host[..=i]).unwrap_or(host);
    }
    host.split(':').next().unwrap_or(host)
}

pub fn link(href: impl Into<String>) -> Value {
    json!({ "href": href.into() })
}

pub fn templated(href: impl Into<String>) -> Value {
    json!({ "href": href.into(), "templated": true })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SortOrder {
    pub property: String,
    pub ascending: bool,
}

/// Paging parameters with Spring Data's defaults (page 0, size 20, max size 1000).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageRequest {
    pub page: u64,
    pub size: u64,
    pub sort: Vec<SortOrder>,
}

pub const DEFAULT_PAGE_SIZE: u64 = 20;
pub const MAX_PAGE_SIZE: u64 = 1000;

/// Decodes a raw query string into ordered key/value pairs.
pub fn query_pairs(query: Option<&str>) -> Vec<(String, String)> {
    url::form_urlencoded::parse(query.unwrap_or_default().as_bytes())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

fn first<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

pub fn parse_sort(pairs: &[(String, String)]) -> Vec<SortOrder> {
    let mut orders = Vec::new();
    for (_, value) in pairs.iter().filter(|(k, _)| k == "sort") {
        let mut parts: Vec<&str> = value
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect();
        let mut ascending = true;
        if let Some(last) = parts.last() {
            match last.to_ascii_lowercase().as_str() {
                "asc" => {
                    parts.pop();
                }
                "desc" => {
                    ascending = false;
                    parts.pop();
                }
                _ => {}
            }
        }
        orders.extend(parts.into_iter().map(|p| SortOrder {
            property: p.to_string(),
            ascending,
        }));
    }
    orders
}

impl PageRequest {
    pub fn from_query(pairs: &[(String, String)]) -> Self {
        let page = first(pairs, "page")
            .and_then(|p| p.parse::<i64>().ok())
            .map(|p| p.max(0) as u64)
            .unwrap_or(0);
        let size = first(pairs, "size")
            .and_then(|s| s.parse::<i64>().ok())
            .map(|s| {
                if s < 1 {
                    DEFAULT_PAGE_SIZE
                } else {
                    (s as u64).min(MAX_PAGE_SIZE)
                }
            })
            .unwrap_or(DEFAULT_PAGE_SIZE);
        PageRequest {
            page,
            size,
            sort: parse_sort(pairs),
        }
    }

    fn link(&self, base: &str, page: u64) -> Value {
        let mut href = format!("{base}/orders?page={page}&size={}", self.size);
        for order in &self.sort {
            let dir = if order.ascending { "asc" } else { "desc" };
            href.push_str(&format!("&sort={},{dir}", order.property));
        }
        link(href)
    }
}

/// Maps entity property paths to Mongo field names (`id` is stored as `_id`).
pub fn mongo_sort(sort: &[SortOrder]) -> Document {
    let mut d = doc! {};
    for order in sort {
        let field = match order.property.as_str() {
            "id" => "_id".to_string(),
            p => p.to_string(),
        };
        d.insert(field, if order.ascending { 1 } else { -1 });
    }
    d
}

/// `_links` and `page` blocks for a paged collection resource.
pub fn page_links(base: &str, req: &PageRequest, total: u64) -> (Value, Value) {
    let total_pages = if total == 0 {
        0
    } else {
        total.div_ceil(req.size)
    };
    let has_prev = req.page > 0;
    let has_next = req.page + 1 < total_pages;
    let mut links = serde_json::Map::new();
    if has_prev || has_next {
        links.insert("first".into(), req.link(base, 0));
    }
    if has_prev {
        links.insert("prev".into(), req.link(base, req.page - 1));
    }
    links.insert("self".into(), link(format!("{base}/orders")));
    if has_next {
        links.insert("next".into(), req.link(base, req.page + 1));
    }
    if has_prev || has_next {
        links.insert("last".into(), req.link(base, total_pages.saturating_sub(1)));
    }
    links.insert("profile".into(), link(format!("{base}/profile/orders")));
    links.insert("search".into(), link(format!("{base}/orders/search")));
    let page = json!({
        "size": req.size,
        "totalElements": total,
        "totalPages": total_pages,
        "number": req.page,
    });
    (Value::Object(links), page)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(*k, HeaderValue::from_static(v));
        }
        h
    }

    #[test]
    fn base_uri_follows_forwarded_headers() {
        assert_eq!(base_uri(&headers(&[("host", "orders")])), "http://orders");
        assert_eq!(
            base_uri(&headers(&[("host", "orders:80")])),
            "http://orders"
        );
        assert_eq!(
            base_uri(&headers(&[("host", "localhost:8082")])),
            "http://localhost:8082"
        );
        assert_eq!(
            base_uri(&headers(&[
                ("host", "orders"),
                ("x-forwarded-host", "foo:8080"),
                ("x-forwarded-proto", "https"),
            ])),
            "https://foo:8080"
        );
    }

    #[test]
    fn paging_defaults_and_limits() {
        let q = |s: &str| PageRequest::from_query(&query_pairs(Some(s)));
        assert_eq!(q("").size, 20);
        assert_eq!(q("size=0").size, 20);
        assert_eq!(q("size=5000").size, 1000);
        assert_eq!(q("page=-3").page, 0);
        assert_eq!(
            q("page=x&size=y"),
            PageRequest {
                page: 0,
                size: 20,
                sort: vec![]
            }
        );
        assert_eq!(
            q("sort=date,DESC&sort=total").sort,
            vec![
                SortOrder {
                    property: "date".into(),
                    ascending: false
                },
                SortOrder {
                    property: "total".into(),
                    ascending: true
                },
            ]
        );
    }

    #[test]
    fn page_links_match_spring_data_rest() {
        let req = PageRequest::from_query(&query_pairs(Some("size=2&sort=date,desc")));
        let (links, page) = page_links("http://orders", &req, 23);
        let keys: Vec<_> = links.as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["first", "self", "next", "last", "profile", "search"]);
        assert_eq!(
            links["last"]["href"],
            "http://orders/orders?page=11&size=2&sort=date,desc"
        );
        assert_eq!(links["self"]["href"], "http://orders/orders");
        assert_eq!(
            page,
            json!({"size": 2, "totalElements": 23, "totalPages": 12, "number": 0})
        );

        let (links, page) = page_links("http://orders", &PageRequest::from_query(&[]), 0);
        assert!(links.get("first").is_none());
        assert_eq!(page["totalPages"], 0);
        assert_eq!(mongo_sort(&req.sort), doc! { "date": -1 });
    }
}

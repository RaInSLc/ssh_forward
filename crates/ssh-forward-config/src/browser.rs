/// 解析浏览器访问路径或安全码。
///
/// 接受以下输入：
/// - `0bf9b742cb` / `/0bf9b742cb`：作为追加到本地地址后的路径；
/// - `?code=xxx` / `#fragment`：作为查询串或片段追加；
/// - `http://host:port/0bf9b742cb` / `https://...`：只保留协议与路径，
///   host/port 始终由调用方用本地监听地址替换。
///
/// 返回 `(scheme, path)`，其中 scheme 为 `http` 或 `https`。
pub fn parse_browser_access(raw: &str) -> Result<(String, String), String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(("http".to_owned(), String::new()));
    }

    let (scheme, remainder) = match raw.split_once("://") {
        Some((scheme, rest)) => {
            let scheme = scheme.trim().to_ascii_lowercase();
            if scheme != "http" && scheme != "https" {
                return Err(format!("不支持用浏览器打开 {scheme} 链接"));
            }
            (scheme, rest)
        }
        None => ("http".to_owned(), raw),
    };

    let path = if raw.contains("://") {
        let start = remainder.find(['/', '?', '#']).unwrap_or(remainder.len());
        &remainder[start..]
    } else {
        remainder
    };

    if path.starts_with("//") {
        return Err("访问路径不能以 // 开头".into());
    }

    if path.chars().any(|ch| {
        ch.is_whitespace() || ch.is_control() || matches!(ch, '\\' | '"' | '<' | '>' | '`')
    }) {
        return Err("访问路径不能包含空白、控制字符或特殊符号".into());
    }

    let path = if path.is_empty()
        || path.starts_with('/')
        || path.starts_with('?')
        || path.starts_with('#')
    {
        path.to_owned()
    } else {
        format!("/{path}")
    };

    Ok((scheme, path))
}

#[cfg(test)]
mod tests {
    use super::parse_browser_access;

    #[test]
    fn empty_input_defaults_to_plain_http_root() {
        assert_eq!(
            parse_browser_access("   ").unwrap(),
            ("http".to_owned(), String::new())
        );
    }

    #[test]
    fn relative_code_gets_a_leading_slash() {
        assert_eq!(
            parse_browser_access("0bf9b742cb").unwrap(),
            ("http".to_owned(), "/0bf9b742cb".to_owned())
        );
    }

    #[test]
    fn absolute_path_is_preserved() {
        assert_eq!(
            parse_browser_access("/0bf9b742cb").unwrap(),
            ("http".to_owned(), "/0bf9b742cb".to_owned())
        );
    }

    #[test]
    fn full_url_keeps_scheme_and_path_but_drops_host() {
        assert_eq!(
            parse_browser_access("http://127.0.0.1:37938/0bf9b742cb").unwrap(),
            ("http".to_owned(), "/0bf9b742cb".to_owned())
        );
        assert_eq!(
            parse_browser_access("https://example.test:8443/panel/x?y=1#z").unwrap(),
            ("https".to_owned(), "/panel/x?y=1#z".to_owned())
        );
    }

    #[test]
    fn scheme_without_path_yields_empty_path() {
        assert_eq!(
            parse_browser_access("https://example.test:8443").unwrap(),
            ("https".to_owned(), String::new())
        );
    }

    #[test]
    fn query_and_fragment_are_appended_without_a_slash() {
        assert_eq!(
            parse_browser_access("?code=abc").unwrap(),
            ("http".to_owned(), "?code=abc".to_owned())
        );
        assert_eq!(
            parse_browser_access("#section").unwrap(),
            ("http".to_owned(), "#section".to_owned())
        );
    }

    #[test]
    fn rejects_unsupported_schemes_and_protocol_relative_values() {
        assert!(parse_browser_access("javascript://alert").is_err());
        assert!(parse_browser_access("file:///etc/passwd").is_err());
        assert!(parse_browser_access("//evil.test/x").is_err());
        assert!(parse_browser_access("http://host:80//panel").is_err());
        assert!(parse_browser_access("http:////evil").is_err());
    }

    #[test]
    fn rejects_whitespace_and_control_characters() {
        assert!(parse_browser_access("/a b").is_err());
        assert!(parse_browser_access("/a\nb").is_err());
        assert!(parse_browser_access("/a\\b").is_err());
    }
}

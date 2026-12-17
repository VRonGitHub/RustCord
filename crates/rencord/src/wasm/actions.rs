//! Host-side checks on actions a plugin asks the host to perform.

/// URI schemes a plugin may open through `OpenExternal`.
const ALLOWED_SCHEMES: [&str; 2] = ["https", "steam"];

/// Whether `uri` may be handed to the OS opener. Only the scheme is checked, and case and
/// leading whitespace are ignored so `" JavaScript:"`-style tricks don't slip through.
pub fn allowed_external_uri(uri: &str) -> bool {
    let Some((scheme, _)) = uri.trim().split_once(':') else {
        return false;
    };
    ALLOWED_SCHEMES.iter().any(|allowed| scheme.eq_ignore_ascii_case(allowed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_https_and_steam_only() {
        assert!(allowed_external_uri("https://example.com"));
        assert!(allowed_external_uri("steam://openurl/https://example.com"));
        assert!(!allowed_external_uri("http://example.com"));
        assert!(!allowed_external_uri("file:///etc/passwd"));
        assert!(!allowed_external_uri("javascript:alert(1)"));
    }

    #[test]
    fn scheme_check_is_not_fooled_by_case_or_leading_whitespace() {
        assert!(allowed_external_uri("HTTPS://example.com"));
        assert!(!allowed_external_uri(" javascript:alert(1)"));
        assert!(!allowed_external_uri("\tjavascript:alert(1)"));
    }
}

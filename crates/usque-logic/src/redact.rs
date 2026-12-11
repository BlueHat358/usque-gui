//! Redaksi secret untuk log/diagnostik GUI. Secret tidak pernah boleh
//! tampil di layar, log viewer, atau bundle diagnostik (PRD §6.4).

const KEYS: [&str; 6] = [
    "private_key",
    "access_token",
    "license",
    "password",
    "jwt",
    "team_token",
];

/// Ganti nilai sesudah kunci secret (bentuk JSON `"kunci": "nilai"` maupun
/// `kunci=nilai`) dengan `<redacted>`, plus JWT telanjang (tiga segmen
/// base64url diawali `eyJ`) di mana pun ia muncul.
pub fn redact_secrets(input: &str) -> String {
    let mut out = input.to_string();
    for key in KEYS {
        out = redact_key(&out, key);
    }
    redact_bare_jwt(&out)
}

fn redact_bare_jwt(input: &str) -> String {
    let mut result = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("eyJ") {
        let tail = &rest[start..];
        let token_len = tail
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            .map(|c| c.len_utf8())
            .sum::<usize>();
        let token = &tail[..token_len];
        let parts = token.split('.').filter(|p| !p.is_empty()).count();
        if parts == 3 && token_len >= 20 {
            result.push_str(&rest[..start]);
            result.push_str("<redacted>");
            rest = &tail[token_len..];
        } else {
            result.push_str(&rest[..start + 3]);
            rest = &tail[3..];
        }
    }
    result.push_str(rest);
    result
}

fn redact_key(input: &str, key: &str) -> String {
    let lower = input.to_lowercase();
    let mut result = String::with_capacity(input.len());
    let mut pos = 0;
    while let Some(found) = lower[pos..].find(key) {
        let key_start = pos + found;
        let after_key = key_start + key.len();
        // Cari pemisah ':' atau '=' setelah kunci (lewati kutip/spasi).
        let mut i = after_key;
        let bytes = input.as_bytes();
        while i < bytes.len() && matches!(bytes[i], b'"' | b' ' | b'\t') {
            i += 1;
        }
        if i >= bytes.len() || (bytes[i] != b':' && bytes[i] != b'=') {
            result.push_str(&input[pos..after_key]);
            pos = after_key;
            continue;
        }
        i += 1;
        while i < bytes.len() && matches!(bytes[i], b'"' | b' ' | b'\t') {
            i += 1;
        }
        let value_start = i;
        while i < bytes.len() && !matches!(bytes[i], b'"' | b',' | b'}' | b' ' | b'\t' | b'\n') {
            i += 1;
        }
        result.push_str(&input[pos..value_start]);
        result.push_str("<redacted>");
        pos = i;
    }
    result.push_str(&input[pos..]);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_json_secret() {
        let s = r#"{"private_key":"ABC123","ipv4":"172.16.0.2"}"#;
        let r = redact_secrets(s);
        assert!(!r.contains("ABC123"));
        assert!(r.contains("<redacted>"));
        assert!(r.contains("172.16.0.2"));
    }

    #[test]
    fn redacts_key_value_secret() {
        let r = redact_secrets("license=XYZ-999 gagal");
        assert!(!r.contains("XYZ-999"));
        assert!(r.contains("gagal"));
    }

    #[test]
    fn redacts_jwt_team_token() {
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJ0ZWFtIjoiYWJjIn0.signaturepart";
        let r = redact_secrets(&format!("register --jwt {jwt} gagal"));
        assert!(!r.contains(jwt), "{r}");
        assert!(r.contains("gagal"));
        let r2 = redact_secrets(&format!("jwt={jwt}"));
        assert!(!r2.contains(jwt), "{r2}");
    }

    #[test]
    fn leaves_normal_text_alone() {
        let s = "Connected to MASQUE server 162.159.198.2:443";
        assert_eq!(redact_secrets(s), s);
    }

    #[test]
    fn redacts_multiple_keys() {
        let s = r#"{"access_token":"T1","password":"P2"}"#;
        let r = redact_secrets(s);
        assert!(!r.contains("T1"));
        assert!(!r.contains("P2"));
    }
}

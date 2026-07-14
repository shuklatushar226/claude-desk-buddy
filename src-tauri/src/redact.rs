//! Best-effort redaction for payloads the buddy stores and renders. The card is
//! always over-the-shoulder visible, and hook payloads carry shell commands,
//! file contents, prompts, and model output. We truncate long strings and mask
//! secret/token/PAN-like tokens. Heuristic, dependency-free, and conservative:
//! it never needs to be perfect, only to keep obvious secrets off the screen.

use serde_json::Value;

const MAX_LEN: usize = 240;
const MASK: &str = "\u{2039}redacted\u{203a}"; // ‹redacted›

const SECRET_PREFIXES: &[&str] = &[
    "sk-", "ghp_", "gho_", "ghs_", "ghu_", "github_pat_", "glpat-", "xoxb-", "xoxp-", "xoxa-",
    "xoxr-", "AKIA", "ASIA", "AIza", "eyJ", // eyJ… = base64 JWT header
];

/// Recursively redact every string in a JSON value in place.
pub fn redact_value(v: &mut Value) {
    match v {
        Value::String(s) => *s = redact_str(s),
        Value::Array(a) => a.iter_mut().for_each(redact_value),
        Value::Object(o) => o.values_mut().for_each(|x| redact_value(x)),
        // A bare numeric PAN/secret (13+ digits) as a JSON number.
        Value::Number(n) if n.to_string().chars().filter(|c| c.is_ascii_digit()).count() >= 13 => {
            *v = Value::String(MASK.to_string());
        }
        _ => {}
    }
}

/// Redact a standalone string (e.g. a beckon question or an error message).
pub fn redact_str(s: &str) -> String {
    truncate(&scrub(s), MAX_LEN)
}

fn scrub(s: &str) -> String {
    let tokens: Vec<&str> = s.split_whitespace().collect();
    let mut out: Vec<String> = Vec::with_capacity(tokens.len());
    let mut mask_next = false;
    for t in tokens {
        if mask_next {
            out.push(MASK.to_string());
            mask_next = false;
            continue;
        }
        if is_cred_flag(t) {
            // e.g. `-u`, `--password` — the following token is the credential.
            out.push(t.to_string());
            mask_next = true;
        } else if let Some(v) = t.strip_prefix("-p") {
            // mysql-style `-p<password>` glued to the flag.
            if v.is_empty() {
                out.push(t.to_string());
                mask_next = true;
            } else {
                out.push(format!("-p{MASK}"));
            }
        } else if looks_secret(t) {
            out.push(MASK.to_string());
        } else {
            out.push(t.to_string());
        }
    }
    out.join(" ")
}

fn is_cred_flag(t: &str) -> bool {
    matches!(t, "-u" | "--user" | "--username" | "--password" | "--pass" | "--token" | "--secret" | "--apikey" | "--api-key")
}

fn is_secret_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["password", "passwd", "pwd", "secret", "token", "apikey", "api_key", "auth", "bearer", "credential", "access_key", "private_key"]
        .iter()
        .any(|p| n.contains(p))
}

fn looks_secret(t: &str) -> bool {
    // `name=value` / `name:value` where the name implies a secret → the value is.
    if let Some(i) = t.find(['=', ':']) {
        if is_secret_name(&t[..i]) && t.len() > i + 1 {
            return true;
        }
    }
    // Otherwise judge each `=`/`:`-separated part by shape, so `API_KEY=sk-…` is
    // caught without the false positives a substring match would cause.
    t.split(['=', ':']).any(part_looks_secret)
}

fn part_looks_secret(p: &str) -> bool {
    if p.len() < 3 {
        return false;
    }
    if SECRET_PREFIXES.iter().any(|pre| p.starts_with(pre)) {
        return true;
    }
    // A long, high-entropy-ish token containing both letters and digits.
    if p.len() >= 20 {
        let charset_ok = p.chars().all(|c| c.is_ascii_alphanumeric() || "-_/+.".contains(c));
        let has_digit = p.chars().any(|c| c.is_ascii_digit());
        let has_alpha = p.chars().any(|c| c.is_ascii_alphabetic());
        if charset_ok && has_digit && has_alpha {
            return true;
        }
    }
    // PAN / long numeric secret: 13+ digits.
    if p.chars().filter(|c| c.is_ascii_digit()).count() >= 13 {
        return true;
    }
    false
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push('\u{2026}'); // …
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_known_secret_prefixes() {
        assert_eq!(redact_str("token sk-ABCDEFGHIJKLMNOP done"), format!("token {MASK} done"));
        assert!(redact_str("ghp_0123456789abcdefABCDEF").contains(MASK));
    }

    #[test]
    fn masks_long_entropy_token_and_pan() {
        assert_eq!(redact_str("key aB3xY9zK2mN7pQ1rS4tU done"), format!("key {MASK} done"));
        assert_eq!(redact_str("card 4111111111111111 ok"), format!("card {MASK} ok"));
    }

    #[test]
    fn keeps_ordinary_words() {
        assert_eq!(redact_str("Allow write to config.rs ?"), "Allow write to config.rs ?");
    }

    #[test]
    fn masks_inline_credentials() {
        assert!(redact_str("PGPASSWORD=hunter2 psql -h prod").contains(MASK));
        assert!(!redact_str("PGPASSWORD=hunter2 psql -h prod").contains("hunter2"));
        assert!(!redact_str("curl -u admin:s3cr3tpass https://x").contains("s3cr3tpass"));
        assert!(!redact_str("mysql -proot123 -h db").contains("root123"));
        assert!(!redact_str("--password swordfish --host db").contains("swordfish"));
    }

    #[test]
    fn masks_numeric_pan_in_json() {
        let mut v = serde_json::json!({ "card": 4111111111111111i64, "qty": 3 });
        redact_value(&mut v);
        assert!(!v.to_string().contains("4111111111111111"));
        assert!(v.to_string().contains("3"));
    }

    #[test]
    fn truncates_overlong_strings() {
        let long = "a ".repeat(400);
        let out = redact_str(&long);
        assert!(out.chars().count() <= MAX_LEN + 1);
        assert!(out.ends_with('\u{2026}'));
    }

    #[test]
    fn redacts_nested_json_in_place() {
        let mut v = serde_json::json!({
            "tool_input": { "command": "export API_KEY=sk-ABCDEFGHIJKLMNOP" },
            "files": ["ghp_0123456789abcdefABCDEF", "normal.rs"],
            "n": 42
        });
        redact_value(&mut v);
        let s = v.to_string();
        assert!(!s.contains("sk-ABCDEFGHIJKLMNOP"));
        assert!(!s.contains("ghp_0123456789abcdefABCDEF"));
        assert!(s.contains("normal.rs"));
        assert!(s.contains("42"));
    }
}

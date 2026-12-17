//! What the pages say of a forge's answer, with the secrets the page used
//! masked (#880): in one place, not a `.replace(secret, "***")` at each
//! message. A secret is masked as it was sent, percent-encoded (in a URL)
//! or JSON-escaped (in a body the forge echoed), and in pieces, when an
//! error cut it; secret formats the gate knows are masked too.

/// The shortest piece of a secret masked on its own: shorter runs are
/// too likely to be ordinary words of the message.
const PIECE: usize = 8;

/// `text` with each of `secrets` masked as `***`, and control characters
/// made spaces, so a message is one line.
pub(crate) fn masked(text: &str, secrets: &[&str]) -> String {
    let mut out = aegis_pr::masked(text);
    let secrets: Vec<&str> = secrets.iter().copied().filter(|s| !s.is_empty()).collect();
    // Whole forms first, longest first: a piece two secrets share must not
    // cut the other before it is found whole.
    let mut whole: Vec<String> = secrets.iter().flat_map(|s| forms(s)).collect();
    whole.sort_by_key(|f| std::cmp::Reverse(f.len()));
    for form in whole {
        out = out.replace(&form, "***");
    }
    for secret in secrets {
        out = pieces_masked(&out, secret);
    }
    out.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// `secret` as it was sent, percent-encoded and JSON-escaped.
fn forms(secret: &str) -> Vec<String> {
    let percent: String = secret
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect();
    let json = serde_json::to_string(secret).unwrap_or_default();
    let json = json.trim_matches('"').to_owned();
    vec![secret.to_owned(), percent, json]
}

/// `text` with every run of at least [`PIECE`] characters that is part of
/// `secret` masked: what is left of a secret an error message cut.
fn pieces_masked(text: &str, secret: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let longest = rest
            .char_indices()
            .map(|(i, c)| i + c.len_utf8())
            .take_while(|end| secret.contains(&rest[..*end]))
            .last();
        match longest {
            Some(end) if rest[..end].chars().count() >= PIECE => {
                out.push_str("***");
                rest = &rest[end..];
            }
            _ => {
                out.push(first);
                rest = &rest[first.len_utf8()..];
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "s3cr3t/T0ken+value=";

    #[test]
    fn a_secret_is_masked_as_sent_encoded_and_escaped() {
        let said = format!("refused {SECRET}; url ?t=s3cr3t%2FT0ken%2Bvalue%3D");
        assert_eq!(masked(&said, &[SECRET]), "refused ***; url ?t=***");
        let quoted = r#"pa"ss\word"#;
        let body = format!(
            "echoed {{\"token\":{}}}",
            serde_json::to_string(quoted).unwrap()
        );
        assert_eq!(masked(&body, &[quoted]), "echoed {\"token\":\"***\"}");
    }

    #[test]
    fn a_secret_an_error_cut_is_masked_in_pieces() {
        let got = masked("the forge said: invalid token s3cr3t/T0k…", &[SECRET]);
        assert_eq!(got, "the forge said: invalid token ***…");
        // Short runs of it are words, not the secret.
        assert_eq!(
            masked("the value= is s3cr", &[SECRET]),
            "the value= is s3cr"
        );
    }

    #[test]
    fn several_secrets_and_control_characters() {
        let got = masked(
            "a=first-secret-1\nb=other-secret-22",
            &["first-secret-1", "other-secret-22"],
        );
        assert_eq!(got, "a=*** b=***");
        assert_eq!(
            masked("nothing to hide", &["", "zzzzzzzzzz"]),
            "nothing to hide"
        );
    }
}

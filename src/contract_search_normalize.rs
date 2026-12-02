//! Text and field-name normalization for semantic contract search.

/// Expand common field-name abbreviations so overlap treats `cust_id` like
/// `customer_id`.
const ABBREV: &[(&str, &str)] = &[
    ("cust", "customer"),
    ("qty", "quantity"),
    ("amt", "amount"),
    ("ts", "timestamp"),
    ("addr", "address"),
    ("num", "number"),
    ("desc", "description"),
    ("id", "id"),
];

/// Split snake_case and camelCase identifiers into lowercased words.
pub fn split_identifier(s: &str) -> Vec<String> {
    if s.is_empty() {
        return Vec::new();
    }
    let replaced: String = s.replace(['_', '-'], " ");
    let mut words: Vec<String> = Vec::new();
    let mut buf = String::new();
    let chars: Vec<char> = replaced.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if c == ' ' {
            if !buf.is_empty() {
                words.push(buf.to_lowercase());
                buf.clear();
            }
            continue;
        }
        if c.is_uppercase() && !buf.is_empty() {
            let prev_lower = buf.chars().last().is_some_and(|x| x.is_lowercase());
            let next_lower = chars
                .get(i + 1)
                .is_some_and(|x| x.is_lowercase() || *x == ' ');
            if prev_lower || next_lower {
                words.push(buf.to_lowercase());
                buf.clear();
            }
        }
        buf.push(c);
    }
    if !buf.is_empty() {
        words.push(buf.to_lowercase());
    }
    words.into_iter().filter(|w| !w.is_empty()).collect()
}

fn expand_abbrev(word: &str) -> String {
    for (short, long) in ABBREV {
        if word == *short {
            return (*long).to_string();
        }
    }
    word.to_string()
}

/// Normalized token set for a field name (split + abbreviation expansion).
pub fn field_name_tokens(name: &str) -> Vec<String> {
    split_identifier(name)
        .into_iter()
        .flat_map(|w| {
            let e = expand_abbrev(&w);
            if e == w {
                vec![w]
            } else {
                split_identifier(&e)
            }
        })
        .collect()
}

/// Prepare contract text for the embedder: split identifiers in the payload.
pub fn normalize_embed_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 32);
    for token in text.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        if token.contains('_') || token.contains('-') || token.chars().any(|c| c.is_uppercase()) {
            out.push_str(&split_identifier(token).join(" "));
        } else {
            out.push_str(&token.to_lowercase());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_snake_and_camel() {
        assert_eq!(split_identifier("customer_id"), vec!["customer", "id"]);
        assert_eq!(split_identifier("CustomerId"), vec!["customer", "id"]);
        assert_eq!(split_identifier("XMLParser"), vec!["xml", "parser"]);
    }

    #[test]
    fn cust_id_shares_tokens_with_customer_id() {
        let a: std::collections::HashSet<_> = field_name_tokens("cust_id").into_iter().collect();
        let b: std::collections::HashSet<_> =
            field_name_tokens("customer_id").into_iter().collect();
        assert_eq!(a, b);
    }
}

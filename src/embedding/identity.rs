//! Bounded identity cues shared by keyword and vector documents.

/// Preserve the exact identifier and expose its words to tokenizers that
/// fold case before matching. Skip free text and unusually long identifiers.
pub(super) fn searchable_type(mut name: String) -> String {
    if name.chars().take(129).count() > 128 || !name.chars().all(char::is_alphanumeric) {
        return name;
    }
    let mut chars = name.chars().peekable();
    let Some(mut previous) = chars.next() else {
        return name;
    };
    let mut words = String::new();
    words.push(previous);
    while let Some(current) = chars.next() {
        // Split Web|Server and LXC|Container, keeping acronym runs intact.
        if current.is_uppercase()
            && (previous.is_lowercase()
                || previous.is_numeric()
                || (previous.is_uppercase() && chars.peek().is_some_and(|c| c.is_lowercase())))
        {
            words.push(' ');
        }
        words.push(current);
        previous = current;
    }
    if words != name {
        name.push_str(" (");
        name.push_str(&words);
        name.push(')');
    }
    name
}

/// Give a short label a second occurrence before long prose. Spend at most
/// one eighth of the description budget on the identity cue.
pub(super) fn description(label: &str, locations: &str, types: &str, prose: &str) -> String {
    const LIMIT: usize = 512;
    let reinforce = !label.trim().is_empty()
        && label.chars().nth(LIMIT / 8).is_none()
        && prose.chars().nth(LIMIT / 4).is_some();
    if reinforce {
        // Include the same scoped context when it fits, without cutting a
        // type or location in half or crowding out the label.
        let mut cue = label.to_owned();
        for field in [locations, types] {
            if !field.is_empty()
                && cue.chars().count() + 2 + field.chars().take(LIMIT / 8).count() <= LIMIT / 8
            {
                cue.push_str(", ");
                cue.push_str(field);
            }
        }
        cue.chars()
            .chain(": ".chars())
            .chain(prose.chars())
            .take(LIMIT)
            .collect()
    } else {
        prose.chars().take(LIMIT).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_words_preserve_acronyms_and_plain_labels() {
        for name in [
            "HTTP",
            "Web Server",
            "Container",
            "host",
            &"BigType".repeat(20),
        ] {
            assert_eq!(searchable_type(name.into()), name);
        }
        assert_eq!(
            searchable_type("WebHTTPServer".into()),
            "WebHTTPServer (Web HTTP Server)"
        );
    }

    #[test]
    fn reinforcement_is_bounded_in_unicode_characters() {
        let prose = "語".repeat(600);
        for label in ["", " ", &"é".repeat(65)] {
            assert_eq!(description(label, "", "", &prose), "語".repeat(512));
        }
        let label = "é".repeat(64);
        assert_eq!(
            description(&label, "site", "type", &prose),
            format!("{label}: {}", "語".repeat(446))
        );
        assert_eq!(description(&label, "", "", "short"), "short");
    }
}

//! Model recommendations for an already filtered set of chat models. Never a source of access.
//! Only the exact IDs evaluated with OBOP or their maker-qualified equivalents match.
//! Keep the proxy's spelling and route. An arbitrary alias has no established quality.
const ORDER: &[(&str, &str, &str)] = &[
    ("gpt-6-luna", "openai", "routine"),
    ("claude-sonnet-5-6", "anthropic", "proposals"),
    ("gpt-6.2-sol", "openai", "routine"),
    ("claude-haiku-5-5", "anthropic", "quick"),
    ("gpt-6.1-terra", "openai", "routine"),
    ("gpt-6.3-astra", "openai", "routine"),
    ("claude-opus-5-6", "anthropic", "proposals"),
    ("gpt-oss:20b", "ollama", "reads"),
    ("gpt-oss-20b", "openai", "reads"),
    ("qwen4-35b-a3b", "qwen", "proposals"),
];

/// The best match among the available names, with a stable task hint for clients.
pub(crate) fn best(models: &[String]) -> Option<(&str, &'static str)> {
    ORDER.iter().find_map(|&(id, maker, role)| {
        models
            .iter()
            .find(|m| m.as_str() == id || m.split_once('/') == Some((maker, id)))
            .map(|m| (m.as_str(), role))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_known_available_route_is_recommended() {
        let options = ["custom", "claude-sonnet-5-6", "openai/gpt-6-luna"].map(String::from);
        assert_eq!(best(&options), Some(("openai/gpt-6-luna", "routine")));
        assert_eq!(
            best(&options[..2]),
            Some(("claude-sonnet-5-6", "proposals"))
        );
        assert_eq!(best(&options[..1]), None);
        assert_eq!(best(&[]), None);
        assert_eq!(
            best(&["other/gpt-6-luna".into(), "gpt-6-luna-expensive".into()]),
            None
        );
        assert_eq!(
            best(&["ollama/gpt-oss:20b".into()]),
            Some(("ollama/gpt-oss:20b", "reads"))
        );
    }
}

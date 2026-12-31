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
    ("qwen4-35b-a3b", "qwen", "reads"),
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

/// Keep advertised chat names, preserving the original ID. Examine the full response
/// before limiting its size so that a long proxy catalogue cannot hide a known match.
pub(crate) fn discover(ids: Vec<String>) -> (String, Vec<String>) {
    let ids: Vec<_> = ids
        .into_iter()
        .filter_map(|id| crate::settings::model_name(&id))
        .filter(|id| {
            let lower = id.to_ascii_lowercase();
            ![
                "embedding",
                "image",
                "audio",
                "tts",
                "moderation",
                "transcrib",
                "whisper",
                "realtime",
                "dall-e",
                "translate",
                "search-api",
                "video",
            ]
            .iter()
            .any(|s| lower.contains(s))
        })
        .collect();
    let mut names = Vec::new();
    for &(id, maker, _) in ORDER {
        if let Some(n) = ids
            .iter()
            .find(|m| m.as_str() == id || m.split_once('/') == Some((maker, id)))
        {
            names.push(n.clone());
        }
    }
    names.extend(ids);
    if names.is_empty() {
        return (String::new(), vec![]);
    }
    crate::settings::models_from(None, Some(&names.join(",")))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn discovery_ranks_before_limiting_and_ignores_non_chat_routes() {
        let mut ids: Vec<_> = (0..24).map(|i| format!("custom-{i}")).collect();
        ids.extend(["gpt-6-luna", "claude-sonnet-5-6", "tts-1", "bad value"].map(String::from));
        let (default, names) = discover(ids);
        assert_eq!(default, "gpt-6-luna");
        assert_eq!(names.len(), 16);
        assert_eq!(names[1], "claude-sonnet-5-6");
        assert_eq!(
            discover(vec!["gpt-image-2".into(), "tts-1".into()]).1.len(),
            0
        );
        assert_eq!(discover(vec!["local-only".into()]).0, "local-only");
    }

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

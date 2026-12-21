/// The line above the card, as text: the logo and the name.
pub(crate) fn brand_line(html: &str) -> String {
    let a = html.find("<p class=\"brand\">").expect("a brand line");
    let end = html[a..].find("</p>").unwrap() + a;
    html[a..end].to_string()
}

/// The branding check for a page and its policy header, so that a test with a router of its own (the
/// Microsoft step is held in `sso_tests`, which has the stand-in provider) asks the same question.
pub(crate) fn unbranded_page(html: &str, policy: &str) -> Option<String> {
    if !html.contains("<p class=\"brand\">") {
        return Some("no brand line".into());
    }
    let line = brand_line(html);
    if !(line.contains("<svg") && line.contains("MOHV")) {
        return Some(format!("the brand line is {line}"));
    }
    if html.to_lowercase().contains("obop") {
        return Some("the page names the product".into());
    }
    if !policy.ends_with("; img-src 'self'") {
        return Some(format!("the policy is {policy}"));
    }
    if !html.contains("rel=\"icon\"") {
        return Some("no tab icon".into());
    }
    None
}

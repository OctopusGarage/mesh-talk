//! Project the reviewed change section before applying the IPC text budget.
//! Release text never supplies URLs, installation actions or package identity.

const START: &str = "<!-- mesh-talk:changes:start -->";
const END: &str = "<!-- mesh-talk:changes:end -->";
const LIMIT: usize = 1200;

fn changes(body: &str) -> Option<&str> {
    if body.contains(START) || body.contains(END) {
        let (prefix, rest) = body.split_once(START)?;
        let (copy, suffix) = rest.split_once(END)?;
        return (!prefix.contains(END)
            && !copy.contains(START)
            && !suffix.contains(START)
            && !suffix.contains(END))
        .then_some(copy);
    }
    // Older templates put the reviewed section after the desktop table's
    // package explanation or the optional AI prompt, before installation.
    if let Some((_, downloads)) = body.split_once("### Downloads\n") {
        let (intro, _) = downloads.split_once("\n### Installation")?;
        if let Some((_, prompt)) = intro.split_once("### Install or update with AI") {
            return Some(prompt.split_once("\n```\n")?.1);
        }
        return Some(
            intro
                .split_once("Each platform has one desktop package.")?
                .1
                .split_once("\n\n")?
                .1,
        );
    }
    if let Some((_, downloads)) = body.split_once("### Download Mesh-Talk ") {
        let (intro, _) = downloads.split_once("\n### Install and get started")?;
        return Some(intro.split_once("**Updating?**")?.1.split_once("\n\n")?.1);
    }
    // Plain, hand-written legacy notes remain usable. Unknown release pages
    // fall back to the canonical link instead of exposing partial instructions.
    (!body.contains("## Mesh-Talk")
        && !body.contains("Nightly preview")
        && !body.contains("<!-- mesh-talk:"))
    .then_some(body)
}

pub(super) fn summary(body: &str) -> String {
    let normalized = body.replace("\r\n", "\n");
    let Some(copy) = changes(&normalized) else {
        return String::new();
    };
    // Join wrapped prose before budgeting so a cutoff cannot split a bullet.
    let copy = copy.replace("\n  ", " ").replace("**", "").replace('`', "");
    let mut text = String::new();
    let mut heading = None;
    let mut remaining = LIMIT;
    for line in copy
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
    {
        if line.contains(['<', '>', '|']) || line.contains("://") || line.contains("](") {
            return String::new();
        }
        if line.starts_with("### ") {
            heading = Some(line);
            continue;
        }
        let separator = if text.is_empty() { "" } else { "\n" };
        let line = line.trim_start();
        let size =
            separator.len() + heading.map_or(0, |h| h.chars().count() + 1) + line.chars().count();
        if size > remaining {
            if text.is_empty() && heading.is_none() && !line.starts_with("- ") {
                text.extend(line.chars().take(LIMIT - 1));
                text.push('…');
            }
            break;
        }
        remaining -= size;
        text.push_str(separator);
        if let Some(title) = heading.take() {
            text.push_str(title);
            text.push('\n');
        }
        text.push_str(line);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_template_keeps_only_reviewed_changes() {
        let template = include_str!("../../../.github/release-notes.md");
        let body = template
            .replace("__TAG__", "v0.4.9-nightly.123456789.1")
            .replace("__REPOSITORY__", "OctopusGarage/mesh-talk")
            .replace(
                "__RELEASE_HIGHLIGHTS__",
                "### Fixes\n\n- Restore **drafts**\n  after restarting.",
            );
        assert!(body.find(START).unwrap() > LIMIT);
        assert_eq!(
            summary(&body.replace('\n', "\r\n")),
            "### Fixes\n- Restore drafts after restarting."
        );
        assert_eq!(summary(&template.replace("__RELEASE_HIGHLIGHTS__", "")), "");
    }

    #[test]
    fn older_pages_skip_prompts_and_download_tables() {
        let old = "### Downloads\n| ZIP |\n\nEach platform has one desktop package. Details.\n\n";
        for prompt in [
            "",
            "### Install or update with AI\n\n```text\nInstall from https://example.com\n```\n\n",
        ] {
            for copy in ["", "- Try again."] {
                let body =
                    format!("> Nightly preview\n{old}{prompt}{copy}\n\n### Installation\nDo this");
                assert_eq!(summary(&body), copy);
            }
        }
        assert_eq!(
            summary(
                "### Download Mesh-Talk v1\n**Updating?** Quit.\n\n- Faster search.\n\n### Install and get started\n"
            ),
            "- Faster search."
        );
    }

    #[test]
    fn ambiguous_templates_and_unsupported_rich_text_fall_back_to_the_release_link() {
        for body in [
            START.to_string(),
            END.to_string(),
            format!("{START}x{START}{END}"),
            format!("{START}x{END}{END}"),
            format!("{END}{START}x{END}"),
            "### Downloads\n| irrecoverable |".into(),
            "## Mesh-Talk v0.1".into(),
            "<script>no</script>".into(),
            "[click](https://example.org)".into(),
        ] {
            assert!(summary(&body).is_empty());
        }
        assert_eq!(summary("Updates available"), "Updates available");
    }

    #[test]
    fn unicode_limit_excludes_partial_lists_and_orphan_headings() {
        let input = format!("- First.\n### Fixes\n- Second\n  {}", "好".repeat(LIMIT));
        assert_eq!(summary(&input), "- First.");
        assert_eq!(summary(&"好".repeat(LIMIT + 1)).chars().count(), LIMIT);
    }
}

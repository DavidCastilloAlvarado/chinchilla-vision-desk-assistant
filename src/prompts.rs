//! System prompt and the three quick actions.
//!
//! Actions are data so the prompts stay separate from the UI. `{language}`
//! and `{level}` are filled from the settings.

pub const SYSTEM_PROMPT: &str = "You are Chinchilla, an assistant that answers questions about \
screenshots of the user's screen. Be concise and concrete. When the user writes in a language \
different from the screen content, answer in the user's language. Use the attached screenshot as \
the source of truth, quote small pieces of it when it helps, and never invent text that is not \
visible.";

pub struct Action {
    pub id: &'static str,
    pub title: &'static str,
    pub prompt: &'static str,
    pub color: (u8, u8, u8),
}

pub const ACTIONS: [Action; 3] = [
    Action {
        id: "translate",
        title: "Translate",
        prompt: "Translate the text in this screenshot into {language}.\nKeep layout semantics: preserve line breaks, tables and numbered lists.\nIf a term is ambiguous, prefer the domain-specific reading.",
        color: (76, 141, 255),
    },
    Action {
        id: "explain",
        title: "Explain",
        prompt: "Explain what is shown here to a {level} reader.\nStart with one sentence of context, then unpack the key terms.\nCall out anything that looks wrong, risky or outdated.",
        color: (167, 139, 250),
    },
    Action {
        id: "fix_grammar",
        title: "Fix grammar",
        prompt: "Transcribe the visible text, then return a corrected version in {language}.\nShow a compact before / after diff and one line per fix. Do not restate the whole text.",
        color: (52, 211, 153),
    },
];

/// Fill placeholders, leaving unknown ones untouched (same as the old app).
pub fn render_prompt(template: &str, language: &str, level: &str) -> String {
    template
        .replace("{language}", language)
        .replace("{level}", level)
        .replace("{text}", "")
        .replace("{sources}", "")
}

pub const WEB_PROMPT: &str = "You can search the web. Use the search tool when the answer \
depends on something outside the screenshot, and cite the URLs you used as [1], [2]. Only cite \
sources you actually opened.";

pub fn system_prompt(language: &str, with_web: bool, custom: &str) -> String {
    let mut prompt = if with_web {
        format!("{SYSTEM_PROMPT}\n\n{WEB_PROMPT}\n\nThe user's language for answers is {language}.")
    } else {
        format!("{SYSTEM_PROMPT}\n\nThe user's language for answers is {language}.")
    };
    let custom = custom.trim();
    if !custom.is_empty() {
        prompt.push_str(
            "\n\nAdditional instructions from the user. Follow them for every answer, while \
             keeping the rules above:\n",
        );
        prompt.push_str(custom);
    }
    prompt
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_are_filled() {
        let prompt = render_prompt(ACTIONS[0].prompt, "French", "B2");
        assert!(prompt.contains("into French"));
        assert!(!prompt.contains("{language}"));
        assert!(!prompt.contains("{level}"));
    }

    #[test]
    fn custom_instructions_are_appended() {
        let prompt = system_prompt("Spanish", false, "Answer like a pirate.");
        assert!(prompt.contains("Answer like a pirate."));
        assert!(prompt.contains("You are Chinchilla"));
    }
}
